#[cfg(test)]
mod tests {
    use super::super::*;
    use kardyn_script::network::{LocalInput, MAX_PLAYERS, PlayerInput, SessionSnapshot};

    #[test]
    fn typescript_exchanges_one_bounded_frame_per_tick() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("network.ts"), r#"
export function onInit(world: any): void {
  world.assert(!world.network.snapshot().online, "init offline");
  world.assert(!world.network.submitInput({buttons: 1, axes: [0, 0]}), "offline rejects");
}
export function onFixedUpdate(world: any): void {
  const s = world.network.snapshot();
  if (world.tick === 1) {
    world.assert(s.online && s.tick === 42 && s.localPlayerId === 7, "session");
    world.assert(s.players.length === 1 && s.players[0].playerId === 8 && s.players[0].input.buttons === 5, "remote input");
    world.assert(!world.network.submitInput({buttons: 1, axes: [2, 0]}), "range");
    world.assert(!world.network.submitInput({buttons: -1, axes: [0, 0]}), "buttons");
    world.assert(!world.network.submitInput({buttons: 1, axes: [0, 0], extra: 1}), "shape");
    world.assert(world.network.submitInput({buttons: 3, axes: [0.5, -1]}), "local input");
  } else {
    world.assert(!s.online && s.players.length === 0, "expired snapshot");
    world.assert(!world.network.submitInput({buttons: 1, axes: [0, 0]}), "expired rejects");
  }
}
"#).unwrap();
        let mut scene = Scene::from_toml_str("[scene]\nname = 'network'\nmode = '3d'\n").unwrap();
        scene.scripts.push(kardyn_core::ScriptDesc {
            path: "network.ts".into(),
        });
        let mut sim = Simulation::from_scene(scene, dir.path()).unwrap();
        let input = LocalInput {
            buttons: 5,
            axes: [0.0, 1.0],
        };
        let snapshot = SessionSnapshot {
            online: true,
            tick: 42,
            local_player_id: Some(7),
            players: vec![PlayerInput {
                player_id: 8,
                input,
            }],
        };
        assert!(sim.set_network_snapshot(snapshot.clone()));
        let mut bad = snapshot.clone();
        bad.players = vec![
            PlayerInput {
                player_id: 1,
                input
            };
            MAX_PLAYERS + 1
        ];
        assert!(!sim.set_network_snapshot(bad));
        let mut bad = snapshot.clone();
        bad.players.push(bad.players[0].clone());
        assert!(!sim.set_network_snapshot(bad));
        let mut bad = snapshot;
        bad.players[0].input.axes[0] = f32::NAN;
        assert!(!sim.set_network_snapshot(bad));
        sim.step_once().unwrap();
        assert_eq!(
            sim.take_network_input(),
            Some(LocalInput {
                buttons: 3,
                axes: [0.5, -1.0]
            })
        );
        assert_eq!(sim.take_network_input(), None);
        sim.step_once().unwrap();
        assert_eq!(sim.take_network_input(), None);
    }
}
