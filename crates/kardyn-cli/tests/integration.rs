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
        (
            "examples/platformer-2d/scene.toml",
            Some("examples/platformer-2d/replay.json"),
        ),
    ];

    for (scene, replay) in cases {
        let mut cmd = Command::new(kardyn_bin());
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
fn cli_inspect_capture_profile_and_audio_wav() {
    let root = workspace_root();
    let inspect = Command::new(kardyn_bin())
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
    let capture = Command::new(kardyn_bin())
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

    let prof = Command::new(kardyn_bin())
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
    let audio_run = Command::new(kardyn_bin())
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

        let init_out = Command::new(kardyn_bin())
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

        let test_out = Command::new(kardyn_bin())
            .args(["test", "--headless", dir.join("scene.toml").to_str().unwrap()])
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
fn cli_mcp_stdio_handles_all_seven_tools() {
    let root = workspace_root();
    let out_png = std::env::temp_dir().join("kardyn_it_mcp_full.png");
    let _ = std::fs::remove_file(&out_png);

    let mut child = Command::new(kardyn_bin())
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
    assert_eq!(lines.len(), 9);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "kardyn");
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 7);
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
    assert_eq!(diff_json["diff_count"], 0);

    // Verify raycast hit tilemap ground.
    let ray_text = lines[5]["result"]["content"][0]["text"].as_str().unwrap();
    let ray_json: serde_json::Value = serde_json::from_str(ray_text).unwrap();
    assert!(ray_json["hit"].is_object());

    let bytes = std::fs::read(&out_png).expect("read mcp captured png");
    assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");
    let _ = std::fs::remove_file(&out_png);
}
