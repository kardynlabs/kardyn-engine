//! Native multiplayer sessions for trusted networks. Call each endpoint once per
//! fixed tick. No worker thread, variable time step or script-facing sockets.
//! Tokens isolate connections, but traffic is neither authenticated nor private.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    borrow::Cow,
    collections::VecDeque,
    io::{self, ErrorKind},
    net::{SocketAddr, UdpSocket},
};
use uuid::Uuid;

mod ws;

pub const TIMEOUT_TICKS: u64 = 180;
const MAX_BYTES: usize = 1200;
const MAX_READS: usize = 64;
const HOLD_TICKS: u64 = 6;
const HISTORY: usize = 32;

/// A client-visible snapshot. Inputs are held controls,
/// not a reliable event stream. Default input means no controls pressed.
pub trait Snapshot: Clone + Serialize + DeserializeOwned {
    type Input: Copy + Default + Serialize + DeserializeOwned;
    /// Change when the state schema or game rules change.
    const ID: u32;
    /// Check invariants that deserializing the wire types alone cannot enforce.
    fn valid(&self) -> bool {
        true
    }
    /// Apply one input to the local avatar only. Never commit shared outcomes.
    fn predict(&mut self, _player: usize, _input: Self::Input) {}
}

/// A small game whose entire state can be shared with clients.
pub trait Game<const N: usize = 2>: Snapshot + Default {
    fn advance(&mut self, inputs: [Self::Input; N]);
}

/// A server can own a full simulation, including private, non-serializable
/// state. Only the snapshot crosses the wire. Errors terminate the current
/// step and must be handled by the host before continuing the session.
pub trait Authority<const N: usize = 2> {
    type State: Snapshot;
    fn reset(&mut self) -> io::Result<()>;
    fn tick(&mut self, inputs: [<Self::State as Snapshot>::Input; N]) -> io::Result<()>;
    fn snapshot(&self) -> io::Result<Cow<'_, Self::State>>;
}

impl<G: Game<N>, const N: usize> Authority<N> for G {
    type State = G;

    fn reset(&mut self) -> io::Result<()> {
        *self = Self::default();
        Ok(())
    }

    fn tick(&mut self, inputs: [G::Input; N]) -> io::Result<()> {
        self.advance(inputs);
        Ok(())
    }

    fn snapshot(&self) -> io::Result<Cow<'_, Self>> {
        Ok(Cow::Borrowed(self))
    }
}

#[derive(Serialize, Deserialize)]
enum Request<I> {
    Join(Uuid),
    JoinSized {
        nonce: Uuid,
        capacity: usize,
    },
    Input {
        token: Uuid,
        seq: u64,
        round: u64,
        input: I,
    },
    Resume {
        token: Uuid,
        seq: u64,
        round: u64,
    },
    Leave(Uuid),
}

#[derive(Serialize, Deserialize)]
enum Reply<G> {
    Welcome {
        nonce: Uuid,
        token: Uuid,
        slot: usize,
    },
    Full(Uuid),
    State {
        token: Uuid,
        tick: u64,
        round: u64,
        ack: u64,
        playing: bool,
        game: G,
    },
}

fn send<G: Snapshot>(
    socket: &UdpSocket,
    addr: SocketAddr,
    value: impl Serialize,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(&("KDN1", G::ID, value))?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Kardyn datagram exceeds 1200 bytes",
        ));
    }
    match socket.send_to(&bytes, addr) {
        Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(()),
        result => result.map(|_| ()),
    }
}

fn receive<G: Snapshot, T: DeserializeOwned>(
    socket: &UdpSocket,
    mut handle: impl FnMut(SocketAddr, T) -> io::Result<()>,
) -> io::Result<()> {
    let mut buf = [0; MAX_BYTES + 1];
    for _ in 0..MAX_READS {
        let (len, from) = match socket.recv_from(&mut buf) {
            Ok(packet) => packet,
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            // A closed UDP destination may send an asynchronous ICMP error.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
                ) =>
            {
                continue;
            }
            #[cfg(windows)]
            Err(e) if e.raw_os_error() == Some(10040) => continue, // WSAEMSGSIZE
            Err(e) => return Err(e),
        };
        if len <= MAX_BYTES
            && let Ok(("KDN1", id, packet)) = serde_json::from_slice::<(&str, u32, T)>(&buf[..len])
            && id == G::ID
        {
            handle(from, packet)?;
        }
    }
    Ok(())
}

fn check_capacity<const N: usize>() -> io::Result<()> {
    if !(2..=8).contains(&N) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Player capacity must be between 2 and 8",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PeerAddr {
    Udp(SocketAddr),
    Ws(u64),
}

fn send_peer<G: Snapshot>(
    socket: &UdpSocket,
    ws: &mut Option<ws::Transport>,
    addr: PeerAddr,
    value: impl Serialize,
) -> io::Result<()> {
    match addr {
        PeerAddr::Udp(addr) => send::<G>(socket, addr, value),
        PeerAddr::Ws(id) => {
            let bytes = serde_json::to_vec(&("KDN1", G::ID, value))?;
            if bytes.len() > MAX_BYTES {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "Kardyn message exceeds 1200 bytes",
                ));
            }
            if let Some(ws) = ws {
                ws.send(id, &bytes, false);
            }
            Ok(())
        }
    }
}

struct Peer<I> {
    addr: PeerAddr,
    nonce: Uuid,
    token: Uuid,
    last: u64,
    ack: u64,
    input: I,
    reserved_until: Option<u64>,
}

/// Fixed player slots. Joining requires an input echoing the server's token.
/// A leave or expired reservation resets the match, keeping connected players.
pub struct Server<A: Authority<N>, const N: usize = 2> {
    socket: UdpSocket,
    peers: [Option<Peer<<A::State as Snapshot>::Input>>; N],
    tick: u64,
    round: u64,
    game: A,
    reconnect_window: u64,
    ws: Option<ws::Transport>,
}

impl<G: Game<N>, const N: usize> Server<G, N> {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Self::bind_with(addr, G::default())
    }
}

impl<A: Authority<N>, const N: usize> Server<A, N> {
    pub fn bind_with(addr: SocketAddr, game: A) -> io::Result<Self> {
        check_capacity::<N>()?;
        let socket = UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            tick: 0,
            round: 0,
            peers: std::array::from_fn(|_| None),
            game,
            reconnect_window: 0,
            ws: None,
        })
    }
    /// Enable browser clients on a separate non-blocking WebSocket listener.
    /// Native UDP and browser clients share the same player slots and protocol.
    pub fn enable_websocket(&mut self, addr: SocketAddr) -> io::Result<SocketAddr> {
        if self.ws.is_some() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                "WebSocket listener already enabled",
            ));
        }
        let ws = ws::Transport::bind(addr)?;
        let address = ws.address()?;
        self.ws = Some(ws);
        Ok(address)
    }
    pub fn ws_address(&self) -> Option<SocketAddr> {
        self.ws.as_ref().and_then(|ws| ws.address().ok())
    }
    /// Reserve timed-out players for at most this many server ticks. Zero
    /// disables reconnection; explicit leave always resets the match. Set this
    /// before starting a match. The maximum window is 1800 ticks.
    pub fn set_reconnect_window(&mut self, ticks: u64) -> io::Result<()> {
        if ticks > TIMEOUT_TICKS * 10 || self.peers.iter().any(Option::is_some) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid reconnect window or session already started",
            ));
        }
        self.reconnect_window = ticks;
        Ok(())
    }
    pub fn address(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }
    pub fn state(&self) -> &A {
        &self.game
    }
    pub fn playing(&self) -> bool {
        self.peers
            .iter()
            .all(|p| p.as_ref().is_some_and(|p| p.ack != 0))
    }

    /// Drain available controls, advance at most once, then send full state
    /// every other tick and immediately on a lobby transition.
    pub fn step(&mut self) -> io::Result<()> {
        self.tick += 1;
        let was_playing = self.playing();
        let mut packets = Vec::new();
        receive::<A::State, Request<<A::State as Snapshot>::Input>>(
            &self.socket,
            |addr, packet| {
                packets.push((PeerAddr::Udp(addr), packet));
                Ok(())
            },
        )?;
        let mut closed = Vec::new();
        if let Some(ws) = &mut self.ws {
            let (messages, disconnected) = ws.poll(self.tick)?;
            closed = disconnected;
            for (id, bytes) in messages {
                if let Ok(("KDN1", protocol, packet)) =
                    serde_json::from_slice::<(&str, u32, Request<<A::State as Snapshot>::Input>)>(
                        &bytes,
                    )
                    && protocol == A::State::ID
                    // A close can share a read with the last message. An explicit
                    // leave still cancels any reservation, but no other packet can
                    // claim a slot for a socket that is already gone.
                    && (!closed.contains(&id) || matches!(packet, Request::Leave(_)))
                {
                    packets.push((PeerAddr::Ws(id), packet));
                }
            }
        }
        let peers = &mut self.peers;
        for slot in &mut *peers {
            if let Some(peer) = slot {
                if matches!(peer.addr, PeerAddr::Ws(id) if closed.contains(&id)) {
                    if was_playing && self.reconnect_window > 0 {
                        peer.reserved_until
                            .get_or_insert(self.tick.saturating_add(self.reconnect_window));
                        peer.input = Default::default();
                    } else {
                        *slot = None;
                        continue;
                    }
                }
                if peer.reserved_until.is_some_and(|until| self.tick >= until) {
                    *slot = None;
                } else if peer.reserved_until.is_none() && self.tick - peer.last >= TIMEOUT_TICKS {
                    if was_playing && self.reconnect_window > 0 {
                        peer.reserved_until = Some(self.tick.saturating_add(self.reconnect_window));
                        peer.input = Default::default();
                    } else {
                        *slot = None;
                    }
                }
            }
        }
        for (addr, packet) in packets {
            let existing = peers
                .iter()
                .position(|p| p.as_ref().is_some_and(|p| p.addr == addr))
                .or_else(|| match (&addr, &packet) {
                    (PeerAddr::Ws(_), Request::Resume { token, .. }) => {
                        peers.iter().position(|p| {
                            p.as_ref().is_some_and(|p| {
                                matches!(p.addr, PeerAddr::Ws(_))
                                    && p.reserved_until.is_some()
                                    && p.token == *token
                            })
                        })
                    }
                    _ => None,
                });
            let join = match &packet {
                Request::Join(nonce) if N == 2 => Some(*nonce),
                Request::JoinSized { nonce, capacity } if *capacity == N && N != 2 => Some(*nonce),
                _ => None,
            };
            if let Some(nonce) = join {
                let Some(slot) = existing.or_else(|| peers.iter().position(Option::is_none)) else {
                    send_peer::<A::State>(
                        &self.socket,
                        &mut self.ws,
                        addr,
                        Reply::<A::State>::Full(nonce),
                    )?;
                    continue;
                };
                let peer = peers[slot].get_or_insert_with(|| Peer {
                    addr,
                    nonce,
                    token: Uuid::new_v4(),
                    last: self.tick,
                    ack: 0,
                    input: Default::default(),
                    reserved_until: None,
                });
                if peer.nonce == nonce {
                    send_peer::<A::State>(
                        &self.socket,
                        &mut self.ws,
                        addr,
                        Reply::<A::State>::Welcome {
                            nonce,
                            slot,
                            token: peer.token,
                        },
                    )?;
                }
            } else if let Some(slot) = existing
                && let Some(peer) = &mut peers[slot]
            {
                match packet {
                    Request::Input {
                        token,
                        seq,
                        round,
                        input,
                    } if token == peer.token
                        && seq > peer.ack
                        && peer.reserved_until.is_none()
                        && (round == self.round || peer.ack == 0) =>
                    {
                        peer.ack = seq;
                        peer.last = self.tick;
                        peer.input = if round == self.round {
                            input
                        } else {
                            Default::default()
                        };
                    }
                    Request::Resume { token, seq, round }
                        if token == peer.token && seq > peer.ack
                                // A reserved client may have missed every snapshot
                                // since the lobby became a match. Resume never moves it.
                                && (round == self.round || (peer.reserved_until.is_some()
                                    && round.checked_add(1) == Some(self.round))) =>
                    {
                        peer.addr = addr;
                        peer.ack = seq;
                        peer.last = self.tick;
                        peer.input = Default::default();
                        peer.reserved_until = None;
                    }
                    Request::Leave(token) if token == peer.token => peers[slot] = None,
                    _ => {}
                }
            }
        }
        let playing = self.playing();
        if playing != was_playing {
            self.round += 1;
            self.game.reset()?;
            for slot in &mut self.peers {
                if let Some(peer) = slot {
                    // Reservations belong only to the current match. Counting one
                    // as ready here could start the next race with an absent player.
                    if peer.reserved_until.is_some() {
                        *slot = None;
                    } else {
                        peer.input = Default::default();
                    }
                }
            }
        }
        if playing {
            self.game.tick(self.peers.each_ref().map(|slot| {
                slot.as_ref()
                    .filter(|p| p.reserved_until.is_none() && self.tick - p.last < HOLD_TICKS)
                    .map(|p| p.input)
                    .unwrap_or_default()
            }))?;
        }
        if (self.tick.is_multiple_of(2) || playing != was_playing)
            && self.peers.iter().flatten().any(|p| p.ack != 0)
        {
            let state = self.game.snapshot()?;
            if !state.valid() {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "Invalid server snapshot",
                ));
            }
            for peer in self
                .peers
                .iter()
                .flatten()
                .filter(|p| p.ack != 0 && p.reserved_until.is_none())
            {
                send_peer::<A::State>(
                    &self.socket,
                    &mut self.ws,
                    peer.addr,
                    Reply::State {
                        token: peer.token,
                        tick: self.tick,
                        round: self.round,
                        ack: peer.ack,
                        playing,
                        game: state.as_ref(),
                    },
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Waiting,
    Playing,
    Full,
    Disconnected,
}

/// Client-local measurements, sampled in fixed ticks. No wall clock or peer
/// address is needed. Counters span one connection, including rematches.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct ClientStats {
    /// Snapshots accepted in increasing server tick order.
    pub snapshots: u64,
    /// Duplicate or out-of-order snapshots from this session.
    pub stale_snapshots: u64,
    /// Local ticks since the newest snapshot arrived.
    pub snapshot_age: Option<u64>,
    /// Age of the acknowledged control on arrival, including server scheduling.
    pub ack_delay: Option<u64>,
    /// Controls retained for local prediction.
    pub pending_inputs: usize,
}

struct Session<G> {
    snapshots: u64,
    stale_snapshots: u64,
    ack_delay: Option<u64>,
    nonce: Uuid,
    token: Option<Uuid>,
    slot: usize,
    last: u64,
    round: u64,
    status: Status,
    resume_seq: Option<u64>,
    samples: VecDeque<(u64, G)>,
}

/// Local input history and remote snapshots have independent bounded windows.
/// Reconnect a timed-out client when the server reserves its slot, or create
/// a new client to join a fresh lobby.
pub struct Client<G: Snapshot, const N: usize = 2> {
    socket: UdpSocket,
    server: SocketAddr,
    tick: u64,
    session: Session<G>,
    pending: VecDeque<(u64, G::Input)>,
}

impl<G: Snapshot, const N: usize> Client<G, N> {
    pub fn connect(server: SocketAddr) -> io::Result<Self> {
        check_capacity::<N>()?;
        if server.ip().is_unspecified() || server.port() == 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Expected a concrete server address and port",
            ));
        }
        let socket = UdpSocket::bind(if server.ip().is_loopback() {
            if server.is_ipv4() {
                "127.0.0.1:0"
            } else {
                "[::1]:0"
            }
        } else if server.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            server,
            tick: 0,
            pending: VecDeque::new(),
            session: Session {
                snapshots: 0,
                stale_snapshots: 0,
                ack_delay: None,
                nonce: Uuid::new_v4(),
                token: None,
                slot: 0,
                last: 0,
                round: 0,
                status: Status::Connecting,
                resume_seq: None,
                samples: VecDeque::new(),
            },
        })
    }
    pub fn stats(&self) -> ClientStats {
        let s = &self.session;
        ClientStats {
            snapshots: s.snapshots,
            stale_snapshots: s.stale_snapshots,
            snapshot_age: s.samples.back().map(|_| self.tick - s.last),
            ack_delay: s.ack_delay,
            pending_inputs: self.pending.len(),
        }
    }
    pub fn status(&self) -> Status {
        self.session.status
    }
    pub fn player(&self) -> Option<usize> {
        self.session.token.map(|_| self.session.slot)
    }
    pub fn latest(&self) -> Option<(u64, &G)> {
        self.session.samples.back().map(|(t, g)| (*t, g))
    }
    /// Rebuild local presentation from the latest accepted state, replaying
    /// at most 32 unacknowledged controls. The authoritative state is untouched.
    pub fn predicted(&self) -> Option<G> {
        let mut game = self.latest()?.1.clone();
        if self.status() == Status::Playing {
            for (_, input) in &self.pending {
                game.predict(self.session.slot, *input);
            }
        }
        Some(game)
    }
    /// Remote presentation a few ticks behind the last server clock estimate.
    /// Clamp to received samples instead of extrapolating across an outage.
    pub fn interpolate(&self, delay: u64) -> Option<(&G, &G, f32)> {
        let (tick, latest) = self.latest()?;
        let target = tick
            .saturating_add(self.tick - self.session.last)
            .saturating_sub(delay);
        let mut before = self.session.samples.front()?;
        for after in &self.session.samples {
            if after.0 >= target {
                let fraction =
                    target.saturating_sub(before.0) as f32 / (after.0 - before.0).max(1) as f32;
                return Some((&before.1, &after.1, fraction));
            }
            before = after;
        }
        Some((latest, latest, 0.0))
    }
    /// Apply fresh snapshots before sending this tick's controls. Lost
    /// snapshots require no retransmission because each one is self-contained.
    pub fn step(&mut self, input: G::Input) -> io::Result<()> {
        let s = &mut self.session;
        if matches!(s.status, Status::Disconnected | Status::Full) {
            return Ok(());
        }
        self.tick += 1;
        receive::<G, Reply<G>>(&self.socket, |addr, packet| {
            if addr != self.server {
                return Ok(());
            }
            match packet {
                Reply::Welcome { nonce, token, slot }
                    if nonce == s.nonce && slot < N && s.token.is_none() =>
                {
                    s.token = Some(token);
                    s.slot = slot;
                    s.last = self.tick;
                    s.status = Status::Waiting;
                }
                Reply::Full(nonce) if nonce == s.nonce && s.token.is_none() => {
                    s.status = Status::Full
                }
                Reply::State {
                    token,
                    tick,
                    round,
                    ack,
                    playing,
                    game,
                } if Some(token) == s.token
                    && ack < self.tick
                    && s.resume_seq.is_none_or(|seq| ack >= seq)
                    && game.valid() =>
                {
                    if s.samples.back().is_some_and(|(t, _)| tick <= *t) {
                        s.stale_snapshots += 1;
                        return Ok(());
                    }
                    s.snapshots += 1;
                    s.ack_delay = Some(self.tick - ack);
                    if s.round != round {
                        s.samples.clear();
                        self.pending.clear();
                        s.round = round;
                    }
                    s.resume_seq = None;
                    s.status = if playing {
                        Status::Playing
                    } else {
                        Status::Waiting
                    };
                    s.last = self.tick;
                    if s.samples.len() == HISTORY {
                        s.samples.pop_front();
                    }
                    s.samples.push_back((tick, game));
                    while self.pending.front().is_some_and(|(seq, _)| *seq <= ack) {
                        self.pending.pop_front();
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
        if self.tick - s.last >= TIMEOUT_TICKS {
            s.status = Status::Disconnected;
            self.pending.clear();
        } else if let Some(token) = s.token {
            if s.resume_seq.is_some() {
                return send::<G>(
                    &self.socket,
                    self.server,
                    Request::<G::Input>::Resume {
                        token,
                        seq: self.tick,
                        round: s.round,
                    },
                );
            }
            let input = if s.status == Status::Playing {
                if self.pending.len() == HISTORY {
                    self.pending.pop_front();
                }
                self.pending.push_back((self.tick, input));
                input
            } else {
                G::Input::default()
            };
            send::<G>(
                &self.socket,
                self.server,
                Request::Input {
                    token,
                    seq: self.tick,
                    round: s.round,
                    input,
                },
            )?;
        } else if s.status == Status::Connecting && (self.tick - 1).is_multiple_of(12) {
            send::<G>(
                &self.socket,
                self.server,
                if N == 2 {
                    Request::<G::Input>::Join(s.nonce)
                } else {
                    Request::<G::Input>::JoinSized {
                        nonce: s.nonce,
                        capacity: N,
                    }
                },
            )?;
        }
        Ok(())
    }
    /// Retry a timed-out connection using the same socket, slot, and token.
    /// The server must still have the slot reserved. If it has expired, this
    /// attempt times out and a fresh client can join the lobby instead.
    pub fn reconnect(&mut self) -> io::Result<()> {
        if self.session.status != Status::Disconnected || self.session.token.is_none() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "No disconnected session to reconnect",
            ));
        }
        self.session.status = Status::Connecting;
        self.session.resume_seq = Some(self.tick + 1);
        self.session.last = self.tick;
        self.pending.clear();
        Ok(())
    }
    pub fn leave(&mut self) -> io::Result<()> {
        self.session.status = Status::Disconnected;
        self.pending.clear();
        if let Some(token) = self.session.token.take() {
            send::<G>(&self.socket, self.server, Request::<G::Input>::Leave(token))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
