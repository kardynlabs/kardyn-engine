//! Bounded loopback soak: `cargo run -p kardyn-net --example soak --release`.
use kardyn_net::{Client, Game, Server, Snapshot, Status, TIMEOUT_TICKS};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    error::Error,
    io,
    net::{SocketAddr, UdpSocket},
    time::Instant,
};

const SOAK_TICKS: usize = 4_000;
const SETTLE_TICKS: usize = 16;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct State {
    totals: Vec<i64>,
    controls: Vec<i8>,
}
impl Snapshot for State {
    type Input = i8;
    const ID: u32 = 0x534f414b;
}
impl<const N: usize> Game<N> for State {
    fn advance(&mut self, inputs: [i8; N]) {
        self.totals.resize(N, 0);
        for (total, input) in self.totals.iter_mut().zip(inputs) {
            *total += i64::from(input);
        }
        self.controls = inputs.to_vec();
    }
}

// One socket represents the client at the server and the server at the client.
struct Relay {
    socket: UdpSocket,
    server: SocketAddr,
    client: Option<SocketAddr>,
    forwarded: u64,
    dropped: u64,
}
impl Relay {
    fn new(server: SocketAddr) -> io::Result<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            server,
            client: None,
            forwarded: 0,
            dropped: 0,
        })
    }
    fn pump(&mut self, connected: bool) -> io::Result<()> {
        let mut data = [0; 2048];
        loop {
            let (len, from) = match self.socket.recv_from(&mut data) {
                Ok(packet) => packet,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            };
            let to = if from == self.server {
                self.client
            } else {
                self.client = Some(from);
                Some(self.server)
            };
            if connected {
                if let Some(to) = to {
                    self.socket.send_to(&data[..len], to)?;
                    self.forwarded += 1;
                }
            } else {
                self.dropped += 1;
            }
        }
        Ok(())
    }
}

fn step<const N: usize>(
    server: &mut Server<State, N>,
    clients: &mut [Client<State, N>],
    relay: &mut Relay,
    connected: bool,
    inputs: [i8; N],
) -> io::Result<()> {
    relay.pump(connected)?;
    for (client, input) in clients.iter_mut().zip(inputs) {
        client.step(input)?;
    }
    relay.pump(connected)?;
    server.step()?;
    relay.pump(connected)
}

fn run<const N: usize>() -> Result<serde_json::Value, Box<dyn Error>> {
    let started = Instant::now();
    let mut server = Server::<State, N>::bind("127.0.0.1:0".parse()?)?;
    server.set_reconnect_window(120)?;
    let mut relay = Relay::new(server.address()?)?;
    let mut clients: Vec<_> = (0..N)
        .map(|i| {
            Client::<State, N>::connect(if i == 0 {
                relay.socket.local_addr()?
            } else {
                server.address()?
            })
        })
        .collect::<io::Result<_>>()?;
    let mut steps = 0u64;
    for _ in 0..32 {
        step(&mut server, &mut clients, &mut relay, true, [0; N])?;
        steps += 1;
    }
    assert!(server.playing());
    let slots: Vec<_> = clients
        .iter()
        .map(|client| {
            assert_eq!(client.status(), Status::Playing);
            client.player().expect("assigned slot")
        })
        .collect();
    let mut unique_slots = slots.clone();
    unique_slots.sort_unstable();
    assert_eq!(unique_slots, (0..N).collect::<Vec<_>>());

    let mut expected = vec![0i64; N];
    for tick in 0..SOAK_TICKS {
        let inputs = std::array::from_fn(|i| {
            if (tick % 100 < 65) == (i % 2 == 0) {
                1
            } else {
                -1
            }
        });
        step(&mut server, &mut clients, &mut relay, true, inputs)?;
        steps += 1;
        let mut expected_controls = [0; N];
        for (slot, input) in slots.iter().zip(inputs) {
            expected[*slot] += i64::from(input);
            expected_controls[*slot] = input;
        }
        assert_eq!(server.state().controls, expected_controls);
        assert_eq!(server.state().totals, expected);
    }
    for _ in 0..SETTLE_TICKS {
        step(&mut server, &mut clients, &mut relay, true, [0; N])?;
        steps += 1;
    }
    for client in &clients {
        assert_eq!(client.latest().expect("snapshot").1, server.state());
    }
    let snapshots_before_outage: Vec<_> = clients.iter().map(|c| c.stats().snapshots).collect();
    let slot = clients[0].player();
    let before_outage = server.state().clone();
    let mut outage_ticks = 0;
    while clients[0].status() != Status::Disconnected && outage_ticks < TIMEOUT_TICKS + 10 {
        step(&mut server, &mut clients, &mut relay, false, [0; N])?;
        steps += 1;
        outage_ticks += 1;
    }
    assert_eq!(clients[0].status(), Status::Disconnected);
    assert!(server.playing());
    assert_eq!(server.state(), &before_outage);
    clients[0].reconnect()?;
    let mut reconnect_ticks = 0;
    while clients[0].status() != Status::Playing && reconnect_ticks < 30 {
        step(&mut server, &mut clients, &mut relay, true, [0; N])?;
        steps += 1;
        reconnect_ticks += 1;
    }
    assert_eq!(clients[0].status(), Status::Playing);
    assert_eq!(clients[0].player(), slot);
    assert_eq!(server.state(), &before_outage);
    // Resume actual controls for all players to verify input delivery after reconnection.
    for _ in 0..16 {
        step(&mut server, &mut clients, &mut relay, true, [1; N])?;
        steps += 1;
    }
    for (actual, before) in server.state().totals.iter().zip(&before_outage.totals) {
        assert_eq!(*actual, *before + 16);
    }
    for _ in 0..SETTLE_TICKS {
        step(&mut server, &mut clients, &mut relay, true, [0; N])?;
        steps += 1;
    }
    for client in &clients {
        assert_eq!(client.latest().unwrap().1, server.state());
    }
    let final_totals = server.state().totals.clone();
    let snapshot_counts: Vec<_> = clients.iter().map(|c| c.stats().snapshots).collect();
    clients[0].leave()?;
    relay.pump(true)?;
    server.step()?;
    steps += 1;
    assert!(!server.playing());
    for client in &mut clients[1..] {
        client.leave()?;
    }
    server.step()?;
    steps += 1;
    assert_eq!(server.state(), &State::default());
    let mut replacements: Vec<_> = (0..N)
        .map(|_| Client::<State, N>::connect(server.address().unwrap()))
        .collect::<io::Result<_>>()?;
    for _ in 0..32 {
        for client in &mut replacements {
            client.step(0)?;
        }
        server.step()?;
        steps += 1;
    }
    assert!(server.playing());
    assert!(replacements.iter().all(|c| c.status() == Status::Playing));
    for client in &mut replacements {
        client.leave()?;
    }
    server.step()?;
    steps += 1;
    assert!(!server.playing());
    Ok(json!({
        "clients": N, "soak_ticks": SOAK_TICKS, "server_steps": steps,
        "outage_ticks": outage_ticks, "reconnect_ticks": reconnect_ticks,
        "snapshot_counts_before_outage": snapshots_before_outage,
        "snapshot_counts_final": snapshot_counts,
        "final_totals": final_totals, "relay_forwarded_packets": relay.forwarded,
        "relay_dropped_packets": relay.dropped, "clean_leave": true,
        "elapsed_ms": started.elapsed().as_millis()
    }))
}
fn main() -> Result<(), Box<dyn Error>> {
    let results = [run::<4>()?, run::<8>()?];
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"results": results}))?
    );
    Ok(())
}
