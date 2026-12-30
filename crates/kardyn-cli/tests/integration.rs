use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn test_cli() -> Command {
    let mut cmd = Command::new(kardyn_bin());
    cmd.env("KARDYN_TELEMETRY", "0");
    cmd
}

fn kardyn_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kardyn"))
}

#[test]
fn cli_headless_test_all_examples_pass() {
    let root = workspace_root();
    let cases: &[(&str, Option<&str>)] = &[
        ("examples/bounce-2d/scene.toml", None),
        ("examples/stack-3d/scene.toml", None),
        ("examples/gltf-3d/scene.toml", None),
        ("examples/animated-3d/scene.toml", None),
        ("examples/foundry-3d/scene.toml", None),
        ("examples/citadel-3d/scene.toml", None),
        ("examples/sentinel-3d/scene.toml", None),
        ("examples/bastion-3d/scene.toml", None),
        ("examples/sanctuary-3d/scene.toml", None),
        (
            "examples/platformer-2d/scene.toml",
            Some("examples/platformer-2d/replay.json"),
        ),
    ];

    for (scene, replay) in cases {
        let mut cmd = test_cli();
        cmd.current_dir(&root).args(["test", "--headless", scene]);
        if let Some(rp) = replay {
            cmd.args(["--replay", rp]);
        }
        let out = cmd.output().expect("run kardyn test");
        assert!(
            out.status.success(),
            "kardyn test failed for {scene}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("PASS"));
        assert!(stdout.contains("deterministic=true"));
    }
}

#[test]
fn east_dock_props_settle_inside_the_yard_after_sustained_fire() {
    for name in ["case0", "drum0"] {
        let mut sim = kardyn_runtime::Simulation::from_scene_file(
            workspace_root().join("examples/fps-3d/scene.toml"),
        )
        .unwrap();
        let prop = |sim: &kardyn_runtime::Simulation| {
            sim.snapshot()
                .entities
                .into_iter()
                .find(|e| e.name == name)
                .unwrap()
        };
        sim.step_ticks(30).unwrap();
        let start = prop(&sim).position;
        // Keep aiming at the moving prop for one magazine using gameplay inputs.
        for _ in 0..12 {
            let [x, y, z] = prop(&sim).position;
            let camera = sim.camera();
            let [cx, cy, cz] = camera.position;
            let [tx, ty, tz] = camera.target;
            let yaw = (x - cx).atan2(cz - z) - (tx - cx).atan2(cz - tz);
            let pitch = (cy - y - 0.1).atan2((x - cx).hypot(cz - z))
                + (ty - cy).atan2((tx - cx).hypot(cz - tz));
            sim.step_once_with_input(
                ["KeyF".into()].into(),
                [("lookX".into(), yaw), ("lookY".into(), pitch)].into(),
            )
            .unwrap();
            sim.step_ticks(9).unwrap();
        }
        sim.step_ticks(300).unwrap();
        let end = prop(&sim);
        let [x, y, z] = end.position;
        assert!(
            (x - start[0]).hypot(z - start[2]) > 0.5,
            "{name} did not move"
        );
        assert!(
            x.abs() < 8.33 && (0.0..3.0).contains(&y) && (-15.28..9.28).contains(&z),
            "{name} left the yard at {:?}",
            end.position
        );
        assert!(
            end.angular_velocity.iter().all(|v| v.abs() < 0.01),
            "{name} kept spinning"
        );
    }
}

#[test]
fn cli_inspect_capture_profile_and_audio_wav() {
    let root = workspace_root();
    let inspect = test_cli()
        .current_dir(&root)
        .args(["inspect", "examples/gltf-3d/scene.toml", "--ticks", "30"])
        .output()
        .expect("run kardyn inspect");
    assert!(inspect.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&inspect.stdout).expect("valid inspect json");
    assert_eq!(json["scene_name"], "gltf-3d");
    assert_eq!(json["tick"], 30);
    // 6 initial entities + 1 runtime-spawned cube at tick 20.
    assert_eq!(json["entities"].as_array().unwrap().len(), 7);

    let out_png = std::env::temp_dir().join("kardyn_it_capture_gltf.png");
    let _ = std::fs::remove_file(&out_png);
    let capture = test_cli()
        .current_dir(&root)
        .args([
            "capture",
            "examples/gltf-3d/scene.toml",
            "--ticks",
            "60",
            "--width",
            "320",
            "--height",
            "240",
            "--out",
            out_png.to_str().unwrap(),
        ])
        .output()
        .expect("run kardyn capture");
    assert!(
        capture.status.success(),
        "capture stderr: {}",
        String::from_utf8_lossy(&capture.stderr)
    );
    let bytes = std::fs::read(&out_png).expect("read captured png");
    assert!(bytes.len() > 500);
    assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");
    let _ = std::fs::remove_file(&out_png);

    let prof = test_cli()
        .current_dir(&root)
        .args(["profile", "examples/stack-3d/scene.toml", "--ticks", "60"])
        .output()
        .expect("run kardyn profile");
    assert!(prof.status.success());
    let pjson: serde_json::Value =
        serde_json::from_slice(&prof.stdout).expect("valid profile json");
    assert_eq!(pjson["ticks"], 60);
    assert!(pjson["ticks_per_sec"].as_f64().unwrap() > 100.0);

    let out_wav = std::env::temp_dir().join("kardyn_it_audio.wav");
    let _ = std::fs::remove_file(&out_wav);
    let audio_run = test_cli()
        .current_dir(&root)
        .args([
            "run",
            "examples/platformer-2d/scene.toml",
            "--replay",
            "examples/platformer-2d/replay.json",
            "--audio-out",
            out_wav.to_str().unwrap(),
        ])
        .output()
        .expect("run kardyn audio mixdown");
    assert!(audio_run.status.success());
    let wav = std::fs::read(&out_wav).expect("read wav");
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert!(wav.len() > 1000);
    let _ = std::fs::remove_file(&out_wav);
}

#[test]
fn cli_init_scaffolds_passing_2d_and_3d_projects() {
    for mode in ["2d", "3d"] {
        let dir = std::env::temp_dir().join(format!("kardyn_it_init_{mode}"));
        let _ = std::fs::remove_dir_all(&dir);

        let init_out = test_cli()
            .args(["init", dir.to_str().unwrap(), "--mode", mode])
            .output()
            .expect("run kardyn init");
        assert!(
            init_out.status.success(),
            "kardyn init {mode} failed: {}",
            String::from_utf8_lossy(&init_out.stderr)
        );
        assert!(dir.join("scene.toml").exists());
        assert!(dir.join("script.ts").exists());
        assert!(dir.join("tsconfig.json").exists());
        assert!(dir.join("sdk/kardyn.d.ts").exists());

        let test_out = test_cli()
            .args([
                "test",
                "--headless",
                dir.join("scene.toml").to_str().unwrap(),
            ])
            .output()
            .expect("run kardyn test on scaffolded project");
        assert!(
            test_out.status.success(),
            "scaffolded {mode} project test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&test_out.stdout),
            String::from_utf8_lossy(&test_out.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn cli_mcp_stdio_handles_all_tools() {
    let root = workspace_root();
    let out_png = std::env::temp_dir().join("kardyn_it_mcp_full.png");
    let _ = std::fs::remove_file(&out_png);

    let mut child = test_cli()
        .current_dir(&root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");

    {
        let stdin = child.stdin.as_mut().unwrap();
        let reqs = [
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":15,"keys_down":["KeyD"]}}}),
            serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"examples/platformer-2d/scene.toml"}}}),
            serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"examples/platformer-2d/scene.toml","op":"spawn_entity","spec":{"name":"mcp_box","position":[0,3,0],"bodyType":"dynamic","shape":"box","halfExtents":[0.4,0.4,0.1]}}}}),
            serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"raycast","arguments":{"scene":"examples/platformer-2d/scene.toml","origin":[-5.0,1.0,0.0],"direction":[0.0,-1.0,0.0],"max_distance":10.0}}}),
            serde_json::json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"capture","arguments":{"scene":"examples/platformer-2d/scene.toml","out":out_png.to_str().unwrap(),"width":320,"height":240}}}),
            serde_json::json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"profile","arguments":{"scene":"examples/bounce-2d/scene.toml","ticks":60}}}),
            serde_json::json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"determinism_diff","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":120,"replay":"examples/platformer-2d/replay.json"}}}),
            serde_json::json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"order_check","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":120,"replay":"examples/platformer-2d/replay.json"}}}),
        ];
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("wait kardyn mcp");
    assert!(output.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid json-rpc response"))
        .collect();
    assert_eq!(lines.len(), 10);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "kardyn");
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 8);
    for (idx, resp) in lines.iter().enumerate().skip(2) {
        assert!(
            resp["result"].get("isError").is_none(),
            "MCP call {} failed: {resp}",
            idx + 1
        );
    }

    // Verify determinism_diff returned deterministic=true.
    let diff_text = lines[8]["result"]["content"][0]["text"].as_str().unwrap();
    let diff_json: serde_json::Value = serde_json::from_str(diff_text).unwrap();
    assert_eq!(diff_json["deterministic"], true);
    assert_eq!(diff_json["ticks_checked"], 120);
    assert!(diff_json["first_diff"].is_null());

    // Verify raycast hit tilemap ground.
    let ray_text = lines[5]["result"]["content"][0]["text"].as_str().unwrap();
    let ray_json: serde_json::Value = serde_json::from_str(ray_text).unwrap();
    assert!(ray_json["hit"].is_object());

    let bytes = std::fs::read(&out_png).expect("read mcp captured png");
    assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");
    let _ = std::fs::remove_file(&out_png);
}

#[test]
fn cli_rejects_invalid_flag_combinations_and_mismatched_replay() {
    let root = workspace_root();
    let bad_invocations: &[&[&str]] = &[
        &[
            "run",
            "examples/bounce-2d/scene.toml",
            "--window",
            "--ticks",
            "10",
        ],
        &[
            "run",
            "examples/bounce-2d/scene.toml",
            "--window",
            "--audio-out",
            "/tmp/kardyn_unused.wav",
        ],
        &[
            "run",
            "examples/platformer-2d/scene.toml",
            "--window",
            "--replay",
            "examples/platformer-2d/replay.json",
            "--record",
            "/tmp/kardyn_unused.json",
        ],
        &[
            "run",
            "examples/bounce-2d/scene.toml",
            "--record",
            "/tmp/kardyn_unused.json",
        ],
        &[
            "test",
            "--headless",
            "examples/bounce-2d/scene.toml",
            "--replay",
            "examples/platformer-2d/replay.json",
        ],
    ];

    for args in bad_invocations {
        let out = test_cli()
            .current_dir(&root)
            .args(*args)
            .output()
            .expect("run invalid cli invocation");
        assert!(
            !out.status.success(),
            "expected failure for args {:?}, but succeeded:\nstdout: {}\nstderr: {}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn cli_init_refuses_overwrite_without_force_and_allows_force() {
    let dir = std::env::temp_dir().join("kardyn_it_init_overwrite");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let existing_script = dir.join("script.ts");
    std::fs::write(&existing_script, "// custom user script\n").unwrap();

    // Must fail before touching any other file.
    let fail = test_cli()
        .args(["init", dir.to_str().unwrap(), "--mode", "2d"])
        .output()
        .expect("run kardyn init without force");
    assert!(!fail.status.success());
    assert!(
        !dir.join("scene.toml").exists(),
        "scene.toml must not be written when script.ts already exists"
    );
    assert_eq!(
        std::fs::read_to_string(&existing_script).unwrap(),
        "// custom user script\n"
    );

    // Must succeed with --force and overwrite cleanly.
    let ok = test_cli()
        .args(["init", dir.to_str().unwrap(), "--mode", "2d", "--force"])
        .output()
        .expect("run kardyn init with force");
    assert!(
        ok.status.success(),
        "kardyn init --force failed: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(dir.join("scene.toml").exists());
    assert!(
        std::fs::read_to_string(&existing_script)
            .unwrap()
            .contains("onFixedUpdate")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_platformer_runs_without_replay_and_rejects_midair_jump() {
    let root = workspace_root();

    // Running platformer-2d without a replay for 210 ticks must not fail replay-only assertions.
    let run = test_cli()
        .current_dir(&root)
        .args(["run", "examples/platformer-2d/scene.toml", "--ticks", "210"])
        .output()
        .expect("run platformer-2d without replay");
    assert!(
        run.status.success(),
        "platformer-2d without replay failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Verify via MCP that pressing Space on tick 2 (while airborne) does NOT trigger a jump.
    let mut child = test_cli()
        .current_dir(&root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        let reqs = [
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":1}}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":1,"keys_down":["Space"]}}}),
        ];
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    }
    let output = child.wait_with_output().expect("wait mcp");
    assert!(output.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let snap: serde_json::Value =
        serde_json::from_str(lines[1]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let player = snap["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "player")
        .unwrap();
    let vy = player["linear_velocity"][1].as_f64().unwrap();
    assert!(
        vy < 0.0,
        "airborne Space press at tick 2 must not jump, got vy={vy}"
    );
    assert!(
        snap["audio_events"].as_array().unwrap().is_empty(),
        "airborne Space press must not play jump sound"
    );
}

#[test]
fn cli_mcp_non_destructive_inspect_and_error_reporting() {
    let root = workspace_root();
    let mut child = test_cli()
        .current_dir(&root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");

    {
        let stdin = child.stdin.as_mut().unwrap();
        let reqs = [
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":10}}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"examples/platformer-2d/scene.toml","op":"spawn_entity","spec":{"name":"kept_box","position":[0,3,0],"bodyType":"dynamic","shape":"box","halfExtents":[0.4,0.4,0.1]}}}}),
            // Inspecting explicit ticks=0 must return an ephemeral tick-0 view without wiping the session.
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":0}}}),
            // Subsequent inspect without reset must still show tick 10 and kept_box.
            serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"examples/platformer-2d/scene.toml"}}}),
            // Mutating velocity on a bodyless entity must report isError=true.
            serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"examples/platformer-2d/scene.toml","op":"set_velocity","entity":"coin_1","value":[1,0,0]}}}),
            // Despawning a missing entity must report isError=true.
            serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"examples/platformer-2d/scene.toml","op":"despawn_entity","entity":"does_not_exist"}}}),
            // Mixing replay with keys_down injection must report isError=true.
            serde_json::json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":5,"replay":"examples/platformer-2d/replay.json","keys_down":["KeyD"]}}}),
        ];
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("wait mcp");
    assert!(output.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);

    // Ephemeral tick-0 inspect succeeded and reported tick 0 without kept_box.
    assert!(lines[2]["result"].get("isError").is_none());
    let snap0: serde_json::Value =
        serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snap0["tick"], 0);
    assert!(
        !snap0["entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "kept_box")
    );

    // Active session remained at tick 10 with kept_box intact.
    assert!(lines[3]["result"].get("isError").is_none());
    let snap_active: serde_json::Value =
        serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snap_active["tick"], 10);
    assert!(
        snap_active["entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "kept_box"),
        "inspect(ticks=0) must not destroy active session state"
    );

    // Error cases must set isError = true.
    assert_eq!(lines[4]["result"]["isError"], true);
    assert_eq!(lines[5]["result"]["isError"], true);
    assert_eq!(lines[6]["result"]["isError"], true);
}

#[test]
fn cli_mcp_preserves_session_on_rejected_step_and_validates_vec3_and_ephemeral_parity() {
    let root = workspace_root();
    let out_png = std::env::temp_dir().join("kardyn_it_ephemeral_parity.png");
    let _ = std::fs::remove_file(&out_png);

    let mut child = test_cli()
        .current_dir(&root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");

    {
        let stdin = child.stdin.as_mut().unwrap();
        let reqs = [
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":10}}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"examples/platformer-2d/scene.toml","op":"spawn_entity","spec":{"name":"kept_box","position":[0,3,0],"bodyType":"dynamic","shape":"box","halfExtents":[0.4,0.4,0.1]}}}}),
            // Invalid step mixing replay + keys_down must error WITHOUT discarding the active session.
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":5,"replay":"examples/platformer-2d/replay.json","keys_down":["KeyD"]}}}),
            // Active session must still be at tick 10 with 5 entities including kept_box.
            serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"examples/platformer-2d/scene.toml"}}}),
            // Malformed 3rd vector element must fail explicitly instead of defaulting to 0.
            serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"examples/platformer-2d/scene.toml","op":"set_position","entity":"player","value":[1,2,"bad"]}}}),
            // Ephemeral inspect(ticks=10) and capture(ticks=10) must agree on entity count (4).
            serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":10}}}),
            serde_json::json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"capture","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":10,"out":out_png.to_str().unwrap(),"width":160,"height":120}}}),
        ];
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("wait mcp");
    assert!(output.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);

    assert_eq!(lines[2]["result"]["isError"], true);

    // Active session preserved at tick 10 with kept_box after rejected step.
    assert!(lines[3]["result"].get("isError").is_none());
    let active: serde_json::Value =
        serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(active["tick"], 10);
    assert_eq!(active["entities"].as_array().unwrap().len(), 5);
    assert!(
        active["entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "kept_box")
    );

    // Malformed 3rd vector element rejected.
    assert_eq!(lines[4]["result"]["isError"], true);

    // Ephemeral inspect(ticks=10) and capture(ticks=10) agree on 4 entities.
    let eph_inspect: serde_json::Value =
        serde_json::from_str(lines[5]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let eph_capture: serde_json::Value =
        serde_json::from_str(lines[6]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(eph_inspect["entities"].as_array().unwrap().len(), 4);
    assert_eq!(eph_capture["entities"], 4);

    let _ = std::fs::remove_file(&out_png);
}

#[test]
fn cli_platformer_arbitrary_user_replay_and_mid_replay_reload_succeed() {
    let root = workspace_root();
    let idle_replay = std::env::temp_dir().join("kardyn_it_platformer_idle_replay.json");
    std::fs::write(
        &idle_replay,
        r#"{
  "scene": "platformer-2d",
  "seed": 7,
  "fixed_dt": 0.016666668,
  "frames": [
    { "tick": 10, "keys_down": ["Space"], "axes": {} },
    { "tick": 14, "keys_down": [], "axes": {} }
  ]
}"#,
    )
    .unwrap();

    // Replaying an ordinary user recording that collects 0 coins must succeed through tick 210.
    let run = test_cli()
        .current_dir(&root)
        .args([
            "run",
            "examples/platformer-2d/scene.toml",
            "--replay",
            idle_replay.to_str().unwrap(),
            "--ticks",
            "210",
        ])
        .output()
        .expect("run platformer-2d with user recording");
    assert!(
        run.status.success(),
        "ordinary user replay failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_file(&idle_replay);

    // Reloading platformer script mid-replay at tick 105 must preserve coin progress through tick 210.
    let mut child = test_cli()
        .current_dir(&root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        let reqs = [
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":105,"replay":"examples/platformer-2d/replay.json"}}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"examples/platformer-2d/scene.toml","op":"reload_scripts"}}}),
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/platformer-2d/scene.toml","ticks":105}}}),
        ];
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    }
    let output = child.wait_with_output().expect("wait mcp");
    assert!(output.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    for (idx, resp) in lines.iter().enumerate() {
        assert!(
            resp["result"].get("isError").is_none(),
            "mid-replay reload step {} failed: {resp}",
            idx + 1
        );
    }
    let final_snap: serde_json::Value =
        serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(final_snap["tick"], 210);
    // All 3 coins collected -> only player remains (1 entity), and collected log shows total=3!
    assert_eq!(final_snap["entities"].as_array().unwrap().len(), 1);
    let logs = final_snap["logs"].as_array().unwrap();
    assert!(
        logs.iter()
            .any(|l| l.as_str().unwrap_or("").contains("total=3")),
        "expected coin_3 collection to report total=3 after mid-replay reload, logs={logs:?}"
    );
}

#[test]
fn cli_mcp_rolls_back_existing_session_on_mid_batch_step_failure() {
    let dir = std::env::temp_dir().join("kardyn_it_mcp_rollback");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let scene_path = dir.join("scene.toml");
    let script_path = dir.join("script.ts");
    std::fs::write(
        &scene_path,
        r#"
[scene]
name = "rollback-test"
mode = "2d"

[[scripts]]
path = "script.ts"

[[entities]]
name = "mover"
[entities.transform]
position = [0.0, 0.0, 0.0]
"#,
    )
    .unwrap();
    std::fs::write(
        &script_path,
        r#"
export function onFixedUpdate(world: any): void {
  const m = world.getEntity("mover");
  if (m !== null) {
    world.setPosition("mover", m.position.x + 1.0, 0, 0);
  }
  world.assert(world.tick < 4, "intentional failure at tick 4");
}
"#,
    )
    .unwrap();

    let mut child = test_cli()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        let sp = scene_path.to_str().unwrap();
        let reqs = [
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"step","arguments":{"scene":sp,"ticks":2}}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"step","arguments":{"scene":sp,"ticks":4}}}),
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":sp}}}),
        ];
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("wait mcp");
    assert!(output.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0]["result"].get("isError").is_none());
    assert_eq!(lines[1]["result"]["isError"], true);
    assert!(lines[2]["result"].get("isError").is_none());

    // Active session must have rolled back cleanly to tick 2 with mover at x = 2.0.
    let snap: serde_json::Value =
        serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snap["tick"], 2);
    let mover_x = snap["entities"][0]["position"][0].as_f64().unwrap();
    assert!(
        (mover_x - 2.0).abs() < 1e-4,
        "expected rolled-back mover x=2.0, got {mover_x}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_mcp_rollback_uses_snapshotted_scripts_after_reload_and_broken_disk_edit() {
    use std::io::BufRead;

    let dir = std::env::temp_dir().join("kardyn_it_mcp_rollback_reload");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let scene_path = dir.join("scene.toml");
    let script_path = dir.join("script.ts");
    std::fs::write(
        &scene_path,
        r#"
[scene]
name = "rollback-reload"
mode = "2d"

[[scripts]]
path = "script.ts"

[[entities]]
name = "mover"
[entities.transform]
position = [0.0, 0.0, 0.0]
"#,
    )
    .unwrap();
    // Version 1: moves +1 per tick.
    std::fs::write(
        &script_path,
        r#"
export function onFixedUpdate(world: any): void {
  const m = world.getEntity("mover");
  if (m !== null) world.setPosition("mover", m.position.x + 1.0, 0, 0);
}
"#,
    )
    .unwrap();

    let mut child = test_cli()
        .current_dir(&dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    // Pass relative scene path to verify rollback works without disk even after script deletion.
    let sp = "scene.toml";

    let mut rpc = |req: serde_json::Value| -> serde_json::Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    // 1. Step 2 ticks under v1 -> mover at x = 2.0, tick = 2.
    let r1 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"step","arguments":{"scene":sp,"ticks":2}}}),
    );
    assert!(r1["result"].get("isError").is_none());

    // 2. Edit script to v2 (+10 per tick, fails at tick 4) and reload.
    std::fs::write(
        &script_path,
        r#"
export function onFixedUpdate(world: any): void {
  const m = world.getEntity("mover");
  if (m !== null) world.setPosition("mover", m.position.x + 10.0, 0, 0);
  world.assert(world.tick < 4, "fail at tick 4");
}
"#,
    )
    .unwrap();
    let r2 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":sp,"op":"reload_scripts"}}}),
    );
    assert!(r2["result"].get("isError").is_none());

    // 3. Failed despawn must NOT disturb mover x = 2.0.
    let r3 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":sp,"op":"despawn_entity","entity":"missing"}}}),
    );
    assert_eq!(r3["result"]["isError"], true);
    let r4 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":sp}}}),
    );
    let snap4: serde_json::Value =
        serde_json::from_str(r4["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!((snap4["entities"][0]["position"][0].as_f64().unwrap() - 2.0).abs() < 1e-4);

    // 4. Delete script.ts completely from disk, then trigger mid-batch step failure at tick 4.
    std::fs::remove_file(&script_path).unwrap();
    let r5 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"step","arguments":{"scene":sp,"ticks":4}}}),
    );
    assert_eq!(r5["result"]["isError"], true);

    // 5. Inspect must STILL show tick = 2 and mover x = 2.0 (NOT 20.0, NOT tick 4).
    let r6 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":sp}}}),
    );
    let snap6: serde_json::Value =
        serde_json::from_str(r6["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snap6["tick"], 2);
    let final_x = snap6["entities"][0]["position"][0].as_f64().unwrap();
    assert!(
        (final_x - 2.0).abs() < 1e-4,
        "rollback after reload + broken disk script must preserve x=2.0, got {final_x}"
    );

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn cli_mcp_rollback_preserves_symlinked_entry_and_imported_scripts() {
    use std::io::BufRead;
    use std::os::unix::fs::symlink;

    let dir = std::env::temp_dir().join("kardyn_it_mcp_rollback_symlink");
    let _ = std::fs::remove_dir_all(&dir);
    let targets = dir.join("targets");
    let proj = dir.join("proj");
    std::fs::create_dir_all(&targets).unwrap();
    std::fs::create_dir_all(&proj).unwrap();

    let real_const = targets.join("real_const.ts");
    let real_script = targets.join("real_script.ts");
    std::fs::write(&real_const, "export const STEP = 1.0;\n").unwrap();
    std::fs::write(
        &real_script,
        r#"
import { STEP } from "./const_link";
export function onFixedUpdate(world: any): void {
  const m = world.getEntity("mover");
  if (m !== null) world.setPosition("mover", m.position.x + STEP, 0, 0);
}
"#,
    )
    .unwrap();
    // Place symlinked helper next to target AND symlinked entry script inside proj.
    symlink(&real_const, targets.join("const_link.ts")).unwrap();
    let script_link = proj.join("script.ts");
    symlink(&real_script, &script_link).unwrap();

    std::fs::write(
        proj.join("scene.toml"),
        r#"
[scene]
name = "symlink-rollback"
mode = "2d"

[[scripts]]
path = "script.ts"

[[entities]]
name = "mover"
[entities.transform]
position = [0.0, 0.0, 0.0]
"#,
    )
    .unwrap();

    let mut child = test_cli()
        .current_dir(&proj)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn kardyn mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());

    let mut rpc = |req: serde_json::Value| -> serde_json::Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    // 1. Step 2 ticks under v1 -> tick = 2, x = 2.0.
    let r1 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"step","arguments":{"scene":"scene.toml","ticks":2}}}),
    );
    assert!(r1["result"].get("isError").is_none());

    // 2. Edit target script to v2 (+10/tick, assert tick < 4) and reload via intact symlink.
    std::fs::write(&real_const, "export const STEP = 10.0;\n").unwrap();
    std::fs::write(
        &real_script,
        r#"
import { STEP } from "./const_link";
export function onFixedUpdate(world: any): void {
  const m = world.getEntity("mover");
  if (m !== null) world.setPosition("mover", m.position.x + STEP, 0, 0);
  world.assert(world.tick < 4, "fail at tick 4");
}
"#,
    )
    .unwrap();
    let r2 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mutate","arguments":{"scene":"scene.toml","op":"reload_scripts"}}}),
    );
    assert!(r2["result"].get("isError").is_none());

    // 3. Failing 4-tick step with intact symlink must roll back to tick = 2, x = 2.0.
    let r3 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"step","arguments":{"scene":"scene.toml","ticks":4}}}),
    );
    assert_eq!(r3["result"]["isError"], true);
    let r4 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"scene.toml"}}}),
    );
    let snap4: serde_json::Value =
        serde_json::from_str(r4["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snap4["tick"], 2);
    assert!((snap4["entities"][0]["position"][0].as_f64().unwrap() - 2.0).abs() < 1e-4);

    // 4. Even after unlinking symlink and target, another failing step STILL rolls back cleanly.
    std::fs::remove_file(&script_link).unwrap();
    std::fs::remove_file(&real_script).unwrap();
    let r5 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"step","arguments":{"scene":"scene.toml","ticks":4}}}),
    );
    assert_eq!(r5["result"]["isError"], true);
    let r6 = rpc(
        serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"scene.toml"}}}),
    );
    let snap6: serde_json::Value =
        serde_json::from_str(r6["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snap6["tick"], 2);
    assert!((snap6["entities"][0]["position"][0].as_f64().unwrap() - 2.0).abs() < 1e-4);

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_video_exports_png_sequence_and_mp4_with_audio() {
    let root = workspace_root();
    let dir = std::env::temp_dir().join("kardyn_it_video_export");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. PNG frame sequence requires no external encoder and produces moving frames.
    let seq_target = dir.join("clip.png");
    let seq = test_cli()
        .current_dir(&root)
        .args([
            "video",
            "examples/animated-3d/scene.toml",
            "--ticks",
            "12",
            "--fps",
            "30",
            "--width",
            "160",
            "--height",
            "120",
            "--out",
            seq_target.to_str().unwrap(),
        ])
        .output()
        .expect("run kardyn video png sequence");
    assert!(
        seq.status.success(),
        "video png sequence stderr: {}",
        String::from_utf8_lossy(&seq.stderr)
    );
    let f0 = std::fs::read(dir.join("clip_00000.png")).expect("frame 0");
    let f5 = std::fs::read(dir.join("clip_00005.png")).expect("frame 5");
    assert_eq!(&f0[0..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&f5[0..8], b"\x89PNG\r\n\x1a\n");
    assert_ne!(f0, f5, "animated-3d frames must change over time");

    // 2. Reject invalid flag combinations and odd YUV420 dimensions.
    let bad_odd = test_cli()
        .current_dir(&root)
        .args([
            "video",
            "examples/animated-3d/scene.toml",
            "--ticks",
            "6",
            "--width",
            "161",
            "--height",
            "120",
            "--out",
            dir.join("odd.mp4").to_str().unwrap(),
        ])
        .output()
        .expect("run kardyn video odd width");
    assert!(!bad_odd.status.success());

    let bad_both = test_cli()
        .current_dir(&root)
        .args([
            "video",
            "examples/animated-3d/scene.toml",
            "--ticks",
            "10",
            "--duration",
            "1.0",
            "--out",
            dir.join("both.png").to_str().unwrap(),
        ])
        .output()
        .expect("run kardyn video ticks+duration");
    assert!(!bad_both.status.success());

    // 3. When ffmpeg is installed on PATH, verify real MP4 export with muxed audio.
    let has_ffmpeg = Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if has_ffmpeg {
        let mp4_path = dir.join("showcase.mp4");
        let mp4 = test_cli()
            .current_dir(&root)
            .args([
                "video",
                "examples/animated-3d/scene.toml",
                "--ticks",
                "30",
                "--fps",
                "30",
                "--width",
                "160",
                "--height",
                "120",
                "--out",
                mp4_path.to_str().unwrap(),
            ])
            .output()
            .expect("run kardyn video mp4");
        assert!(
            mp4.status.success(),
            "video mp4 stderr: {}",
            String::from_utf8_lossy(&mp4.stderr)
        );
        let bytes = std::fs::read(&mp4_path).expect("read mp4");
        assert!(bytes.len() > 2048, "expected non-trivial mp4 output");
        assert_eq!(&bytes[4..8], b"ftyp", "expected ISO BMFF ftyp header");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_package_bundles_standalone_project_and_enforces_safety() {
    let root = workspace_root();
    let dir = std::env::temp_dir().join("kardyn_it_package_test");
    let _ = std::fs::remove_dir_all(&dir);

    // 1. Package animated-3d with --verify and verify every transitive glTF/PBR/WAV dependency is bundled.
    let anim_bundle = dir.join("animated_bundle");
    let pkg1 = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/animated-3d/scene.toml",
            "--verify",
            "--out",
            anim_bundle.to_str().unwrap(),
        ])
        .output()
        .expect("run kardyn package animated-3d");
    assert!(
        pkg1.status.success(),
        "package animated-3d stderr: {}",
        String::from_utf8_lossy(&pkg1.stderr)
    );
    for rel in [
        "scene.toml",
        "script.ts",
        "kardyn-bundle.json",
        "assets/cad_pedestal.glb",
        "assets/robot_arm.gltf",
        "assets/robot_arm.bin",
        "assets/panel_albedo.png",
        "assets/panel_normal.png",
        "assets/panel_mr.png",
        "assets/chime.wav",
    ] {
        assert!(
            anim_bundle.join(rel).is_file(),
            "expected packaged file {rel} in bundle"
        );
    }
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(anim_bundle.join("kardyn-bundle.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["format"], "kardyn-bundle-v2");
    assert_eq!(manifest["verified"], true);
    assert_eq!(manifest["scene_name"], "animated-3d");

    // Packaged bundle must pass `kardyn test --headless` completely standalone from its isolated directory.
    let standalone_anim = test_cli()
        .current_dir(&anim_bundle)
        .args(["test", "--headless", "scene.toml"])
        .output()
        .expect("test packaged animated-3d");
    assert!(
        standalone_anim.status.success(),
        "standalone animated-3d failed: {}",
        String::from_utf8_lossy(&standalone_anim.stderr)
    );

    // 2. Package platformer-2d with replay + prefabs + tilemap spritesheet + imported TS modules.
    let plat_bundle = dir.join("platformer_bundle");
    let pkg2 = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/platformer-2d/scene.toml",
            "--replay",
            "examples/platformer-2d/replay.json",
            "--verify",
            "--out",
            plat_bundle.to_str().unwrap(),
        ])
        .output()
        .expect("run kardyn package platformer-2d");
    assert!(
        pkg2.status.success(),
        "package platformer-2d stderr: {}",
        String::from_utf8_lossy(&pkg2.stderr)
    );
    let standalone_plat = test_cli()
        .current_dir(&plat_bundle)
        .args([
            "test",
            "--headless",
            "scene.toml",
            "--replay",
            "replay.json",
        ])
        .output()
        .expect("test packaged platformer-2d");
    assert!(
        standalone_plat.status.success(),
        "standalone platformer-2d failed: {}",
        String::from_utf8_lossy(&standalone_plat.stderr)
    );

    // 3. Refuses overwrite without --force, allows overwrite with --force, and rejects ancestor --out.
    let no_force = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/animated-3d/scene.toml",
            "--out",
            anim_bundle.to_str().unwrap(),
        ])
        .output()
        .expect("run package without force");
    assert!(!no_force.status.success());

    let with_force = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/animated-3d/scene.toml",
            "--force",
            "--out",
            anim_bundle.to_str().unwrap(),
        ])
        .output()
        .expect("run package with force");
    assert!(with_force.status.success());

    let ancestor_out = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/animated-3d/scene.toml",
            "--force",
            "--out",
            "examples",
        ])
        .output()
        .expect("run package into ancestor dir");
    assert!(!ancestor_out.status.success());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_foundry_3d_packages_standalone_and_mouse_camera_ray_replay_is_deterministic() {
    let root = workspace_root();
    let dir = std::env::temp_dir().join("kardyn_it_m4_foundry_mouse");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Inspect foundry-3d at tick 130 and verify Milestone 4 snapshot fields.
    let inspect = test_cli()
        .current_dir(&root)
        .args([
            "inspect",
            "examples/foundry-3d/scene.toml",
            "--ticks",
            "130",
        ])
        .output()
        .expect("inspect foundry-3d");
    assert!(
        inspect.status.success(),
        "inspect foundry-3d failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let snap: serde_json::Value =
        serde_json::from_slice(&inspect.stdout).expect("parse foundry-3d inspect json");
    assert_eq!(snap["point_lights"].as_array().unwrap().len(), 3);
    assert!(!snap["particles"].as_array().unwrap().is_empty());
    assert!(!snap["hud"].as_array().unwrap().is_empty());
    assert!(snap["lighting"]["sky_top"].is_array());
    assert!(snap["lighting"]["sky_horizon"].is_array());

    // 2. Package foundry-3d (including convex_hull GLB + skinned glTF + PBR textures + WAV) and test standalone.
    let bundle_dir = dir.join("foundry_bundle");
    let pkg = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/foundry-3d/scene.toml",
            "--verify",
            "--out",
            bundle_dir.to_str().unwrap(),
        ])
        .output()
        .expect("package foundry-3d");
    assert!(
        pkg.status.success(),
        "package foundry-3d failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    assert!(bundle_dir.join("assets/forge_anvil.glb").is_file());
    assert!(bundle_dir.join("assets/robot_arm.gltf").is_file());
    assert!(bundle_dir.join("kardyn-bundle.json").is_file());

    let standalone = test_cli()
        .current_dir(&bundle_dir)
        .args(["test", "--headless", "scene.toml"])
        .output()
        .expect("test packaged foundry-3d");
    assert!(
        standalone.status.success(),
        "standalone foundry-3d failed: {}",
        String::from_utf8_lossy(&standalone.stderr)
    );

    // 3. Deterministic mouse + scroll replay and cameraRay + raycast picking in 3D.
    let mouse_dir = dir.join("mouse_pick");
    std::fs::create_dir_all(&mouse_dir).unwrap();
    let scene_path = mouse_dir.join("scene.toml");
    let script_path = mouse_dir.join("script.ts");
    let replay_path = mouse_dir.join("replay.json");

    std::fs::write(
        &scene_path,
        r#"
[scene]
name = "mouse-pick-3d"
mode = "3d"
fixed_dt = 0.016666668
gravity = [0.0, 0.0, 0.0]
seed = 99
default_ticks = 12

[camera]
position = [0.0, 0.0, 6.0]
target = [0.0, 0.0, 0.0]
up = [0.0, 1.0, 0.0]
fov_deg = 50.0

[[lights]]
name = "cursor_light"
position = [0.0, 1.0, 3.0]
color = [0.4, 0.9, 1.0]
intensity = 4.0
range = 10.0

[[scripts]]
path = "script.ts"

[[entities]]
name = "target_cube"
[entities.transform]
position = [0.0, 0.0, 0.0]
[entities.body]
body_type = "static"
[entities.collider]
shape = "box"
half_extents = [1.0, 1.0, 1.0]
[entities.render]
primitive = "box"
color = [0.3, 0.7, 0.95, 1.0]
"#,
    )
    .unwrap();

    std::fs::write(
        &script_path,
        r#"
let sawClickHit = false;
let sawScroll = false;
let sawDelta = false;

export function onFixedUpdate(world: any): void {
  const pos = world.input.mousePosition();
  const delta = world.input.mouseDelta();
  const scroll = world.input.scrollDelta();

  if (Math.abs(delta.x) > 0.05) {
    sawDelta = true;
  }
  if (scroll.y > 0.5) {
    sawScroll = true;
  }
  if (world.input.wasMousePressed("left")) {
    const ray = world.cameraRay(pos.x, pos.y, 16 / 9);
    const hit = world.raycast(
      ray.origin.x,
      ray.origin.y,
      ray.origin.z,
      ray.direction.x,
      ray.direction.y,
      ray.direction.z,
      20.0,
    );
    world.assert(hit !== null && hit.entity === "target_cube", "center mouse click must pick target_cube");
    sawClickHit = true;
    world.setLight("cursor_light", { position: [hit.point.x, hit.point.y, hit.point.z + 1.0], intensity: 9.0 });
    world.spawnParticles({ position: [hit.point.x, hit.point.y, hit.point.z], count: 8 });
  }
  world.ui.clear();
  world.ui.text(0.05, 0.05, sawClickHit ? "HIT" : "WAIT", 1.5);
  if (world.tick === 12) {
    world.assert(sawClickHit, "expected mouse press camera-ray hit");
    world.assert(sawScroll, "expected scroll wheel delta in replay");
    world.assert(sawDelta, "expected non-zero mouse delta between frames");
  }
}
"#,
    )
    .unwrap();

    std::fs::write(
        &replay_path,
        r#"{
  "scene": "mouse-pick-3d",
  "seed": 99,
  "fixed_dt": 0.016666668,
  "frames": [
    { "tick": 1, "keys_down": [], "axes": {}, "mouse_pos": [0.2, 0.5], "scroll_delta": [0.0, 0.0] },
    { "tick": 4, "keys_down": ["MouseLeft"], "axes": {}, "mouse_pos": [0.5, 0.5], "scroll_delta": [0.0, 1.0] },
    { "tick": 5, "keys_down": [], "axes": {}, "mouse_pos": [0.5, 0.5], "scroll_delta": [0.0, 0.0] }
  ]
}"#,
    )
    .unwrap();

    let mouse_test = test_cli()
        .args([
            "test",
            "--headless",
            scene_path.to_str().unwrap(),
            "--replay",
            replay_path.to_str().unwrap(),
        ])
        .output()
        .expect("run mouse pick replay test");
    assert!(
        mouse_test.status.success(),
        "mouse pick replay test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&mouse_test.stdout),
        String::from_utf8_lossy(&mouse_test.stderr)
    );
    assert!(String::from_utf8_lossy(&mouse_test.stdout).contains("deterministic=true"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_citadel_3d_transitions_packages_both_levels_and_exports_stereo_audio() {
    let root = workspace_root();
    let dir = std::env::temp_dir().join("kardyn_it_m5_citadel");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Inspect after transition into Level 2 and verify carried state, post-process, and spatial audio pan.
    let inspect = test_cli()
        .current_dir(&root)
        .args([
            "inspect",
            "examples/citadel-3d/scene.toml",
            "--ticks",
            "190",
        ])
        .output()
        .expect("inspect citadel-3d");
    assert!(
        inspect.status.success(),
        "inspect citadel-3d failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let snap: serde_json::Value =
        serde_json::from_slice(&inspect.stdout).expect("parse citadel-3d inspect json");
    assert_eq!(snap["scene_name"], "citadel-sanctum");
    assert_eq!(
        snap["persistent_entities"],
        serde_json::json!(["relic_crystal"])
    );
    let pickup = &snap["components"]["relic_crystal"]["pickup"];
    assert_eq!(pickup["owner"], "hero");
    assert!(pickup["tick"].as_u64().unwrap() < 102);
    assert_eq!(snap["state"]["relics"], "1");
    assert_eq!(snap["state"]["portalEntered"], "true");
    assert!(snap["post_process"]["bloom_intensity"].as_f64().unwrap() > 0.5);
    assert!(
        snap["audio_events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|ev| ev["pan"].as_f64().unwrap_or(0.0).abs() > 0.05),
        "expected spatial audio events with non-zero stereo pan"
    );

    // 2. Run headless and export stereo WAV mixdown across both levels.
    let wav_path = dir.join("citadel_stereo.wav");
    let run_out = test_cli()
        .current_dir(&root)
        .args([
            "run",
            "examples/citadel-3d/scene.toml",
            "--ticks",
            "240",
            "--audio-out",
            wav_path.to_str().unwrap(),
        ])
        .output()
        .expect("run citadel-3d stereo audio");
    assert!(
        run_out.status.success(),
        "citadel-3d stereo audio run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let wav = std::fs::read(&wav_path).expect("read stereo wav");
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    let channels = u16::from_le_bytes([wav[22], wav[23]]);
    assert_eq!(channels, 2, "expected 2-channel stereo WAV output");
    assert!(wav.len() > 20_000);

    // 3. Package two-level citadel-3d and confirm both levels + CAD assets run standalone.
    let bundle_dir = dir.join("citadel_bundle");
    let pkg = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/citadel-3d/scene.toml",
            "--verify",
            "--out",
            bundle_dir.to_str().unwrap(),
        ])
        .output()
        .expect("package citadel-3d");
    assert!(
        pkg.status.success(),
        "package citadel-3d failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    for rel in [
        "scene.toml",
        "script.ts",
        "level2.toml",
        "level2.ts",
        "assets/citadel_gate.glb",
        "assets/sanctum_obelisk.glb",
        "assets/chime.wav",
        "kardyn-bundle.json",
    ] {
        assert!(
            bundle_dir.join(rel).is_file(),
            "expected multi-scene packaged file {rel}"
        );
    }

    let standalone = test_cli()
        .current_dir(&bundle_dir)
        .args(["test", "--headless", "scene.toml"])
        .output()
        .expect("test packaged citadel-3d");
    assert!(
        standalone.status.success(),
        "standalone citadel-3d failed: {}",
        String::from_utf8_lossy(&standalone.stderr)
    );
    assert!(String::from_utf8_lossy(&standalone.stdout).contains("citadel-sanctum"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_sentinel_3d_spotlights_debug_gizmos_shake_save_slots_and_package() {
    let root = workspace_root();
    let dir = std::env::temp_dir().join("kardyn_it_sentinel_m6");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Inspect mid-EMP burst (tick 108): verify spotlights, debug gizmos, dynamic scale/color/post-process.
    let inspect_mid = test_cli()
        .current_dir(&root)
        .args([
            "inspect",
            "examples/sentinel-3d/scene.toml",
            "--ticks",
            "108",
        ])
        .output()
        .expect("inspect sentinel-3d tick 108");
    assert!(
        inspect_mid.status.success(),
        "inspect sentinel-3d tick 108 failed: {}",
        String::from_utf8_lossy(&inspect_mid.stderr)
    );
    let snap: serde_json::Value =
        serde_json::from_slice(&inspect_mid.stdout).expect("parse sentinel-3d inspect json");
    assert_eq!(snap["scene_name"], "sentinel-3d");
    assert!(
        snap["point_lights"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l.get("direction").is_some_and(|d| d.is_array())
                && l.get("cone_deg").is_some_and(|c| c.is_number()))
            .count()
            >= 2,
        "expected two active cone spotlights"
    );
    assert!(
        snap["debug_lines"].as_array().unwrap().len() >= 20,
        "expected world-space debug gizmo lines (cones + box + EMP sphere)"
    );
    assert!(
        snap["post_process"]["bloom_intensity"].as_f64().unwrap() > 0.85,
        "expected runtime EMP bloom boost"
    );
    let emp_ring = snap["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "emp_ring")
        .expect("emp_ring entity");
    assert!(
        emp_ring["scale"][0].as_f64().unwrap() > 0.5,
        "expected emp_ring scale expansion via setScale"
    );
    assert_eq!(snap["state"]["checkpoint"], "\"emp_triggered\"");

    // 2. Inspect after save-slot verification (tick 200).
    let inspect_late = test_cli()
        .current_dir(&root)
        .args([
            "inspect",
            "examples/sentinel-3d/scene.toml",
            "--ticks",
            "200",
        ])
        .output()
        .expect("inspect sentinel-3d tick 200");
    assert!(inspect_late.status.success());
    let snap_late: serde_json::Value =
        serde_json::from_slice(&inspect_late.stdout).expect("parse sentinel-3d late json");
    assert_eq!(snap_late["state"]["slot_verified"], "true");

    // 3. Package sentinel-3d standalone and verify deterministic execution.
    let bundle_dir = dir.join("sentinel_bundle");
    let pkg = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/sentinel-3d/scene.toml",
            "--verify",
            "--out",
            bundle_dir.to_str().unwrap(),
        ])
        .output()
        .expect("package sentinel-3d");
    assert!(
        pkg.status.success(),
        "package sentinel-3d failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    for rel in [
        "scene.toml",
        "script.ts",
        "assets/sentinel_turret.glb",
        "assets/chime.wav",
        "kardyn-bundle.json",
    ] {
        assert!(
            bundle_dir.join(rel).is_file(),
            "expected packaged sentinel-3d file {rel}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_bastion_3d_trimesh_capsule_hierarchy_instancing_and_package() {
    let root = workspace_root();
    let dir = std::env::temp_dir().join(format!("kardyn-bastion-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Inspect tick 160 to verify capsule hero reached upper trimesh deck, visor tracks hero,
    // CCD bolt stopped at layer-1 shield wall, and layer-2 ghost drone passed through.
    let inspect = test_cli()
        .current_dir(&root)
        .args([
            "inspect",
            "examples/bastion-3d/scene.toml",
            "--ticks",
            "160",
        ])
        .output()
        .expect("inspect bastion-3d");
    assert!(
        inspect.status.success(),
        "inspect bastion-3d failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let snap: serde_json::Value =
        serde_json::from_slice(&inspect.stdout).expect("parse bastion-3d inspect json");
    assert_eq!(snap["scene_name"], "bastion-3d");
    assert_eq!(snap["state"]["reachedUpperDeck"], "true");
    assert_eq!(snap["state"]["shieldBlocked"], "true");

    // 2. Capture headless PNG confirming retained instanced turrets + capsule + trimesh render cleanly.
    let png_path = dir.join("bastion.png");
    let cap = test_cli()
        .current_dir(&root)
        .args([
            "capture",
            "examples/bastion-3d/scene.toml",
            "--ticks",
            "20",
            "--width",
            "320",
            "--height",
            "180",
            "--out",
            png_path.to_str().unwrap(),
        ])
        .output()
        .expect("capture bastion-3d");
    assert!(
        cap.status.success(),
        "capture bastion-3d failed: {}",
        String::from_utf8_lossy(&cap.stderr)
    );
    assert!(png_path.is_file());

    // 3. Package bastion-3d standalone and verify trimesh GLB + instanced GLB + glTF deps bundle and pass.
    let bundle_dir = dir.join("bundle");
    let pkg = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/bastion-3d/scene.toml",
            "--out",
            bundle_dir.to_str().unwrap(),
        ])
        .output()
        .expect("package bastion-3d");
    assert!(
        pkg.status.success(),
        "package bastion-3d failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    for rel in [
        "scene.toml",
        "script.ts",
        "assets/bastion_arena.glb",
        "assets/sentinel_turret.glb",
        "assets/robot_arm.gltf",
        "assets/robot_arm.bin",
        "kardyn-bundle.json",
    ] {
        assert!(
            bundle_dir.join(rel).is_file(),
            "expected packaged bastion-3d file {rel}"
        );
    }

    let standalone = test_cli()
        .args([
            "test",
            "--headless",
            bundle_dir.join("scene.toml").to_str().unwrap(),
            "--ticks",
            "180",
        ])
        .output()
        .expect("test packaged bastion-3d");
    assert!(
        standalone.status.success(),
        "standalone packaged bastion-3d failed: {}",
        String::from_utf8_lossy(&standalone.stderr)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_sanctuary_3d_skybox_csm_ssao_alpha_gpu_skinning_and_package() {
    let root = workspace_root();
    let dir = std::env::temp_dir().join(format!("kardyn-sanctuary-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Capture PNG exercising equirectangular skybox + IBL, 2-cascade CSM, spotlight shadow,
    // alpha-masked bronze lattice, sorted translucent glass, GPU skinning, and SSAO.
    let png_path = dir.join("sanctuary.png");
    let cap = test_cli()
        .current_dir(&root)
        .args([
            "capture",
            "examples/sanctuary-3d/scene.toml",
            "--ticks",
            "40",
            "--width",
            "320",
            "--height",
            "180",
            "--out",
            png_path.to_str().unwrap(),
        ])
        .output()
        .expect("capture sanctuary-3d");
    assert!(
        cap.status.success(),
        "capture sanctuary-3d failed: {}",
        String::from_utf8_lossy(&cap.stderr)
    );
    assert!(png_path.is_file());

    // 2. Package sanctuary-3d standalone and verify skybox + mask texture + glTF deps bundle and pass.
    let bundle_dir = dir.join("bundle");
    let pkg = test_cli()
        .current_dir(&root)
        .args([
            "package",
            "examples/sanctuary-3d/scene.toml",
            "--out",
            bundle_dir.to_str().unwrap(),
        ])
        .output()
        .expect("package sanctuary-3d");
    assert!(
        pkg.status.success(),
        "package sanctuary-3d failed: {}",
        String::from_utf8_lossy(&pkg.stderr)
    );
    for rel in [
        "scene.toml",
        "script.ts",
        "assets/sanctuary_hall.glb",
        "assets/twilight_skybox.png",
        "assets/lattice_mask.png",
        "assets/robot_arm.gltf",
        "assets/robot_arm.bin",
        "kardyn-bundle.json",
    ] {
        assert!(
            bundle_dir.join(rel).is_file(),
            "expected packaged sanctuary-3d file {rel}"
        );
    }

    let standalone = test_cli()
        .args([
            "test",
            "--headless",
            bundle_dir.join("scene.toml").to_str().unwrap(),
            "--ticks",
            "140",
        ])
        .output()
        .expect("test packaged sanctuary-3d");
    assert!(
        standalone.status.success(),
        "standalone packaged sanctuary-3d failed: {}",
        String::from_utf8_lossy(&standalone.stderr)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fingerprints_survive_rebuilds_and_detect_content_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sample");
    let out = temp.path().join("game");
    let init = || {
        test_cli()
            .arg("init")
            .arg(&root)
            .arg("--force")
            .output()
            .unwrap()
    };
    assert!(init().status.success());
    let id = std::fs::read_to_string(root.join("kardyn.project")).unwrap();
    assert!(init().status.success());
    assert_eq!(
        id,
        std::fs::read_to_string(root.join("kardyn.project")).unwrap()
    );
    let package = || {
        let run = test_cli()
            .arg("package")
            .arg(root.join("scene.toml"))
            .arg("--out")
            .arg(&out)
            .arg("--force")
            .output()
            .unwrap();
        assert!(run.status.success(), "{:?}", run.stderr);
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(out.join("kardyn-bundle.json")).unwrap(),
        )
        .unwrap()
    };
    let verify = || {
        test_cli()
            .arg("verify")
            .arg(&out)
            .output()
            .unwrap()
            .status
            .success()
    };
    let first = package();
    assert_eq!(first["project_id"], id.trim());
    assert_eq!(first, package());
    assert!(verify());
    for name in ["engine_source_sha256", "packager_sha256", "content_sha256"] {
        assert_eq!(first[name].as_str().unwrap().len(), 64);
    }
    std::fs::write(out.join("extra"), "unexpected").unwrap();
    assert!(!verify());
    std::fs::remove_file(out.join("extra")).unwrap();
    std::fs::write(out.join("scene.toml"), "changed").unwrap();
    assert!(!verify());
    std::fs::OpenOptions::new()
        .append(true)
        .open(root.join("scene.toml"))
        .unwrap()
        .write_all(b"\n")
        .unwrap();
    let changed = package();
    assert_ne!(first["content_sha256"], changed["content_sha256"]);
    assert_eq!(first["packager_sha256"], changed["packager_sha256"]);
    assert!(verify());
}

#[cfg(target_os = "linux")]
#[test]
fn telemetry_first_use_and_opt_out_are_local() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("kardyn");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(config.join("posthog-token"), "phc_fixture").unwrap();
    let cli = || {
        let mut cmd = Command::new(kardyn_bin());
        cmd.current_dir(temp.path())
            .env("XDG_CONFIG_HOME", temp.path())
            .env_remove("CI")
            .env_remove("DO_NOT_TRACK")
            .env_remove("KARDYN_TELEMETRY");
        cmd
    };
    for pair in [
        ("CI", "1"),
        ("DO_NOT_TRACK", "1"),
        ("KARDYN_TELEMETRY", "0"),
    ] {
        assert!(
            cli()
                .env(pair.0, pair.1)
                .args(["init", pair.0])
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!config.join("telemetry.json").exists());
    }
    let first = cli().args(["init", "private-name"]).output().unwrap();
    assert!(String::from_utf8_lossy(&first.stderr).contains("telemetry disable"));
    let inspect = || {
        cli()
            .args(["telemetry", "inspect"])
            .output()
            .unwrap()
            .stdout
    };
    let events = inspect();
    assert!(!String::from_utf8_lossy(&events).contains("private-name"));
    assert_eq!(
        serde_json::from_slice::<Vec<serde_json::Value>>(&events)
            .unwrap()
            .len(),
        2
    );
    assert!(
        cli()
            .args(["telemetry", "disable"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cli()
            .args(["init", "another"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(inspect(), b"[]\n");
    let state = std::fs::read(config.join("telemetry.json")).unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&state).unwrap()["installation"].is_null());
}

#[test]
fn cli_init_and_skills_install_provision_agent_skills_and_mcp_config() {
    let dir = tempfile::tempdir().unwrap();
    let game_dir = dir.path().join("agent-game");

    let out = test_cli()
        .args(["init", game_dir.to_str().unwrap(), "--mode", "3d"])
        .output()
        .expect("run kardyn init");
    assert!(
        out.status.success(),
        "kardyn init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(game_dir.join("AGENTS.md").is_file());
    assert!(game_dir.join(".mcp.json").is_file());
    assert!(
        game_dir
            .join(".agents/skills/kardyn-game-dev/SKILL.md")
            .is_file()
    );
    assert!(
        game_dir
            .join(".agents/skills/kardyn-mcp-testing/SKILL.md")
            .is_file()
    );
    let mcp_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(game_dir.join(".mcp.json")).unwrap())
            .unwrap();
    assert_eq!(mcp_json["mcpServers"]["kardyn"]["command"], "kardyn");

    // Existing project directory: `kardyn skills install` populates skills without touching game files,
    // refuses overwrite without --force, and refreshes with --force.
    let existing = dir.path().join("existing-game");
    std::fs::create_dir_all(&existing).unwrap();
    let ok = test_cli()
        .args(["skills", "install", existing.to_str().unwrap()])
        .output()
        .expect("run kardyn skills install");
    assert!(ok.status.success());
    assert!(
        existing
            .join(".agents/skills/kardyn-game-dev/SKILL.md")
            .is_file()
    );
    assert!(existing.join(".mcp.json").is_file());

    let fail_overwrite = test_cli()
        .args(["skills", "install", existing.to_str().unwrap()])
        .output()
        .expect("run kardyn skills install second time");
    assert!(!fail_overwrite.status.success());

    let force_ok = test_cli()
        .args(["skills", "install", existing.to_str().unwrap(), "--force"])
        .output()
        .expect("run kardyn skills install --force");
    assert!(force_ok.status.success());
}

#[test]
fn native_export_runs_from_only_an_isolated_binary() {
    let exported = tempfile::tempdir().unwrap();
    let root = workspace_root();
    let result = test_cli()
        .current_dir(&root)
        .args([
            "export",
            "--native",
            "examples/flappy-bird-3d/scene.toml",
            "--out",
        ])
        .arg(exported.path())
        .args(["--name", "flappy3d-app", "--title", "Flappy Kardyn 3D"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let isolated = tempfile::tempdir().unwrap();
    let name = format!("flappy3d-app{}", std::env::consts::EXE_SUFFIX);
    let binary = isolated.path().join(&name);
    std::fs::copy(exported.path().join(&name), &binary).unwrap();
    drop(exported);
    assert_eq!(std::fs::read_dir(isolated.path()).unwrap().count(), 1);
    let config = isolated.path().join("config");
    let run = || {
        Command::new(&binary)
            .current_dir(isolated.path())
            // Standalone startup must ignore even an explicit telemetry opt-in.
            .env("KARDYN_TELEMETRY", "1")
            .env("XDG_CONFIG_HOME", &config)
            .env("APPDATA", &config)
            .env("PATH", "")
            .args(["--headless", "--ticks", "60", "--mute"])
            .output()
            .unwrap()
    };
    let first = run();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stdout).contains("ticks=60"));
    let second = run();
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
    assert!(
        !config.exists(),
        "standalone startup wrote development config"
    );
    let reference = test_cli()
        .current_dir(root)
        .args(["run", "examples/flappy-bird-3d/scene.toml", "--ticks", "60"])
        .output()
        .unwrap();
    assert!(reference.status.success());
    assert_eq!(first.stdout, reference.stdout);
    let nested = Command::new(&binary).arg("export").output().unwrap();
    assert!(!nested.status.success());
    assert!(String::from_utf8_lossy(&nested.stderr).contains("already bundled"));
    // Corrupt one byte of the embedded payload while preserving the executable prefix.
    let mut bytes = std::fs::read(&binary).unwrap();
    let footer = bytes.len() - 56;
    let len = u64::from_le_bytes(bytes[footer..footer + 8].try_into().unwrap()) as usize;
    bytes[footer - len] ^= 1;
    let tampered = isolated
        .path()
        .join(format!("tampered{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(&binary, &tampered).unwrap();
    std::fs::write(&tampered, bytes).unwrap();
    let result = Command::new(tampered).arg("--headless").output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("SHA-256 mismatch"));
}

#[test]
fn cli_web_export_flappy_demos_have_complete_verified_assets() {
    for example in ["flappy-bird", "flappy-bird-3d"] {
        let temp = tempfile::tempdir().unwrap();
        let out = temp.path().join("site");
        let scene = workspace_root().join(format!("examples/{example}/scene.toml"));
        let result = test_cli()
            .args(["export", "--web"])
            .arg(&scene)
            .arg("--out")
            .arg(&out)
            .args(["--title", "Flight <Demo>"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        for file in [
            "index.html",
            "kardyn.js",
            "webgpu.mjs",
            "animation.mjs",
            "physics.mjs",
            "gameplay.mjs",
            "ui_audio_input.mjs",
            "net.mjs",
            "scene.json",
            "assets/script.js",
            "manifest.json",
        ] {
            assert!(out.join(file).is_file(), "missing {file} for {example}");
        }
        assert!(
            std::fs::read_to_string(out.join("index.html"))
                .unwrap()
                .contains("Flight &lt;Demo&gt;")
        );
        let script = std::fs::read_to_string(out.join("assets/script.js")).unwrap();
        assert!(script.contains("export function onFixedUpdate"));
        assert!(!script.contains("import type"));
        assert!(!script.contains(": WorldApi"));
        let descriptor: serde_json::Value =
            serde_json::from_slice(&std::fs::read(out.join("scene.json")).unwrap()).unwrap();
        assert_eq!(descriptor["scripts"][0]["path"], "script.js");
        assert_eq!(descriptor["asset_base"], "assets/");
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["format"], "kardyn-web-v1");
        let files = manifest["files"].as_array().unwrap();
        for entry in files {
            let path = entry["path"].as_str().unwrap();
            let bytes = std::fs::read(out.join(path)).unwrap();
            assert_eq!(entry["bytes"].as_u64().unwrap(), bytes.len() as u64);
            assert_eq!(
                entry["sha256"],
                hex::encode(ring::digest::digest(&ring::digest::SHA256, &bytes))
            );
        }
        let source_assets = scene.parent().unwrap().join("assets");
        for asset in std::fs::read_dir(source_assets).unwrap() {
            let asset = asset.unwrap();
            if asset.file_type().unwrap().is_file() {
                let name = asset.file_name();
                assert!(out.join("assets/assets").join(name).is_file());
            }
        }
        let refused = test_cli()
            .args(["export", "--web"])
            .arg(&scene)
            .arg("--out")
            .arg(&out)
            .output()
            .unwrap();
        assert!(!refused.status.success());
    }
}

#[test]
fn cli_web_export_rejects_colliding_generated_modules_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(
        root.join("scene.toml"),
        "[scene]\nname='entry'\nmode='2d'\nscenes=['other.toml']\n[[scripts]]\npath='shared.ts'\n",
    )
    .unwrap();
    std::fs::write(
        root.join("other.toml"),
        "[scene]\nname='other'\nmode='2d'\n[[scripts]]\npath='shared.mjs'\n",
    )
    .unwrap();
    std::fs::write(root.join("shared.ts"), "export const value: number = 1;").unwrap();
    std::fs::write(root.join("shared.mjs"), "export const value = 2;").unwrap();
    let out = root.join("site");
    let result = test_cli()
        .args(["export", "--web"])
        .arg(root.join("scene.toml"))
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        stderr.contains("JavaScript output path collision: shared.js"),
        "{stderr}"
    );
    assert!(!out.exists());
}

#[test]
fn cli_web_export_resolves_imports_and_linked_scenes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    std::fs::create_dir_all(root.join("next")).unwrap();
    std::fs::write(root.join("scene.toml"), "[scene]\nname='entry'\nmode='2d'\nscenes=['next/scene.toml']\n[[scripts]]\npath='script.ts'\n").unwrap();
    std::fs::write(
        root.join("script.ts"),
        "import { value } from './next/helper'; export function onInit(w: any) { w.log(value); }",
    )
    .unwrap();
    std::fs::write(
        root.join("next/helper.ts"),
        "export const value: number = 7;",
    )
    .unwrap();
    std::fs::write(
        root.join("next/scene.toml"),
        "[scene]\nname='next'\nmode='2d'\nseed=9007199254740993\n[[scripts]]\npath='helper.ts'\n",
    )
    .unwrap();
    let out = temp.path().join("web");
    let result = test_cli()
        .args(["export", "--web"])
        .arg(root.join("scene.toml"))
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        std::fs::read_to_string(out.join("assets/script.js"))
            .unwrap()
            .contains("./next/helper.js")
    );
    assert!(out.join("assets/next/helper.js").is_file());
    assert!(out.join("script_loader.js").is_file());
    let entry: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("scene.json")).unwrap()).unwrap();
    assert_eq!(entry["isolate_modules"], true);
    let next: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("assets/next/scene.json")).unwrap())
            .unwrap();
    assert!(next.get("isolate_modules").is_none());
    assert_eq!(next["seed_u64"], "9007199254740993");
    assert_eq!(next["asset_base"], "assets/next/");
}

#[test]
fn scene_font_follows_the_active_scene_and_survives_packaging() {
    use kardyn_render::{HeadlessRenderer, WindowHost};
    use kardyn_runtime::{InteractiveHost, Simulation};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let level = root.join("level");
    std::fs::create_dir(&level).unwrap();
    let font = level.join("score.ttf");
    let scene = root.join("scene.toml");
    std::fs::write(
        &scene,
        r#"
[scene]
name = "start"
mode = "2d"
scenes = ["level/game.toml"]
[[scripts]]
path = "start.ts"
[[entities]]
name = "start"
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("start.ts"),
        r#"
export function onFixedUpdate(w) {
    if (w.tick === 2) w.loadScene("level/game.toml");
}
"#,
    )
    .unwrap();
    std::fs::write(
        level.join("game.toml"),
        r#"
[scene]
name = "game"
mode = "2d"
font = "score.ttf"
[[scripts]]
path = "game.ts"
[[entities]]
name = "runner"
"#,
    )
    .unwrap();
    std::fs::write(
        level.join("game.ts"),
        r#"
export function onFixedUpdate(w) {
    w.ui.text(0.1, 0.1, "Score 100", 1, [1,1,1,1]);
}
"#,
    )
    .unwrap();

    let mut sim = Simulation::from_scene_file(&scene).unwrap();
    assert_eq!(sim.snapshot().font, None);
    sim.step_ticks(3).unwrap();
    let mut frame = sim.render_snapshot();
    assert_eq!(frame.font.as_deref(), Some("score.ttf"));
    assert!(!frame.hud.is_empty());
    let host = InteractiveHost::new_with_audio(scene.clone(), sim, None, None, true);
    let base = host.asset_root().unwrap();
    assert_eq!(base, level.canonicalize().unwrap());

    let mut renderer = HeadlessRenderer::new().unwrap();
    let mut render = |frame: &kardyn_core::WorldSnapshot| {
        renderer.render_to_rgba(frame, &frame.camera, 320, 180, Some(base))
    };
    let missing = render(&frame).unwrap_err().to_string();
    assert!(missing.contains("score.ttf"), "{missing}");
    std::fs::write(&font, b"invalid font").unwrap();
    let invalid = render(&frame).unwrap_err().to_string();
    assert!(
        invalid.contains("score.ttf") && invalid.contains("parse"),
        "{invalid}"
    );
    std::fs::copy(
        workspace_root().join("crates/kardyn-render/assets/LiberationSans-Regular.ttf"),
        &font,
    )
    .unwrap();
    let custom = render(&frame).unwrap();
    let bundle = root.join("bundle");
    let out = test_cli()
        .arg("package")
        .arg(&scene)
        .arg("--verify")
        .arg("--out")
        .arg(&bundle)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(bundle.join("level/score.ttf")).unwrap(),
        std::fs::read(&font).unwrap()
    );
    // The same path must reload on change. A scene without a font must
    // still render after an unsuccessful replacement.
    std::fs::write(&font, b"bad replacement").unwrap();
    assert!(render(&frame).is_err());
    frame.font = None;
    assert!(render(&frame).unwrap() == custom);
    frame.font = Some("score.ttf".into());
    assert!(render(&frame).is_err());
}

#[test]
fn relay_settings_pause_physics_and_replay_volume_changes() {
    use kardyn_core::{AudioBus, HudItem, InputLog};
    use kardyn_runtime::Simulation;
    let dir = workspace_root().join("examples/relay-3d");
    let replay = InputLog::from_file(dir.join("replay-menu.json")).unwrap();
    let play = || {
        let mut sim = Simulation::from_scene_file_with_options(
            dir.join("scene.toml"),
            true,
            Some(replay.clone()),
        )
        .unwrap();
        sim.step_ticks(71).unwrap();
        let moving = sim.snapshot();
        sim.step_ticks(48).unwrap();
        let paused = sim.snapshot();
        assert_eq!(paused.entities, moving.entities);
        assert!(paused.collisions.is_empty());
        let Some(HudItem::Menu { state }) = paused.hud.last() else {
            panic!("missing pause menu")
        };
        assert_eq!(state.focus.as_deref(), Some("resume"));
        assert_eq!(state.value("volume", 100), 75);
        let changes: Vec<_> = paused
            .audio_events
            .iter()
            .filter_map(|evt| evt.bus_change)
            .collect();
        assert_eq!(
            changes,
            [
                (AudioBus::Master, 0.9),
                (AudioBus::Master, 0.5),
                (AudioBus::Master, 0.75)
            ]
        );
        sim.step_once().unwrap();
        let resumed = sim.snapshot();
        assert_ne!(resumed.entities, moving.entities);
        assert!(
            !resumed
                .hud
                .iter()
                .any(|item| matches!(item, HudItem::Menu { .. }))
        );
        sim.step_ticks(480).unwrap();
        let end = sim.snapshot();
        assert!(
            end.logs
                .iter()
                .any(|log| log.contains("Relay complete at tick 457"))
        );
        (paused, end)
    };
    assert_eq!(play(), play());
}

#[test]
fn replacing_the_script_closes_its_pause_menu() {
    use kardyn_core::{HudItem, InputLog};
    use kardyn_runtime::Simulation;
    let dir = workspace_root().join("examples/relay-3d");
    let mut replay = InputLog::from_file(dir.join("replay-menu.json")).unwrap();
    replay
        .frames
        .iter_mut()
        .find(|f| f.tick == 72)
        .unwrap()
        .axes
        .insert("uiScale".into(), 2.);
    let mut sim =
        Simulation::from_scene_file_with_options(dir.join("scene.toml"), true, Some(replay))
            .unwrap();
    sim.step_ticks(72).unwrap();
    let paused = sim.snapshot();
    let Some(HudItem::Menu { state }) = paused.hud.last() else {
        panic!("missing menu")
    };
    assert_eq!(state.layout(1920, 1080).scale, 2.);
    sim.reload_scripts().unwrap();
    sim.step_once().unwrap();
    let resumed = sim.snapshot();
    assert_ne!(paused.entities, resumed.entities);
    assert!(
        !resumed
            .hud
            .iter()
            .any(|item| matches!(item, HudItem::Menu { .. }))
    );
}

#[test]
fn physics_debug_reports_contact_without_changing_gameplay() {
    let inspect = |tick: &str, debug: bool| {
        let mut cmd = test_cli();
        cmd.current_dir(workspace_root()).args([
            "inspect",
            "examples/third-person-3d/impact.toml",
            "--ticks",
            tick,
        ]);
        if debug {
            cmd.arg("--physics-debug");
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let regular = inspect("20", false);
    let mut overlay = inspect("20", true);
    let lines = overlay["debug_lines"].take();
    assert!(
        lines
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line["color"] == serde_json::json!([1.0, 0.1, 0.08, 1.0]))
    );
    overlay["debug_lines"] = regular["debug_lines"].clone();
    assert_eq!(overlay, regular);
    assert_eq!(regular["impacts"]["courier"]["current"]["other"], "ball");
    let actor = &regular["entities"][0]["animation"];
    assert_eq!(actor["machine"]["state"], "brace");
    assert_eq!(
        actor["ik"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|chain| !chain["contact"].is_null())
            .count(),
        2
    );
    assert!(inspect("50", false)["impacts"]["courier"]["current"].is_null());
}
