//! Verify selected gameplay and playback state passes through the actual datagram envelope.
use anyhow::Result;
use kardyn_core::Scene;
use kardyn_net::{Client, Server, Snapshot, Status};
use kardyn_runtime::{
    Simulation,
    replicated_state::{StateFrame, StateReplication, StateTemplate},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;

#[derive(Clone, Serialize, Deserialize)]
struct Sample(StateFrame);

impl Snapshot for Sample {
    type Input = ();
    const ID: u32 = 0x5354_0001;
}

struct Host(Sample);

impl kardyn_net::Authority for Host {
    type State = Sample;

    fn reset(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn tick(&mut self, _: [(); 2]) -> std::io::Result<()> {
        Ok(())
    }
    fn snapshot(&self) -> std::io::Result<std::borrow::Cow<'_, Sample>> {
        Ok(std::borrow::Cow::Borrowed(&self.0))
    }
}

fn player(clip: &str) -> Result<Simulation> {
    let scene = Scene::from_toml_str(&format!(
        "[scene]\nname = 'race'\nmode = '3d'\n[[entities]]\nname = 'pilot'\n[entities.animation]\nclip = '{clip}'\nplaying = true\nspeed = 1.25"
    ))?;
    Simulation::from_scene(scene, Path::new("."))
}

fn layout(sim: &Simulation) -> Result<StateReplication> {
    StateReplication::new(
        sim,
        vec![StateTemplate {
            name: "pilot".into(),
            components: vec!["hp".into()],
            clips: Some(vec!["idle".into(), "run".into()]),
        }],
    )
}

#[test]
fn udp_receivers_apply_only_allowlisted_fields() -> Result<()> {
    let mut sender = player("run")?;
    assert!(sender.set_component("pilot", "hp", json!(42)));
    assert!(sender.set_component("pilot", "secret", json!(123)));
    sender.step_once()?;
    let frame = layout(&sender)?.capture(&sender)?;
    let mut server = Server::bind_with("127.0.0.1:0".parse()?, Host(Sample(frame)))?;
    let mut clients = [
        Client::<Sample>::connect(server.address()?)?,
        Client::<Sample>::connect(server.address()?)?,
    ];
    for _ in 0..16 {
        for client in &mut clients {
            client.step(())?;
        }
        server.step()?;
    }
    for client in &clients {
        assert_eq!(client.status(), Status::Playing);
        let mut receiver = player("idle")?;
        assert!(receiver.set_component("pilot", "local", json!("untouched")));
        let mut target = layout(&receiver)?;
        let sample = &client.latest().unwrap().1.0;
        target.apply(&mut receiver, sample)?;
        assert_eq!(receiver.component("pilot", "hp"), Some(json!(42)));
        assert_eq!(receiver.component("pilot", "secret"), None);
        assert_eq!(
            receiver.component("pilot", "local"),
            Some(json!("untouched"))
        );
        let received = receiver.render_snapshot().entities[0]
            .animation
            .clone()
            .unwrap();
        assert_eq!(received.clip.as_deref(), Some("run"));
        assert_eq!(
            received.time,
            sender.render_snapshot().entities[0]
                .animation
                .as_ref()
                .unwrap()
                .time
        );
        assert!(target.apply(&mut receiver, sample).is_err());
    }
    Ok(())
}
