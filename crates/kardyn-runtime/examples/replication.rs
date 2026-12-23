//! Two headless peers rendering selected transforms from a server-only simulation.
use anyhow::{Result, ensure};
use kardyn_core::{PhysicsMode, Scene};
use kardyn_net::{Authority, Client, Server, Snapshot, Status};
use kardyn_runtime::{
    Simulation,
    replication::{SceneFrame, SceneReplication},
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, io, path::Path};

const PLAYERS: [&str; 2] = ["north", "south"];

#[derive(Clone, Serialize, Deserialize)]
struct State(SceneFrame);

impl Snapshot for State {
    type Input = i8;
    const ID: u32 = 0x5245_0002;

    fn valid(&self) -> bool {
        self.0.valid()
    }
}

// The simulation and its local resources are never serialized.
struct Arena {
    sim: Simulation,
    layout: SceneReplication,
    mode: PhysicsMode,
}

impl Arena {
    fn load(mode: PhysicsMode) -> Result<Self> {
        let mut scene = Scene::from_toml_str(
            r#"
[scene]
name = "arena"
mode = "2d"
gravity = [0, 0, 0]

[[entities]]
name = "north"
transform = { position = [0, 2, 0] }
body = { body_type = "dynamic" }
collider = { shape = "box", half_extents = [0.25, 0.25, 0.25] }
render = { primitive = "box" }

[[entities]]
name = "south"
transform = { position = [0, -2, 0] }
body = { body_type = "dynamic" }
collider = { shape = "box", half_extents = [0.25, 0.25, 0.25] }
render = { primitive = "box" }

[[entities]]
name = "local_marker"
"#,
        )?;
        scene.scene.mode = mode;
        let sim = Simulation::from_scene(scene, Path::new("."))?;
        let layout = SceneReplication::new(&sim, &PLAYERS)?;
        Ok(Self { sim, layout, mode })
    }
}

impl Authority for Arena {
    type State = State;

    fn reset(&mut self) -> io::Result<()> {
        *self = Self::load(self.mode).map_err(io::Error::other)?;
        Ok(())
    }

    fn tick(&mut self, inputs: [i8; 2]) -> io::Result<()> {
        for (name, control) in PLAYERS.into_iter().zip(inputs) {
            let speed = f32::from(control.signum()) * 2.0;
            let depth = if self.mode == PhysicsMode::Mode3D {
                speed
            } else {
                0.0
            };
            self.sim
                .set_velocity(name, [speed, 0.0, depth])
                .map_err(io::Error::other)?;
        }
        self.sim.step_once().map_err(io::Error::other)?;
        Ok(())
    }

    fn snapshot(&self) -> io::Result<Cow<'_, State>> {
        let frame = self.layout.capture(&self.sim).map_err(io::Error::other)?;
        Ok(Cow::Owned(State(frame)))
    }
}

fn verify(mode: PhysicsMode) -> Result<()> {
    let mut server = Server::bind_with("127.0.0.1:0".parse()?, Arena::load(mode)?)?;
    let mut clients = [
        Client::<State>::connect(server.address()?)?,
        Client::<State>::connect(server.address()?)?,
    ];
    let local = Arena::load(mode)?;
    let mut template = local.sim.render_snapshot();
    template.entities.reverse();
    template.entities[0].position = [8., 7., 6.];
    for step in 0..100 {
        for client in &mut clients {
            let input = match client.player() {
                Some(0) if step < 84 => 1,
                Some(1) if step < 84 => -1,
                _ => 0,
            };
            client.step(input)?;
        }
        server.step()?;
    }
    let authoritative = server.state().sim.render_snapshot();
    let mut positions = Vec::new();
    for client in &clients {
        ensure!(client.status() == Status::Playing);
        let (a, b, t) = client
            .interpolate(3)
            .ok_or_else(|| anyhow::anyhow!("No client samples"))?;
        let view = local.layout.interpolate(&template, &a.0, &b.0, t)?;
        ensure!(
            view.entities[0].position == [8., 7., 6.],
            "Local marker was overwritten"
        );
        for (slot, name) in PLAYERS.into_iter().enumerate() {
            let expected = authoritative.entities[slot].position;
            let actual = view
                .entities
                .iter()
                .find(|e| e.name == name)
                .unwrap()
                .position;
            ensure!(
                actual == expected && actual[0].abs() > 1.,
                "Player {name} failed to converge"
            );
            ensure!((actual[2].abs() > 1.) == (mode == PhysicsMode::Mode3D));
            positions.push(actual);
        }
    }
    clients[1].leave()?;
    for _ in 0..8 {
        clients[0].step(0)?;
        server.step()?;
    }
    ensure!(clients[0].status() == Status::Waiting);
    let reset = &clients[0].latest().unwrap().1.0;
    ensure!(
        reset == &local.layout.capture(&local.sim)?,
        "Stale scene after disconnect"
    );
    println!(
        "{}",
        serde_json::json!({"mode":mode,"positions":positions,"clients":2,"reset":true})
    );
    Ok(())
}

fn main() -> Result<()> {
    verify(PhysicsMode::Mode2D)?;
    verify(PhysicsMode::Mode3D)
}

#[test]
fn two_dimensional_scene() -> Result<()> {
    verify(PhysicsMode::Mode2D)
}

#[test]
fn three_dimensional_scene() -> Result<()> {
    verify(PhysicsMode::Mode3D)
}
