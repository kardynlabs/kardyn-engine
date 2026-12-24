use kardyn_core::{HudItem, PhysicsMode, Scene};
use kardyn_runtime::Simulation;
use std::path::Path;
use std::process::{Command, Output};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn scaffold(dir: &Path) {
    success(cli(&[
        "init",
        dir.to_str().unwrap(),
        "--template",
        "top-down-2d",
    ]));
}

fn position(sim: &Simulation, name: &str) -> [f32; 3] {
    sim.snapshot()
        .entities
        .iter()
        .find(|e| e.name == name)
        .unwrap()
        .position
}

fn score(sim: &Simulation, expected: u32) {
    assert!(sim.snapshot().hud.iter().any(|item| matches!(item,
        HudItem::Text { text, x, y, .. } if text == &format!("Score: {expected}")
            && (0.0..1.0).contains(x) && (0.0..1.0).contains(y))));
}

fn hold(sim: &mut Simulation, keys: &[&str], ticks: usize) {
    for _ in 0..ticks {
        sim.step_once_with_input(
            keys.iter().map(|key| (*key).to_owned()).collect(),
            Default::default(),
        )
        .unwrap();
    }
}

#[test]
fn template_selection_scene_parsing_and_headless_command() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("garden");
    scaffold(&dir);
    let scene_path = dir.join("scene.toml");
    let scene = Scene::from_file(&scene_path).unwrap();
    assert_eq!(scene.scene.mode, PhysicsMode::Mode2D);
    assert_eq!(scene.scene.gravity, [0., 0., 0.]);
    assert_eq!(scene.entities.len(), 6);
    let output = success(cli(&["test", "--headless", scene_path.to_str().unwrap()]));
    assert!(output.contains("PASS"));
    assert!(output.contains("deterministic=true"));
    let replay = dir.join("replay.json");
    let log = kardyn_core::InputLog::from_file(&replay).unwrap();
    assert_eq!(log.scene, "garden");
    let replay_pass = success(cli(&[
        "test",
        "--headless",
        scene_path.to_str().unwrap(),
        "--replay",
        replay.to_str().unwrap(),
    ]));
    assert!(replay_pass.contains("deterministic=true"));
    let inspected = success(cli(&[
        "inspect",
        scene_path.to_str().unwrap(),
        "--ticks",
        "120",
        "--replay",
        replay.to_str().unwrap(),
    ]));
    let state: serde_json::Value = serde_json::from_str(&inspected).unwrap();
    assert!(
        state["hud"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Score: 2")
    );
    success(cli(&[
        "init",
        dir.to_str().unwrap(),
        "--template",
        "top-down-2d",
        "--mode",
        "2d",
        "--force",
    ]));

    let invalid = temp.path().join("invalid");
    let out = cli(&[
        "init",
        invalid.to_str().unwrap(),
        "--template",
        "top-down-2d",
        "--mode",
        "3d",
    ]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("requires --mode 2d"));
    assert!(!invalid.exists());
    let out = cli(&["init", invalid.to_str().unwrap(), "--template", "unknown"]);
    assert!(!out.status.success());
    assert!(!invalid.exists());
}

#[test]
fn defaults_and_overwrite_protection_remain_intact() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("game");
    success(cli(&["init", dir.to_str().unwrap()]));
    let scene_path = dir.join("scene.toml");
    let scene = Scene::from_file(&scene_path).unwrap();
    assert_eq!(scene.scene.mode, PhysicsMode::Mode2D);
    assert!(scene.scene.gravity[1] < 0.);
    let original = std::fs::read(&scene_path).unwrap();
    let out = cli(&["init", dir.to_str().unwrap(), "--template", "top-down-2d"]);
    assert!(!out.status.success());
    assert_eq!(std::fs::read(&scene_path).unwrap(), original);
    success(cli(&[
        "init",
        dir.to_str().unwrap(),
        "--template",
        "top-down-2d",
        "--force",
    ]));
    std::fs::write(dir.join("script.ts"), "keep my game").unwrap();
    let out = cli(&["init", dir.to_str().unwrap(), "--template", "top-down-2d"]);
    assert!(!out.status.success());
    assert_eq!(
        std::fs::read_to_string(dir.join("script.ts")).unwrap(),
        "keep my game"
    );
    success(cli(&[
        "init",
        dir.to_str().unwrap(),
        "--mode",
        "3d",
        "--force",
    ]));
    assert_eq!(
        Scene::from_file(scene_path).unwrap().scene.mode,
        PhysicsMode::Mode3D
    );
}

#[test]
fn generated_game_moves_collects_scores_and_replays_deterministically() {
    let temp = tempfile::tempdir().unwrap();
    scaffold(temp.path());
    let run = || {
        let mut sim = Simulation::from_scene_file(temp.path().join("scene.toml")).unwrap();
        sim.step_ticks(30).unwrap();
        assert_eq!(position(&sim, "player"), [0., 0., 0.]);
        score(&sim, 0);
        hold(&mut sim, &["KeyD"], 30);
        score(&sim, 1);
        assert_eq!(position(&sim, "spark"), [2., 2., 0.]);
        hold(&mut sim, &[], 30);
        score(&sim, 1);
        hold(&mut sim, &["ArrowUp"], 30);
        score(&sim, 2);
        assert_eq!(position(&sim, "spark"), [-2., 2., 0.]);
        serde_json::to_value(sim.snapshot()).unwrap()
    };
    assert_eq!(run(), run());
}

#[test]
fn diagonal_speed_opposite_keys_and_all_arena_boundaries() {
    let temp = tempfile::tempdir().unwrap();
    scaffold(temp.path());
    let fresh = || Simulation::from_scene_file(temp.path().join("scene.toml")).unwrap();
    let mut axis = fresh();
    hold(&mut axis, &["KeyD"], 10);
    let [x, y, _] = position(&axis, "player");
    let distance = x.hypot(y);
    assert!((distance - 4. / 6.).abs() < 0.001);
    let mut diagonal = fresh();
    hold(&mut diagonal, &["ArrowRight", "ArrowUp"], 10);
    let [x, y, _] = position(&diagonal, "player");
    assert!((x.hypot(y) - distance).abs() < 0.001);
    assert!((x - y).abs() < 0.001);
    let mut opposite = fresh();
    hold(&mut opposite, &["KeyA", "KeyD", "KeyW", "KeyS"], 10);
    assert_eq!(position(&opposite, "player"), [0., 0., 0.]);
    for (keys, expected) in [
        (["KeyD", "KeyW"], [5.6, 3.6, 0.]),
        (["ArrowLeft", "ArrowDown"], [-5.6, -3.6, 0.]),
    ] {
        let mut sim = fresh();
        hold(&mut sim, &keys, 200);
        assert_eq!(position(&sim, "player"), expected);
        hold(&mut sim, &[], 30);
        assert_eq!(position(&sim, "player"), expected);
    }
}

#[test]
fn starter_protects_an_existing_replay_and_respects_custom_names() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_str().unwrap();
    let replay = temp.path().join("replay.json");
    std::fs::write(&replay, "saved input").unwrap();
    let args = [
        "init",
        dir,
        "--template",
        "top-down-2d",
        "--name",
        "garden test",
    ];
    assert!(!cli(&args).status.success());
    assert_eq!(std::fs::read_to_string(&replay).unwrap(), "saved input");
    assert!(!temp.path().join("scene.toml").exists());
    success(cli(&[&args[..], &["--force"]].concat()));
    assert_eq!(
        kardyn_core::InputLog::from_file(&replay).unwrap().scene,
        "garden test"
    );
}
