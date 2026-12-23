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
