use super::*;

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
struct Track([i32; 2]);

impl Snapshot for Track {
    type Input = i8;
    const ID: u32 = 81;
    fn predict(&mut self, player: usize, input: i8) {
        self.0[player] += input.signum() as i32;
    }
}

impl Game for Track {
    fn advance(&mut self, inputs: [i8; 2]) {
        for (player, input) in inputs.into_iter().enumerate() {
            self.predict(player, input);
        }
    }
}

fn server() -> Server<Track> {
    Server::bind("127.0.0.1:0".parse().unwrap()).unwrap()
}
fn pair() -> (Server<Track>, Client<Track>, Client<Track>) {
    let mut server = server();
    let mut a = Client::connect(server.address().unwrap()).unwrap();
    let mut b = Client::connect(server.address().unwrap()).unwrap();
    for _ in 0..16 {
        a.step(0).unwrap();
        server.step().unwrap();
    }
    assert_eq!(a.status(), Status::Waiting);
    for _ in 0..16 {
        a.step(0).unwrap();
        b.step(0).unwrap();
        server.step().unwrap();
    }
    assert_eq!((a.player(), b.player()), (Some(0), Some(1)));
    assert_eq!((a.status(), b.status()), (Status::Playing, Status::Playing));
    (server, a, b)
}

#[test]
fn two_players_predict_reconcile_interpolate_and_reject_a_third() {
    let (mut s, mut a, mut b) = pair();
    let mut third = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for tick in 1..=40 {
        a.step(1).unwrap();
        b.step(-1).unwrap();
        third.step(1).unwrap();
        assert_eq!(a.predicted().unwrap().0[0], tick);
        assert_eq!(b.predicted().unwrap().0[1], -tick);
        s.step().unwrap();
        assert_eq!(s.state().0, [tick, -tick]);
    }
    assert_eq!(third.status(), Status::Full);
    let (x, y, alpha) = a.interpolate(4).unwrap();
    assert_eq!(alpha, 0.5);
    assert_eq!((x.0[1] + y.0[1]) / 2, -35);
    for _ in 0..10 {
        a.step(0).unwrap();
        b.step(0).unwrap();
        s.step().unwrap();
    }
    for client in [a, b] {
        assert_eq!(client.latest().unwrap().1, s.state());
        assert_eq!(client.predicted().unwrap(), *s.state());
    }
}

#[test]
fn invalid_packets_old_sequences_and_spoofed_slots_do_not_move_players() {
    let (mut s, mut a, b) = pair();
    let dest = s.address().unwrap();
    let token = a.session.token.unwrap();
    for payload in [
        &b"bad"[..],
        &[1; MAX_BYTES + 64],
        br#"["KDN0",81,{"Join":null}]"#,
    ] {
        a.socket.send_to(payload, dest).unwrap();
    }
    let packet = |seq| Request::Input {
        token,
        seq,
        round: a.session.round,
        input: 1i8,
    };
    send::<Track>(&b.socket, dest, packet(999)).unwrap();
    send::<Track>(&a.socket, dest, packet(a.tick)).unwrap();
    send::<Track>(&a.socket, dest, packet(a.tick - 1)).unwrap();
    send::<Track>(
        &a.socket,
        dest,
        Request::Input {
            token,
            seq: a.tick + 1000,
            round: a.session.round.wrapping_sub(1),
            input: 1i8,
        },
    )
    .unwrap();
    s.step().unwrap();
    assert_eq!(s.state().0, [0, 0]);
    a.step(-1).unwrap();
    s.step().unwrap();
    assert_eq!(s.state().0, [-1, 0]);
}

#[test]
fn lost_peer_stops_then_resets_and_replacement_starts_fresh() {
    let (mut s, mut a, mut b) = pair();
    b.step(1).unwrap();
    for _ in 0..TIMEOUT_TICKS + 6 {
        a.step(1).unwrap();
        s.step().unwrap();
        assert!(s.state().0[1] <= HOLD_TICKS as i32);
    }
    assert_eq!(a.status(), Status::Waiting);
    assert_eq!(*s.state(), Track::default());
    let mut c = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..20 {
        a.step(0).unwrap();
        c.step(-1).unwrap();
        b.step(1).unwrap(); // expired token
        s.step().unwrap();
    }
    assert_eq!(c.player(), Some(1));
    assert_eq!(s.state().0[0], 0);
    assert!(s.state().0[1] < 0);
    c.leave().unwrap();
    s.step().unwrap();
    assert!(!s.playing());
    for _ in 0..TIMEOUT_TICKS + 5 {
        a.step(0).unwrap();
    }
    assert_eq!(a.status(), Status::Disconnected);
}

#[test]
fn delayed_lossy_link_converges_without_replaying_old_snapshots() {
    // Bidirectional loopback relay. Drop every fifth packet, reverse batches,
    // duplicate a few and vary transit time in fixed ticks, without sleeps.
    let mut s = server();
    let relay = UdpSocket::bind("127.0.0.1:0").unwrap();
    relay.set_nonblocking(true).unwrap();
    let mut a = Client::<Track>::connect(relay.local_addr().unwrap()).unwrap();
    let mut b = Client::<Track>::connect(s.address().unwrap()).unwrap();
    let mut queue = Vec::new();
    let mut count = 0;
    let mut last = 0;
    let mut moved = false;
    let mut local = None;
    for now in 0..360 {
        let direction = if now < 80 {
            1
        } else if now < 150 {
            -1
        } else {
            0
        };
        a.step(direction).unwrap();
        b.step(-direction).unwrap();
        s.step().unwrap();
        if let Some((tick, game)) = a.latest() {
            assert!(tick >= last);
            moved |= game.0.iter().all(|&x| x != 0);
            last = tick;
        }
        let mut buf = [0; MAX_BYTES];
        while let Ok((len, from)) = relay.recv_from(&mut buf) {
            let to = if from == s.address().unwrap() {
                local.unwrap()
            } else {
                local = Some(from);
                s.address().unwrap()
            };
            count += 1;
            if count % 5 == 0 {
                continue;
            }
            queue.push((now + 3 + count % 4, to, buf[..len].to_vec()));
            if count % 7 == 0 {
                queue.push((now + 12, to, buf[..len].to_vec()));
            }
        }
        for index in (0..queue.len()).rev() {
            if queue[index].0 <= now {
                let (_, to, data) = queue.swap_remove(index);
                relay.send_to(&data, to).unwrap();
            }
        }
    }
    assert!(moved && count > 300);
    assert_eq!(a.status(), Status::Playing);
    assert_eq!(a.predicted().unwrap(), *s.state());
    assert_eq!(a.latest().unwrap().1, s.state());
    assert_eq!(b.latest().unwrap().1, s.state());
}

#[test]
fn no_response_times_out_and_late_peers_cannot_claim_a_slot() {
    let mut s = server();
    let mut client = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..TIMEOUT_TICKS {
        client.step(1).unwrap();
    }
    assert_eq!(client.status(), Status::Disconnected);
    // An abandoned join cannot become an active player or reserve forever.
    s.step().unwrap();
    assert!(!s.playing());
    for _ in 0..TIMEOUT_TICKS {
        s.step().unwrap();
    }
    assert!(s.peers.iter().all(Option::is_none));
    assert!(Client::<Track>::connect("0.0.0.0:47717".parse().unwrap()).is_err());
}

#[test]
fn multiple_inputs_per_tick_cannot_speed_up_a_player() {
    let (mut s, a, _b) = pair();
    let send_input = |seq, input: i8| {
        send::<Track>(
            &a.socket,
            s.address().unwrap(),
            Request::Input {
                token: a.session.token.unwrap(),
                round: a.session.round,
                seq: a.tick + seq,
                input,
            },
        )
        .unwrap();
    };
    for seq in 1u64..10 {
        send_input(seq, 1);
    }
    send_input(11, -1);
    send_input(10, 1);
    s.step().unwrap();
    assert_eq!(s.state().0, [-1, 0]);
}

#[test]
fn authoritative_snapshot_is_built_once_per_broadcast_and_rejected_when_invalid() {
    use std::cell::Cell;
    #[derive(Clone, Serialize, Deserialize)]
    struct Message(String);
    impl Snapshot for Message {
        type Input = ();
        const ID: u32 = 42;
        fn valid(&self) -> bool {
            !self.0.is_empty()
        }
    }
    struct Host {
        builds: Cell<usize>,
        value: Message,
    }
    impl Authority for Host {
        type State = Message;
        fn reset(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn tick(&mut self, _: [(); 2]) -> io::Result<()> {
            Ok(())
        }
        fn snapshot(&self) -> io::Result<Cow<'_, Message>> {
            self.builds.set(self.builds.get() + 1);
            Ok(Cow::Borrowed(&self.value))
        }
    }
    let host = Host {
        builds: Cell::new(0),
        value: Message("ok".into()),
    };
    let mut server = Server::bind_with("127.0.0.1:0".parse().unwrap(), host).unwrap();
    for _ in 0..8 {
        server.step().unwrap();
    }
    assert_eq!(server.state().builds.get(), 0);
    let mut a = Client::<Message>::connect(server.address().unwrap()).unwrap();
    let mut b = Client::<Message>::connect(server.address().unwrap()).unwrap();
    for _ in 0..16 {
        a.step(()).unwrap();
        b.step(()).unwrap();
        server.step().unwrap();
    }
    assert!(server.playing());
    let before = server.state().builds.get();
    for _ in 0..4 {
        server.step().unwrap();
    }
    assert_eq!(server.state().builds.get(), before + 2);
    server.game.value.0.clear();
    server.step().unwrap();
    assert_eq!(server.step().unwrap_err().kind(), ErrorKind::InvalidData);
    server.game.value.0 = "x".repeat(MAX_BYTES);
    server.step().unwrap();
    assert_eq!(server.step().unwrap_err().kind(), ErrorKind::InvalidInput);
}

#[test]
fn diagnostics_distinguish_fresh_and_replayed_samples_without_refreshing_timeout() {
    let (s, mut a, _b) = pair();
    let before = a.stats();
    assert!(before.snapshots > 0);
    assert!(before.ack_delay.is_some());
    // Drain any last broadcast, then deliver a duplicate from the same endpoint.
    a.step(0).unwrap();
    let tick = a.latest().unwrap().0;
    let before = a.stats();
    send::<Track>(
        &s.socket,
        a.socket.local_addr().unwrap(),
        Reply::State {
            token: a.session.token.unwrap(),
            tick,
            round: s.round,
            ack: a.tick,
            playing: true,
            game: Track([9, 9]),
        },
    )
    .unwrap();
    a.step(1).unwrap();
    let after = a.stats();
    assert_eq!(after.snapshots, before.snapshots);
    assert_eq!(after.stale_snapshots, before.stale_snapshots + 1);
    assert_eq!(after.snapshot_age, before.snapshot_age.map(|age| age + 1));
    assert_eq!(after.ack_delay, before.ack_delay);
    assert_eq!(after.pending_inputs, before.pending_inputs + 1);
    assert_eq!(a.latest().unwrap().1, s.state());
    for _ in 0..TIMEOUT_TICKS {
        a.step(0).unwrap();
    }
    assert_eq!(a.status(), Status::Disconnected);
    assert_eq!(a.stats().pending_inputs, 0);
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
struct Multi {
    ticks: u64,
    controls: Vec<i8>,
}
impl Snapshot for Multi {
    type Input = i8;
    const ID: u32 = 105;
}
impl<const N: usize> Game<N> for Multi {
    fn advance(&mut self, inputs: [i8; N]) {
        self.ticks += 1;
        self.controls = inputs.to_vec();
    }
}

fn capacity<const N: usize>() {
    let mut server = Server::<Multi, N>::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut clients: Vec<_> = (0..N + 1)
        .map(|_| Client::<Multi, N>::connect(server.address().unwrap()).unwrap())
        .collect();
    for _ in 0..30 {
        for client in &mut clients {
            client.step(1).unwrap();
        }
        server.step().unwrap();
    }
    assert!(server.playing());
    for (i, client) in clients[..N].iter().enumerate() {
        assert_eq!(client.player(), Some(i));
        assert_eq!(client.status(), Status::Playing);
    }
    assert_eq!(clients[N].status(), Status::Full);
    assert_eq!(server.state().controls, vec![1; N]);
}

#[test]
fn four_and_eight_player_lobbies_and_capacity_mismatch() {
    capacity::<4>();
    capacity::<8>();
    assert!(Server::<Multi, 1>::bind("127.0.0.1:0".parse().unwrap()).is_err());
    assert!(Client::<Multi, 9>::connect("127.0.0.1:1234".parse().unwrap()).is_err());
    let mut server = Server::<Multi, 4>::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut wrong = Client::<Multi>::connect(server.address().unwrap()).unwrap();
    let mut wrong_game = Client::<Track, 4>::connect(server.address().unwrap()).unwrap();
    for _ in 0..TIMEOUT_TICKS + 1 {
        wrong.step(1).unwrap();
        wrong_game.step(1).unwrap();
        server.step().unwrap();
    }
    assert_eq!(wrong.status(), Status::Disconnected);
    assert_eq!(wrong_game.status(), Status::Disconnected);
    assert!(server.peers.iter().all(Option::is_none));
}

#[test]
fn reserved_player_reconnects_without_reset_or_stale_input() {
    let mut s = server();
    s.set_reconnect_window(30).unwrap();
    let mut a = Client::<Track>::connect(s.address().unwrap()).unwrap();
    let mut b = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..20 {
        a.step(0).unwrap();
        b.step(0).unwrap();
        s.step().unwrap();
    }
    b.step(1).unwrap();
    s.step().unwrap();
    for _ in 0..TIMEOUT_TICKS {
        a.step(1).unwrap();
        s.step().unwrap();
    }
    assert!(s.playing());
    let before = s.state().clone();
    assert!(before.0[0] > 0 && before.0[1] <= HOLD_TICKS as i32);
    assert!(s.peers[1].as_ref().unwrap().reserved_until.is_some());
    let mut intruder = Client::<Track>::connect(s.address().unwrap()).unwrap();
    intruder.step(0).unwrap();
    s.step().unwrap();
    intruder.step(0).unwrap();
    assert_eq!(intruder.status(), Status::Full);
    let token = b.session.token.unwrap();
    send::<Track>(
        &b.socket,
        s.address().unwrap(),
        Request::Input {
            token,
            seq: b.tick + 999,
            round: s.round,
            input: 1,
        },
    )
    .unwrap();
    send::<Track>(
        &intruder.socket,
        s.address().unwrap(),
        Request::<i8>::Resume {
            token,
            seq: b.tick + 999,
            round: s.round,
        },
    )
    .unwrap();
    s.step().unwrap();
    assert!(s.peers[1].as_ref().unwrap().reserved_until.is_some());
    assert_eq!(s.state().0[1], before.0[1]);
    for _ in 0..TIMEOUT_TICKS * 2 {
        b.step(0).unwrap();
    }
    assert_eq!(b.status(), Status::Disconnected);
    b.reconnect().unwrap();
    for _ in 0..12 {
        a.step(0).unwrap();
        b.step(0).unwrap();
        s.step().unwrap();
    }
    assert_eq!(b.status(), Status::Playing);
    assert_eq!(b.player(), Some(1));
    assert!(s.state().0[0] >= before.0[0]);
    assert_eq!(s.state().0[1], before.0[1]);
    b.step(1).unwrap();
    s.step().unwrap();
    assert_eq!(s.state().0[1], before.0[1] + 1);
}

#[test]
fn reconnect_reservation_expires_and_resets_match() {
    let mut s = server();
    s.set_reconnect_window(5).unwrap();
    let mut a = Client::<Track>::connect(s.address().unwrap()).unwrap();
    let mut b = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..20 {
        a.step(1).unwrap();
        b.step(1).unwrap();
        s.step().unwrap();
    }
    for _ in 0..TIMEOUT_TICKS + 6 {
        a.step(1).unwrap();
        s.step().unwrap();
    }
    assert!(!s.playing());
    assert_eq!(*s.state(), Track::default());
    let mut replacement = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..20 {
        a.step(0).unwrap();
        replacement.step(0).unwrap();
        s.step().unwrap();
    }
    assert_eq!(replacement.player(), Some(1));
    assert!(s.playing());
    b.session.status = Status::Disconnected;
    b.tick += TIMEOUT_TICKS;
    b.reconnect().unwrap();
    for _ in 0..TIMEOUT_TICKS {
        a.step(0).unwrap();
        replacement.step(0).unwrap();
        b.step(1).unwrap();
        s.step().unwrap();
    }
    assert_eq!(b.status(), Status::Disconnected);
    assert!(s.playing());
}

#[test]
fn leaving_cancels_other_players_reservations() {
    let mut s = server();
    s.set_reconnect_window(300).unwrap();
    let mut a = Client::<Track>::connect(s.address().unwrap()).unwrap();
    let mut b = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..16 {
        a.step(1).unwrap();
        b.step(0).unwrap();
        s.step().unwrap();
    }
    for _ in 0..TIMEOUT_TICKS + 2 {
        a.step(1).unwrap();
        s.step().unwrap();
    }
    assert!(s.playing());
    a.leave().unwrap();
    s.step().unwrap();
    assert!(s.peers.iter().all(Option::is_none));
    let mut replacement = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..16 {
        replacement.step(1).unwrap();
        s.step().unwrap();
    }
    assert_eq!(replacement.status(), Status::Waiting);
    assert_eq!(s.state(), &Track::default());
}

#[test]
fn missing_start_and_first_resume_reply_preserves_match() {
    let mut s = server();
    s.set_reconnect_window(60).unwrap();
    let mut a = Client::<Track>::connect(s.address().unwrap()).unwrap();
    let mut b = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..12 {
        a.step(0).unwrap();
        s.step().unwrap();
    }
    // Simulate one-way loss from the moment the other player joins.
    let drop_states = |c: &Client<Track>| {
        let mut buf = [0; MAX_BYTES];
        while c.socket.recv(&mut buf).is_ok() {}
    };
    for _ in 0..TIMEOUT_TICKS + 12 {
        drop_states(&a);
        a.step(-1).unwrap();
        b.step(1).unwrap();
        s.step().unwrap();
    }
    assert_eq!(a.status(), Status::Disconnected);
    assert!(s.peers[0].as_ref().unwrap().reserved_until.is_some());
    let progress = s.state().0[1];
    assert!(progress > 0);
    a.reconnect().unwrap();
    for step in 0..14 {
        if step < 4 {
            drop_states(&a);
        }
        a.step(0).unwrap();
        b.step(1).unwrap();
        s.step().unwrap();
    }
    assert_eq!(a.status(), Status::Playing);
    assert_eq!(a.player(), Some(0));
    assert!(a.latest().unwrap().1.0[1] > progress);
    assert_eq!(s.state().0[0], 0);
}

struct RawWs {
    socket: std::net::TcpStream,
    bytes: Vec<u8>,
    handshake: Option<String>,
}
impl RawWs {
    fn connect(addr: SocketAddr) -> Self {
        use std::io::Write;
        let mut socket = std::net::TcpStream::connect(addr).unwrap();
        socket.set_nodelay(true).unwrap();
        socket.write_all(b"GET /race HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
        socket.set_nonblocking(true).unwrap();
        Self {
            socket,
            bytes: Vec::new(),
            handshake: None,
        }
    }
    fn frame(&mut self, opcode: u8, fin: bool, bytes: &[u8]) {
        use std::io::Write;
        let mut frame = vec![if fin { 128 | opcode } else { opcode }];
        if bytes.len() < 126 {
            frame.push(128 | bytes.len() as u8);
        } else {
            frame.push(128 | 126);
            frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        let mask = [11, 22, 33, 44];
        frame.extend_from_slice(&mask);
        frame.extend(bytes.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.socket.write_all(&frame).unwrap();
    }
    fn send<G: Snapshot>(&mut self, packet: impl Serialize) {
        self.frame(
            1,
            true,
            &serde_json::to_vec(&("KDN1", G::ID, packet)).unwrap(),
        );
    }
    fn read(&mut self) -> Vec<(u8, Vec<u8>)> {
        use std::io::Read;
        let mut buf = [0; 8192];
        loop {
            match self.socket.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.bytes.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => panic!("WebSocket read failed: {e}"),
            }
        }
        if self.handshake.is_none() {
            let Some(end) = self.bytes.windows(4).position(|b| b == b"\r\n\r\n") else {
                return Vec::new();
            };
            self.handshake =
                Some(String::from_utf8(self.bytes.drain(..end + 4).collect()).unwrap());
        }
        let mut frames = Vec::new();
        while self.bytes.len() >= 2 {
            assert_eq!(self.bytes[1] & 128, 0, "server frames must be unmasked");
            let (offset, len) = if self.bytes[1] == 126 {
                if self.bytes.len() < 4 {
                    break;
                }
                (
                    4,
                    u16::from_be_bytes([self.bytes[2], self.bytes[3]]) as usize,
                )
            } else {
                (2, self.bytes[1] as usize)
            };
            if self.bytes.len() < offset + len {
                break;
            }
            frames.push((
                self.bytes[0] & 15,
                self.bytes[offset..offset + len].to_vec(),
            ));
            self.bytes.drain(..offset + len);
        }
        frames
    }
}

struct Browser<G: Snapshot, const N: usize = 2> {
    wire: RawWs,
    nonce: Uuid,
    token: Option<Uuid>,
    slot: Option<usize>,
    seq: u64,
    round: u64,
    latest: Option<G>,
}
impl<G: Snapshot, const N: usize> Browser<G, N> {
    fn connect(addr: SocketAddr) -> Self {
        Self {
            wire: RawWs::connect(addr),
            nonce: Uuid::new_v4(),
            token: None,
            slot: None,
            seq: 0,
            round: 0,
            latest: None,
        }
    }
    fn step(&mut self, input: G::Input) {
        self.seq += 1;
        for (opcode, bytes) in self.wire.read() {
            assert_eq!(opcode, 1);
            let (magic, id, reply): (String, u32, Reply<G>) =
                serde_json::from_slice(&bytes).unwrap();
            assert_eq!((magic.as_str(), id), ("KDN1", G::ID));
            match reply {
                Reply::Welcome { nonce, token, slot } => {
                    assert_eq!(nonce, self.nonce);
                    self.token = Some(token);
                    self.slot = Some(slot);
                }
                Reply::State {
                    token, game, round, ..
                } => {
                    assert_eq!(Some(token), self.token);
                    self.latest = Some(game);
                    self.round = round;
                }
                Reply::Full(_) => panic!("unexpected full session"),
            }
        }
        if let Some(token) = self.token {
            self.wire.send::<G>(Request::Input {
                token,
                seq: self.seq,
                round: self.round,
                input,
            });
        } else {
            self.wire.send::<G>(if N == 2 {
                Request::<G::Input>::Join(self.nonce)
            } else {
                Request::JoinSized {
                    nonce: self.nonce,
                    capacity: N,
                }
            });
        }
    }
}

#[test]
fn websocket_rfc_handshake_masking_fragmentation_ping_close_and_size_limit() {
    let mut transport = ws::Transport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut client = RawWs::connect(transport.address().unwrap());
    transport.poll(1).unwrap();
    client.read();
    assert!(
        client
            .handshake
            .as_ref()
            .unwrap()
            .starts_with("HTTP/1.1 101")
    );
    assert!(
        client
            .handshake
            .as_ref()
            .unwrap()
            .contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
    );
    client.frame(1, false, b"hello ");
    client.frame(9, true, b"pulse");
    client.frame(0, true, b"world");
    client.frame(2, true, &[42; MAX_BYTES]);
    let (messages, closed) = transport.poll(2).unwrap();
    assert!(closed.is_empty());
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].1, b"hello world");
    assert_eq!(messages[1].1, vec![42; MAX_BYTES]);
    assert_eq!(client.read(), vec![(10, b"pulse".to_vec())]);
    transport.send(messages[0].0, &[b'a'; MAX_BYTES], false);
    assert_eq!(client.read(), vec![(1, vec![b'a'; MAX_BYTES])]);
    transport.send(messages[0].0, b"binary", true);
    assert_eq!(client.read(), vec![(2, b"binary".to_vec())]);
    client.frame(8, true, &1000u16.to_be_bytes());
    let (_, closed) = transport.poll(3).unwrap();
    assert_eq!(closed, vec![messages[0].0]);
    assert_eq!(client.read(), vec![(8, 1000u16.to_be_bytes().to_vec())]);
    for fragmented in [false, true] {
        let mut client = RawWs::connect(transport.address().unwrap());
        transport.poll(4).unwrap();
        client.read();
        if fragmented {
            client.frame(1, false, &[b'x'; 700]);
            client.frame(0, true, &[b'x'; 600]);
        } else {
            client.frame(2, true, &[0; MAX_BYTES + 1]);
        }
        let (messages, closed) = transport.poll(5).unwrap();
        assert!(messages.is_empty());
        assert_eq!(closed.len(), 1);
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
struct Match {
    tick: u32,
    scores: [i32; 2],
    done: bool,
}
impl Snapshot for Match {
    type Input = i8;
    const ID: u32 = 106;
}
impl Game for Match {
    fn advance(&mut self, inputs: [i8; 2]) {
        if self.done {
            return;
        }
        self.tick += 1;
        for (score, input) in self.scores.iter_mut().zip(inputs) {
            *score += i32::from(input);
        }
        self.done = self.tick == 60;
    }
}
#[test]
fn native_udp_and_websocket_complete_one_authoritative_match() {
    let mut s = Server::<Match>::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    assert_eq!(s.ws_address(), None);
    let addr = s.enable_websocket("127.0.0.1:0".parse().unwrap()).unwrap();
    assert_eq!(s.ws_address(), Some(addr));
    assert_eq!(
        s.enable_websocket(addr).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    let mut a = Client::<Match>::connect(s.address().unwrap()).unwrap();
    // Establish native Player 1 before the browser joins.
    for _ in 0..8 {
        a.step(0).unwrap();
        s.step().unwrap();
    }
    let mut b = Browser::<Match>::connect(addr);
    for _ in 0..100 {
        a.step(1).unwrap();
        b.step(-1);
        s.step().unwrap();
    }
    for _ in 0..10 {
        a.step(0).unwrap();
        b.step(0);
        s.step().unwrap();
    }
    assert_eq!((a.player(), b.slot), (Some(0), Some(1)));
    assert!(s.state().done);
    assert!(s.state().scores[0] > 0 && s.state().scores[1] < 0);
    assert_eq!(a.latest().unwrap().1, s.state());
    assert_eq!(b.latest.as_ref(), Some(s.state()));
}

#[test]
fn four_players_share_slots_across_udp_and_websocket() {
    let mut s = Server::<Multi, 4>::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = s.enable_websocket("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut udp: Vec<_> = (0..2)
        .map(|_| Client::<Multi, 4>::connect(s.address().unwrap()).unwrap())
        .collect();
    let mut web: Vec<_> = (0..2).map(|_| Browser::<Multi, 4>::connect(addr)).collect();
    for _ in 0..50 {
        for c in &mut udp {
            c.step(1).unwrap();
        }
        for c in &mut web {
            c.step(-1);
        }
        s.step().unwrap();
    }
    // Receive the last broadcast without advancing the authority.
    for c in &mut udp {
        c.step(1).unwrap();
    }
    for c in &mut web {
        c.step(-1);
    }
    assert!(s.playing());
    assert_eq!(s.state().controls, vec![1, 1, -1, -1]);
    for c in &udp {
        assert_eq!(c.latest().unwrap().1.ticks, s.state().ticks);
    }
    for c in &web {
        assert_eq!(c.latest.as_ref().unwrap().ticks, s.state().ticks);
        assert_eq!(c.latest.as_ref().unwrap().controls, s.state().controls);
    }
}

#[test]
fn websocket_reconnects_on_new_connection_only_with_reserved_token_sequence_and_round() {
    let mut s = server();
    s.set_reconnect_window(60).unwrap();
    let addr = s.enable_websocket("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut a = Client::<Track>::connect(s.address().unwrap()).unwrap();
    for _ in 0..8 {
        a.step(0).unwrap();
        s.step().unwrap();
    }
    let mut b = Browser::<Track>::connect(addr);
    for _ in 0..24 {
        a.step(0).unwrap();
        b.step(1);
        s.step().unwrap();
    }
    let before = s.state().clone();
    let slot = b.slot.unwrap();
    let token = b.token.unwrap();
    assert!(before.0[slot] > 0);
    // A new connection cannot take over a live slot, even with its token.
    let mut stranger = RawWs::connect(addr);
    s.step().unwrap();
    stranger.read();
    stranger.send::<Track>(Request::<i8>::Resume {
        token,
        seq: 999,
        round: s.round,
    });
    s.step().unwrap();
    assert!(matches!(
        s.peers[slot].as_ref().unwrap().addr,
        PeerAddr::Ws(1)
    ));
    b.wire.socket.shutdown(std::net::Shutdown::Both).unwrap();
    s.step().unwrap();
    assert!(s.peers[slot].as_ref().unwrap().reserved_until.is_some());
    let reserved = s.state().clone();
    b.wire = RawWs::connect(addr);
    s.step().unwrap();
    b.wire.read();
    for (token, seq, round) in [
        (Uuid::new_v4(), 999, s.round),
        (token, 0, s.round),
        (token, 999, s.round + 1),
    ] {
        b.wire
            .send::<Track>(Request::<i8>::Resume { token, seq, round });
        s.step().unwrap();
        assert!(s.peers[slot].as_ref().unwrap().reserved_until.is_some());
    }
    b.seq += 1;
    b.wire.send::<Track>(Request::<i8>::Resume {
        token,
        seq: b.seq,
        round: b.round,
    });
    s.step().unwrap();
    assert!(s.peers[slot].as_ref().unwrap().reserved_until.is_none());
    assert_eq!(s.state(), &reserved);
    for _ in 0..8 {
        a.step(0).unwrap();
        b.step(0);
        s.step().unwrap();
    }
    assert_eq!(b.latest.as_ref(), Some(&reserved));
    assert!(s.playing());
    b.step(1);
    s.step().unwrap();
    assert_eq!(s.state().0[slot], reserved.0[slot] + 1);
}

#[test]
fn websocket_partial_upgrade_and_frames_wait_without_blocking() {
    use std::io::Write;
    let mut transport = ws::Transport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut stream = std::net::TcpStream::connect(transport.address().unwrap()).unwrap();
    stream.set_nodelay(true).unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: web")
        .unwrap();
    assert!(transport.poll(1).unwrap().0.is_empty());
    stream.write_all(b"socket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
    transport.poll(2).unwrap();
    stream.set_nonblocking(true).unwrap();
    let mut client = RawWs {
        socket: stream,
        bytes: Vec::new(),
        handshake: None,
    };
    client.read();
    assert!(client.handshake.is_some());
    // Masked FIN/text header, then partial mask/payload, then the tail.
    client.socket.write_all(&[0x81, 0x82, 1]).unwrap();
    assert!(transport.poll(3).unwrap().0.is_empty());
    client
        .socket
        .write_all(&[2, 3, 4, b'o' ^ 1, b'k' ^ 2])
        .unwrap();
    assert_eq!(transport.poll(4).unwrap().0[0].1, b"ok");
    // A queued data frame must still be delivered when TCP EOF follows it.
    client.frame(2, true, b"final");
    client.socket.shutdown(std::net::Shutdown::Write).unwrap();
    // The kernel can deliver the last frame and FIN in different reads.
    // Hold the simulation tick fixed so a peer timeout cannot mask a missed FIN.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut messages = Vec::new();
    loop {
        let (batch, closed) = transport.poll(5).unwrap();
        messages.extend(batch);
        if !closed.is_empty() {
            assert_eq!(closed.len(), 1);
            assert_eq!(messages, [(closed[0], b"final".to_vec())]);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "missing TCP EOF");
        std::thread::yield_now();
    }
}

#[test]
fn websocket_rejects_invalid_upgrades_unmasked_frames_utf8_and_control_frames() {
    use std::io::Write;
    let mut transport = ws::Transport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    for header in [
        "POST / HTTP/1.1\r\n",
        "GET / HTTP/1.1\r\nSec-WebSocket-Key: invalid\r\n",
        "GET / HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 12\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
    ] {
        let mut stream = std::net::TcpStream::connect(transport.address().unwrap()).unwrap();
        stream
            .write_all(format!("{header}\r\n").as_bytes())
            .unwrap();
        let (messages, closed) = transport.poll(1).unwrap();
        assert!(messages.is_empty());
        assert_eq!(closed.len(), 1);
    }
    for kind in 0..6 {
        let mut client = RawWs::connect(transport.address().unwrap());
        transport.poll(1).unwrap();
        client.read();
        match kind {
            0 => client.socket.write_all(&[0x81, 1, b'x']).unwrap(), // Unmasked.
            1 => client.frame(1, true, &[255]),                      // Invalid UTF-8.
            2 => client.frame(9, false, b"fragmented ping"),
            3 => client.frame(9, true, &[0; 126]),
            4 => client.frame(0, true, b"unsolicited continuation"),
            _ => client.frame(8, true, &1005u16.to_be_bytes()),
        }
        let (messages, closed) = transport.poll(2).unwrap();
        assert!(messages.is_empty());
        assert_eq!(closed.len(), 1);
    }
    // Upgraded clients that never join must also release their transport slot.
    let _idle = RawWs::connect(transport.address().unwrap());
    let _slow = std::net::TcpStream::connect(transport.address().unwrap()).unwrap();
    transport.poll(10).unwrap();
    assert_eq!(transport.poll(10 + TIMEOUT_TICKS).unwrap().1.len(), 2);
}

#[test]
fn websocket_leave_closes_the_shared_match_without_reserving_a_slot() {
    let mut s = server();
    s.set_reconnect_window(60).unwrap();
    let addr = s.enable_websocket("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut a = Client::<Track>::connect(s.address().unwrap()).unwrap();
    let mut b = Browser::<Track>::connect(addr);
    for _ in 0..20 {
        a.step(1).unwrap();
        b.step(1);
        s.step().unwrap();
    }
    assert!(s.playing());
    b.wire.send::<Track>(Request::<i8>::Leave(b.token.unwrap()));
    b.wire.frame(8, true, &1000u16.to_be_bytes());
    b.wire.socket.shutdown(std::net::Shutdown::Write).unwrap();
    s.step().unwrap();
    assert!(!s.playing());
    assert_eq!(*s.state(), Track::default());
    assert!(s.peers.iter().flatten().all(|p| p.reserved_until.is_none()));
}

#[test]
fn websocket_join_followed_by_close_cannot_hold_a_lobby_slot() {
    let mut s = server();
    let addr = s.enable_websocket("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut abandoned = RawWs::connect(addr);
    s.step().unwrap();
    abandoned.read();
    abandoned.send::<Track>(Request::<i8>::Join(Uuid::new_v4()));
    abandoned.frame(8, true, &1000u16.to_be_bytes());
    abandoned
        .socket
        .shutdown(std::net::Shutdown::Write)
        .unwrap();
    for _ in 0..4 {
        s.step().unwrap();
    }
    assert!(s.peers.iter().all(Option::is_none));
}
