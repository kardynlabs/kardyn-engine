use anyhow::Result;
use kardyn_core::{Scene, ScriptDesc};
use kardyn_net::{Client, Game, Server, Snapshot, Status};
use kardyn_runtime::Simulation;
use kardyn_script::network::{LocalInput, PlayerInput, SessionSnapshot};
use serde::{Deserialize, Serialize};

const PLAYERS: usize = 4;

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    inputs: [LocalInput; PLAYERS],
    observed: [bool; PLAYERS],
}

impl Snapshot for State {
    type Input = LocalInput;
    const ID: u32 = 0x5343_0001;
}

impl Game<PLAYERS> for State {
    fn advance(&mut self, inputs: [LocalInput; PLAYERS]) {
        self.inputs = inputs;
        for (slot, input) in inputs.iter().enumerate() {
            if input.buttons == 100 + slot as u32 && input.axes == [0.5, -0.5] {
                self.observed[slot] = true;
            }
        }
    }
}

#[test]
fn typescript_inputs_round_trip_through_four_player_udp_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("network.ts"),
        r#"
let observed = false;
export function onFixedUpdate(world: any): void {
  const session = world.network.snapshot();
  if (!session.online) {
    world.assert(session.localPlayerId === null && session.players.length === 0, "offline snapshot");
    world.assert(!world.network.submitInput({buttons: 9, axes: [0, 0]}), "offline input rejected");
    return;
  }
  world.assert(session.localPlayerId !== null, "online player id");
  if (session.players.length === 4 && session.players.every((player: any) =>
      (player.input.buttons === player.playerId + 1 || player.input.buttons === player.playerId + 100) &&
      player.input.axes[0] === 0.5 && player.input.axes[1] === -0.5)) {
    observed = true;
  }
  const id = session.localPlayerId;
  world.assert(world.network.submitInput({buttons: id + (observed ? 100 : 1), axes: [0.5, -0.5]}), "online input accepted");
}
"#,
    )?;
    let mut simulations = Vec::new();
    for _ in 0..PLAYERS {
        let mut scene = Scene::from_toml_str("[scene]\nname = 'network'\nmode = '3d'\n")?;
        scene.scripts.push(ScriptDesc {
            path: "network.ts".into(),
        });
        simulations.push(Simulation::from_scene(scene, dir.path())?);
    }
    let mut server = Server::<State, PLAYERS>::bind("127.0.0.1:0".parse()?)?;
    let mut clients = (0..PLAYERS)
        .map(|_| Client::<State, PLAYERS>::connect(server.address()?))
        .collect::<std::io::Result<Vec<_>>>()?;

    for _ in 0..200 {
        for (sim, client) in simulations.iter_mut().zip(&mut clients) {
            if client.status() == Status::Playing {
                let (tick, state) = client.latest().expect("playing client has a snapshot");
                assert!(
                    sim.set_network_snapshot(SessionSnapshot {
                        online: true,
                        tick: u32::try_from(tick)?,
                        local_player_id: Some(client.player().unwrap() as u32),
                        players: state
                            .inputs
                            .iter()
                            .enumerate()
                            .map(|(slot, input)| PlayerInput {
                                player_id: slot as u32,
                                input: *input,
                            })
                            .collect(),
                    })
                );
            }
            sim.step_once()?;
            client.step(sim.take_network_input().unwrap_or_default())?;
        }
        server.step()?;
        if server.state().observed.iter().all(|observed| *observed) {
            break;
        }
    }
    assert!(server.playing());
    assert_eq!(
        server.state().observed,
        [true; PLAYERS],
        "all scripts must observe every player's input and send confirmation through UDP"
    );
    for client in &clients {
        assert_eq!(client.status(), Status::Playing);
    }

    clients[3].leave()?;
    for _ in 0..10 {
        for (sim, client) in simulations.iter_mut().zip(&mut clients) {
            // A disconnected or waiting session is staged offline by the host.
            if client.status() != Status::Playing {
                assert!(sim.set_network_snapshot(SessionSnapshot::default()));
            }
            sim.step_once()?;
            client.step(sim.take_network_input().unwrap_or_default())?;
        }
        server.step()?;
    }
    assert!(!server.playing());
    assert_eq!(clients[3].status(), Status::Disconnected);
    for client in &clients[..3] {
        assert_eq!(client.status(), Status::Waiting);
    }
    for sim in &mut simulations {
        assert!(sim.set_network_snapshot(SessionSnapshot::default()));
        sim.step_once()?;
        assert_eq!(sim.take_network_input(), None);
    }
    Ok(())
}
