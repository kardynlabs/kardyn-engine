use kardyn_core::Scene;
use kardyn_runtime::Simulation;
use kardyn_script::network::{LocalInput, PlayerInput, SessionSnapshot};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const SCRIPT_SESSION_PROTOCOL: u32 = 0x4B44_4E01;
const PLAYERS: usize = 4;
const TARGET_SYNC_SNAPSHOTS: usize = 45;

fn cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(cwd)
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap()
}

fn success(cwd: &Path, args: &[&str]) -> String {
    let out = cli(cwd, args);
    assert!(
        out.status.success(),
        "{args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn relay_arena_validate_passes() {
    let repo = repo_root();
    let project = repo.join("examples/relay-arena");

    let report: Value = serde_json::from_str(&success(
        &repo,
        &["validate", project.to_str().unwrap(), "--json"],
    ))
    .unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["entry_scene"], "scene.toml");
}

#[test]
fn relay_arena_headless_replay_and_inspect_are_deterministic() {
    let repo = repo_root();
    let project = repo.join("examples/relay-arena");
    let scene = project.join("scene.toml");
    let replay = project.join("replay.json");

    let test_out = success(
        &repo,
        &[
            "test",
            "--headless",
            scene.to_str().unwrap(),
            "--replay",
            replay.to_str().unwrap(),
        ],
    );
    assert!(
        test_out.contains("PASS"),
        "unexpected test output: {test_out}"
    );
    assert!(
        test_out.contains("deterministic=true"),
        "expected deterministic=true: {test_out}"
    );
    assert!(
        test_out.contains("240 ticks"),
        "expected 240 ticks: {test_out}"
    );

    let inspect_a = success(
        &repo,
        &[
            "inspect",
            scene.to_str().unwrap(),
            "--ticks",
            "240",
            "--replay",
            replay.to_str().unwrap(),
        ],
    );
    let inspect_b = success(
        &repo,
        &[
            "inspect",
            scene.to_str().unwrap(),
            "--ticks",
            "240",
            "--replay",
            replay.to_str().unwrap(),
        ],
    );
    assert_eq!(
        inspect_a, inspect_b,
        "inspect output must repeat identically"
    );

    let inspected: Value = serde_json::from_str(&inspect_a).unwrap();
    assert_eq!(inspected["tick"], 240);
    let hud_texts: Vec<&str> = inspected["hud"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect();
    assert!(
        hud_texts.contains(&"OFFLINE 1P + 3 BOTS"),
        "missing offline mode badge in HUD: {hud_texts:?}"
    );
    assert!(
        hud_texts.contains(&"YOU: P0"),
        "missing local player label in HUD: {hud_texts:?}"
    );
    assert!(
        hud_texts.contains(&"ARENA COMPLETE"),
        "missing ARENA COMPLETE in HUD: {hud_texts:?}"
    );

    let scores: Vec<u64> =
        serde_json::from_str(inspected["state"]["scores"].as_str().unwrap()).unwrap();
    assert_eq!(scores.len(), 4);
    assert!(
        scores[0] > 0,
        "expected local rover_0 to capture at least one beacon: {scores:?}"
    );
    let total_score: u64 =
        serde_json::from_str(inspected["state"]["total_score"].as_str().unwrap()).unwrap();
    assert!(
        total_score > 0,
        "expected nonzero total_score: {total_score}"
    );
    assert_eq!(total_score, scores.iter().sum::<u64>());
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct ScriptSessionState4 {
    inputs: [LocalInput; PLAYERS],
}

#[derive(Serialize)]
enum WireRequest {
    JoinSized {
        nonce: Uuid,
        capacity: usize,
    },
    Input {
        token: Uuid,
        seq: u64,
        round: u64,
        input: LocalInput,
    },
}

#[derive(Deserialize)]
enum WireReply {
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
        #[allow(dead_code)]
        ack: u64,
        playing: bool,
        game: ScriptSessionState4,
    },
}

struct RawWs {
    socket: TcpStream,
    bytes: Vec<u8>,
    upgraded: bool,
}

impl RawWs {
    fn connect(addr: SocketAddr) -> Self {
        let mut socket = TcpStream::connect(addr).unwrap();
        socket.set_nodelay(true).unwrap();
        socket
            .write_all(
                b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
            )
            .unwrap();
        socket.set_nonblocking(true).unwrap();
        Self {
            socket,
            bytes: Vec::new(),
            upgraded: false,
        }
    }

    fn send_text(&mut self, bytes: &[u8]) {
        let mut frame = vec![0x81];
        if bytes.len() < 126 {
            frame.push(0x80 | bytes.len() as u8);
        } else {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        let mask = [11u8, 22, 33, 44];
        frame.extend_from_slice(&mask);
        frame.extend(bytes.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.socket.write_all(&frame).unwrap();
    }

    fn send_packet(&mut self, packet: WireRequest) {
        let payload = serde_json::to_vec(&("KDN1", SCRIPT_SESSION_PROTOCOL, packet)).unwrap();
        self.send_text(&payload);
    }

    fn poll_frames(&mut self) -> Vec<Vec<u8>> {
        let mut buf = [0u8; 8192];
        loop {
            match self.socket.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.bytes.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => panic!("WebSocket read failed: {e}"),
            }
        }
        if !self.upgraded {
            let Some(end) = self.bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
                return Vec::new();
            };
            let header = String::from_utf8(self.bytes.drain(..end + 4).collect()).unwrap();
            assert!(
                header.starts_with("HTTP/1.1 101"),
                "unexpected WebSocket upgrade response: {header}"
            );
            self.upgraded = true;
        }
        let mut frames = Vec::new();
        while self.bytes.len() >= 2 {
            assert_eq!(self.bytes[1] & 0x80, 0, "server frames must be unmasked");
            let opcode = self.bytes[0] & 0x0f;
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
            let payload = self.bytes[offset..offset + len].to_vec();
            self.bytes.drain(..offset + len);
            if opcode == 1 {
                frames.push(payload);
            }
        }
        frames
    }
}

struct HostGuard(Child);

impl Drop for HostGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct OnlineClient {
    ws: RawWs,
    sim: Simulation,
    nonce: Uuid,
    token: Option<Uuid>,
    slot: Option<usize>,
    seq: u64,
    round: u64,
    last_submitted: LocalInput,
    last_sent: Instant,
    ever_played: bool,
    last_playing_tick: u64,
    pending_states: VecDeque<(u64, [LocalInput; PLAYERS])>,
    synced_ticks: usize,
    observed_online: bool,
}

fn keys_for_slot(slot: usize) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    match slot {
        0 => {
            keys.insert("KeyD".into());
            keys.insert("Space".into());
        }
        1 => {
            keys.insert("KeyS".into());
            keys.insert("Space".into());
        }
        2 => {
            keys.insert("KeyW".into());
            keys.insert("Space".into());
        }
        3 => {
            keys.insert("KeyA".into());
            keys.insert("Space".into());
        }
        _ => unreachable!(),
    }
    keys
}

#[test]
fn relay_arena_four_player_host_room_synchronizes_all_clients() {
    let repo = repo_root();
    let project = repo.join("examples/relay-arena");
    let scene_toml = fs::read_to_string(project.join("scene.toml")).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(&repo)
        .env("KARDYN_TELEMETRY", "0")
        .args([
            "host",
            project.to_str().unwrap(),
            "--players",
            "4",
            "--ws",
            "127.0.0.1:0",
            "--ticks",
            "200",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let mut ws_addr: Option<SocketAddr> = None;
    for _ in 0..2 {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if let Some(addr_str) = line
            .trim()
            .strip_prefix("Kardyn host WebSocket listening on ")
        {
            ws_addr = Some(addr_str.parse().unwrap());
        }
    }
    let ws_addr = ws_addr.expect("kardyn host did not report WebSocket listen address");
    let mut host = HostGuard(child);

    let mut clients: Vec<OnlineClient> = (0..PLAYERS)
        .map(|_| {
            let scene = Scene::from_toml_str(&scene_toml).unwrap();
            let sim = Simulation::from_scene(scene, &project).unwrap();
            OnlineClient {
                ws: RawWs::connect(ws_addr),
                sim,
                nonce: Uuid::new_v4(),
                token: None,
                slot: None,
                seq: 0,
                round: 0,
                last_submitted: LocalInput::default(),
                last_sent: Instant::now() - Duration::from_secs(1),
                ever_played: false,
                last_playing_tick: 0,
                pending_states: VecDeque::new(),
                synced_ticks: 0,
                observed_online: false,
            }
        })
        .collect();

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut join_attempts = 0u32;
    while Instant::now() < deadline
        && clients
            .iter()
            .any(|c| c.synced_ticks < TARGET_SYNC_SNAPSHOTS)
    {
        join_attempts += 1;
        for client in &mut clients {
            for payload in client.ws.poll_frames() {
                let (magic, protocol, reply): (String, u32, WireReply) =
                    serde_json::from_slice(&payload).unwrap();
                assert_eq!(
                    (magic.as_str(), protocol),
                    ("KDN1", SCRIPT_SESSION_PROTOCOL)
                );
                match reply {
                    WireReply::Welcome { nonce, token, slot } => {
                        assert_eq!(nonce, client.nonce);
                        assert!(slot < PLAYERS);
                        client.token = Some(token);
                        client.slot = Some(slot);
                    }
                    WireReply::Full(nonce) => {
                        panic!("unexpected Full reply for {nonce} in 4-player room")
                    }
                    WireReply::State {
                        token,
                        tick,
                        round,
                        playing,
                        game,
                        ..
                    } => {
                        assert_eq!(Some(token), client.token);
                        client.round = round;
                        if playing && tick > client.last_playing_tick {
                            client.ever_played = true;
                            client.last_playing_tick = tick;
                            client.pending_states.push_back((tick, game.inputs));
                        }
                    }
                }
            }

            if !client.ws.upgraded {
                continue;
            }

            if let (Some(token), Some(slot)) = (client.token, client.slot) {
                while client.synced_ticks < TARGET_SYNC_SNAPSHOTS
                    && let Some((server_tick, inputs)) = client.pending_states.pop_front()
                {
                    let snapshot = SessionSnapshot {
                        online: true,
                        tick: u32::try_from(server_tick).unwrap(),
                        local_player_id: Some(slot as u32),
                        players: inputs
                            .iter()
                            .enumerate()
                            .map(|(player_id, input)| PlayerInput {
                                player_id: player_id as u32,
                                input: *input,
                            })
                            .collect(),
                    };
                    assert!(client.sim.set_network_snapshot(snapshot));
                    client
                        .sim
                        .step_once_with_input(keys_for_slot(slot), BTreeMap::new())
                        .unwrap();
                    let submitted = client
                        .sim
                        .take_network_input()
                        .expect("online script must submit local input");
                    client.last_submitted = submitted;
                    client.observed_online = true;
                    client.synced_ticks += 1;

                    client.seq += 1;
                    client.ws.send_packet(WireRequest::Input {
                        token,
                        seq: client.seq,
                        round: client.round,
                        input: submitted,
                    });
                    client.last_sent = Instant::now();
                }

                if client.synced_ticks < TARGET_SYNC_SNAPSHOTS
                    && client.last_sent.elapsed() >= Duration::from_millis(14)
                {
                    let input_to_send = if !client.ever_played {
                        let lobby = SessionSnapshot {
                            online: true,
                            tick: 0,
                            local_player_id: Some(slot as u32),
                            players: Vec::new(),
                        };
                        assert!(client.sim.set_network_snapshot(lobby));
                        client
                            .sim
                            .step_once_with_input(keys_for_slot(slot), BTreeMap::new())
                            .unwrap();
                        let submitted = client
                            .sim
                            .take_network_input()
                            .expect("lobby script must submit local input");
                        client.last_submitted = submitted;
                        client.observed_online = true;
                        submitted
                    } else {
                        client.last_submitted
                    };
                    client.seq += 1;
                    client.ws.send_packet(WireRequest::Input {
                        token,
                        seq: client.seq,
                        round: client.round,
                        input: input_to_send,
                    });
                    client.last_sent = Instant::now();
                }
            } else if join_attempts % 3 == 1 {
                client.ws.send_packet(WireRequest::JoinSized {
                    nonce: client.nonce,
                    capacity: PLAYERS,
                });
            }
        }
        thread::sleep(Duration::from_millis(6));
    }

    let mut assigned_slots = BTreeSet::new();
    for client in &clients {
        assert!(
            client.observed_online,
            "client never observed online session"
        );
        assert!(
            client.synced_ticks >= 40,
            "expected at least 40 synchronized online ticks, got {}",
            client.synced_ticks
        );
        assigned_slots.insert(client.slot.expect("missing assigned player_id"));
    }
    assert_eq!(
        assigned_slots,
        BTreeSet::from([0, 1, 2, 3]),
        "expected all four distinct player IDs 0..=3"
    );

    let snapshots: Vec<_> = clients.iter().map(|c| c.sim.snapshot()).collect();
    let reference = &snapshots[0];
    let rover_pos = |snap: &kardyn_core::WorldSnapshot, name: &str| -> [f32; 3] {
        snap.entities
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("missing entity {name}"))
            .position
    };

    // Every rover must have moved clearly in its distinct input direction from spawn.
    let p0 = rover_pos(reference, "rover_0");
    let p1 = rover_pos(reference, "rover_1");
    let p2 = rover_pos(reference, "rover_2");
    let p3 = rover_pos(reference, "rover_3");
    assert!(
        p0[0] > -4.4 + 2.0 && (p0[1] - 2.2).abs() < 1e-4,
        "rover_0 did not move east from [-4.4, 2.2]: {p0:?}"
    );
    assert!(
        p1[1] < 2.2 - 2.0 && (p1[0] - 4.4).abs() < 1e-4,
        "rover_1 did not move south from [4.4, 2.2]: {p1:?}"
    );
    assert!(
        p2[1] > -2.2 + 2.0 && (p2[0] + 4.4).abs() < 1e-4,
        "rover_2 did not move north from [-4.4, -2.2]: {p2:?}"
    );
    assert!(
        p3[0] < 4.4 - 2.0 && (p3[1] + 2.2).abs() < 1e-4,
        "rover_3 did not move west from [4.4, -2.2]: {p3:?}"
    );

    let ref_scores: Vec<u64> =
        serde_json::from_str(reference.state.get("scores").unwrap()).unwrap();
    let ref_total: u64 = serde_json::from_str(reference.state.get("total_score").unwrap()).unwrap();
    assert!(
        ref_total > 0 && ref_scores[0] > 0 && ref_scores[3] > 0,
        "expected nonzero online capture scores: scores={ref_scores:?}, total={ref_total}"
    );

    // All four independent simulations must converge to bit-identical rover positions and scores.
    for (idx, (client, snap)) in clients.iter().zip(&snapshots).enumerate() {
        let slot = client.slot.unwrap();
        assert_eq!(
            snap.state.get("mode").map(String::as_str),
            Some("\"online\""),
            "client {idx} was not in online mode"
        );
        assert_eq!(
            snap.state.get("scores"),
            reference.state.get("scores"),
            "client {idx} scores diverged from reference"
        );
        assert_eq!(
            snap.state.get("total_score"),
            reference.state.get("total_score"),
            "client {idx} total_score diverged from reference"
        );
        assert_eq!(
            snap.state.get("match_tick"),
            reference.state.get("match_tick"),
            "client {idx} match_tick diverged from reference"
        );

        let hud_texts: Vec<&str> = snap
            .hud
            .iter()
            .filter_map(|item| match item {
                kardyn_core::HudItem::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            hud_texts.contains(&"ONLINE 4P"),
            "client {idx} missing ONLINE 4P HUD badge: {hud_texts:?}"
        );
        let expected_you = format!("YOU: P{slot}");
        assert!(
            hud_texts.contains(&expected_you.as_str()),
            "client {idx} missing {expected_you} HUD label: {hud_texts:?}"
        );

        for name in [
            "rover_0", "rover_1", "rover_2", "rover_3", "beacon_0", "beacon_1", "beacon_2",
        ] {
            assert_eq!(
                rover_pos(snap, name),
                rover_pos(reference, name),
                "client {idx} entity {name} position diverged"
            );
        }
    }

    let status = host.0.wait().unwrap();
    assert!(
        status.success(),
        "kardyn host exited with non-zero status: {status}"
    );
}

#[test]
fn relay_arena_web_export_produces_valid_bundle() {
    let repo = repo_root();
    let scene = repo.join("examples/relay-arena/scene.toml");
    let temp = tempfile::tempdir().unwrap();
    let web_dir = temp.path().join("web");

    success(
        &repo,
        &[
            "export",
            "--web",
            scene.to_str().unwrap(),
            "--out",
            web_dir.to_str().unwrap(),
        ],
    );

    for expected in [
        "index.html",
        "manifest.json",
        "scene.json",
        "kardyn.js",
        "net.mjs",
        "assets/script.js",
    ] {
        assert!(
            web_dir.join(expected).is_file(),
            "missing exported web file: {expected}"
        );
    }

    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(web_dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["format"], "kardyn-web-v1");
}
