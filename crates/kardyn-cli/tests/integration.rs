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
fn cli_headless_test_examples_pass() {
    let root = workspace_root();
    for scene in [
        "examples/bounce-2d/scene.toml",
        "examples/stack-3d/scene.toml",
    ] {
        let out = Command::new(kardyn_bin())
            .current_dir(&root)
            .args(["test", "--headless", scene])
            .output()
            .expect("run kardyn test");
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
fn cli_inspect_and_capture_work() {
    let root = workspace_root();
    let inspect = Command::new(kardyn_bin())
        .current_dir(&root)
        .args(["inspect", "examples/stack-3d/scene.toml", "--ticks", "30"])
        .output()
        .expect("run kardyn inspect");
    assert!(inspect.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&inspect.stdout).expect("valid inspect json");
    assert_eq!(json["scene_name"], "stack-3d");
    assert_eq!(json["tick"], 30);
    assert_eq!(json["entities"].as_array().unwrap().len(), 6);

    let out_png = std::env::temp_dir().join("kardyn_it_capture_3d.png");
    let _ = std::fs::remove_file(&out_png);
    let capture = Command::new(kardyn_bin())
        .current_dir(&root)
        .args([
            "capture",
            "examples/stack-3d/scene.toml",
            "--ticks",
            "45",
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
}

#[test]
fn cli_mcp_stdio_handles_inspect_step_capture() {
    let root = workspace_root();
    let out_png = std::env::temp_dir().join("kardyn_it_mcp.png");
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
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"step","arguments":{"scene":"examples/bounce-2d/scene.toml","ticks":20}}}),
            serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"examples/bounce-2d/scene.toml"}}}),
            serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"capture","arguments":{"scene":"examples/bounce-2d/scene.toml","out":out_png.to_str().unwrap(),"width":320,"height":240}}}),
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
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "kardyn");
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 3);
    assert!(lines[2]["result"].get("isError").is_none());
    assert!(lines[3]["result"].get("isError").is_none());
    assert!(lines[4]["result"].get("isError").is_none());

    let bytes = std::fs::read(&out_png).expect("read mcp captured png");
    assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");
    let _ = std::fs::remove_file(&out_png);
}
