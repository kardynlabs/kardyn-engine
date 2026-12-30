//! Public MCP behavior observed through a real stdio client.
use serde_json::{Value, json};
use std::io::{Seek, Write};
use std::path::Path;
use std::process::Command;

fn cli(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kardyn"));
    cmd.current_dir(dir).env("KARDYN_TELEMETRY", "0");
    cmd
}

fn session(dir: &Path, requests: &[Value]) -> Vec<Value> {
    let mut stream = tempfile::tempfile().unwrap();
    for request in requests {
        writeln!(stream, "{request}").unwrap();
    }
    stream.rewind().unwrap();
    let output = cli(dir).arg("mcp").stdin(stream).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let response: Value = serde_json::from_str(line).unwrap();
            assert_eq!(response["jsonrpc"], "2.0");
            response
        })
        .collect()
}

fn payload(response: &Value) -> Value {
    let result = &response["result"];
    assert_ne!(result["isError"], true, "{response}");
    assert_eq!(result["content"][0]["type"], "text");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn handshake_and_tool_inputs_match_the_reviewed_contract() {
    let dir = tempfile::tempdir().unwrap();
    let replies = session(
        dir.path(),
        &[
            json!({
                "jsonrpc":"2.0", "id":"init", "method":"initialize",
                "params": {
                    "protocolVersion":"2024-11-05",
                    "capabilities":{},
                    "clientInfo":{"name":"test","version":"1"}
                }
            }),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":0,"method":"tools/list"}),
        ],
    );
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["id"], "init");
    let handshake = &replies[0]["result"];
    assert_eq!(handshake["serverInfo"]["name"], "kardyn");
    assert_eq!(
        handshake["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(handshake["protocolVersion"], "2024-11-05");
    assert!(handshake["capabilities"]["tools"].is_object());
    assert_eq!(replies[1]["id"], 0);
    let mut expected: serde_json::Map<String, Value> =
        serde_json::from_str(include_str!("contracts/mcp.json")).unwrap();
    for tool in replies[1]["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let schema = expected
            .remove(name)
            .unwrap_or_else(|| panic!("unexpected or duplicate tool {name}"));
        assert_eq!(tool["inputSchema"], schema, "review {name} input changes");
    }
    assert!(expected.is_empty(), "missing tools: {:?}", expected.keys());
}

#[test]
fn rejected_requests_preserve_a_new_projects_replay() {
    let dir = tempfile::tempdir().unwrap();
    let init = cli(dir.path())
        .args(["init", "game", "--template", "signal-drift"])
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let game = dir.path().join("game");
    let call = |id: u64, name: &str, mut args: Value| {
        args["scene"] = json!("scene.toml");
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
    };
    let step = call(10, "step", json!({"compact":true}));
    let params = &step["params"];
    let replies = session(
        &game,
        &[
            call(
                1,
                "step",
                json!({"compact":true,"ticks":12,"replay":"replay.json"}),
            ),
            json!({"jsonrpc":"1.0","id":2,"method":"tools/call","params":params}),
            json!({"id":3,"method":"tools/call","params":params}),
            json!({"jsonrpc":"2.0","id":false,"method":"tools/call","params":params}),
            json!({"jsonrpc":"2.0","id":null,"method":"tools/call","params":params}),
            json!(["2.0", 6, "tools/call", params]),
            call(7, "step", json!({"reset":true,"axes":{"move":"left"}})),
            call(
                8,
                "determinism_diff",
                json!({"ticks":13,"replay":"replay.json"}),
            ),
            call(9, "inspect", json!({"compact":true})),
            step,
        ],
    );
    assert_eq!(replies.len(), 10);
    let before = payload(&replies[0]);
    assert_eq!(before["tick"], 12);
    for reply in &replies[1..6] {
        assert_eq!(reply["error"]["code"], -32600, "{reply}");
        assert!(reply["id"].is_null());
        assert!(reply.get("result").is_none());
    }
    assert_eq!(replies[6]["result"]["isError"], true);
    let diff = payload(&replies[7]);
    assert_eq!(diff["deterministic"], true);
    assert_eq!(diff["ticks_checked"], 13);
    assert_eq!(payload(&replies[8]), before);

    let expected = cli(&game)
        .args([
            "inspect",
            "scene.toml",
            "--ticks",
            "13",
            "--replay",
            "replay.json",
            "--compact",
        ])
        .output()
        .unwrap();
    assert!(expected.status.success(), "{expected:?}");
    assert_eq!(
        payload(&replies[9]),
        serde_json::from_slice::<Value>(&expected.stdout).unwrap()
    );
}

#[test]
fn order_check_preserves_sessions_and_exposes_masked_writes_and_rejected_swings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "scene.toml",
        r#"
[scene]
name="conflict"
mode="2d"
seed=7
[[scripts]]
path="post.ts"
[[scripts]]
path="a.ts"
[[scripts]]
path="b.ts"
[[entities]]
name="hero"
health=10
"#,
    );
    write(
        "post.ts",
        r#"export function onAfterFixedUpdate(w){w.state.set("answer", "masked"); w.state.set("phase", 2);}"#,
    );
    write(
        "a.ts",
        r#"export function onFixedUpdate(w) {
        w.state.set("answer", "private-a"); w.state.set("answer", "again");
        w.state.set("phase", 1);
        w.state.set("solo", 1); w.state.set("solo", 2);
        w.startMelee("hero",{hitbox:{range:2,halfAngleDeg:180},damage:1});
    }"#,
    );
    write(
        "b.ts",
        r#"export function onFixedUpdate(w) {
        w.state.set("answer", "private-b");
        w.startMelee("hero",{hitbox:{range:2,halfAngleDeg:180},damage:1});
    }"#,
    );
    let args = |id, name, ticks| {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
        "params":{"name":name,"arguments":{"scene":"scene.toml","ticks":ticks}}})
    };
    let replies = session(
        dir,
        &[
            args(1, "step", 5),
            args(2, "order_check", 1),
            args(3, "order_check", 0),
            args(4, "order_check", 100001),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"inspect","arguments":{"scene":"scene.toml"}}}),
            args(6, "order_check", 50),
        ],
    );
    assert_eq!(payload(&replies[0]), payload(&replies[4]));
    for i in [2, 3] {
        assert_eq!(replies[i]["result"]["isError"], true);
    }
    let bounded = payload(&replies[5]);
    assert_eq!(bounded["truncated"], true);
    assert_eq!(bounded["conflicts"].as_array().unwrap().len(), 128);
    let output = cli(dir)
        .args(["order-check", "scene.toml", "--ticks", "1"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report, payload(&replies[1]));
    assert!(!report.to_string().contains("private-"));
    assert_eq!(report["truncated"], false);
    let rows = report["conflicts"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let calls = |key: &str| rows.iter().find(|r| r["key"] == key).unwrap()["calls"].clone();
    assert_eq!(calls("hero")[0]["accepted"], true);
    assert_eq!(calls("hero")[1]["accepted"], false);
    assert_eq!(calls("answer")[0]["script_index"], 1);
    assert_eq!(calls("answer")[1]["script"], "b.ts");
    assert_eq!(calls("phase")[1]["hook"], "onAfterFixedUpdate");
    assert_eq!(calls("phase")[1]["script"], "post.ts");
}

#[test]
fn order_check_attributes_collisions_to_the_source_before_scene_replacement() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "scene.toml",
        r#"
[scene]
name="arena"
mode="2d"
seed=7
fixed_dt=0.016666668
gravity=[0,0,0]
scenes=["next.toml"]
[[scripts]]
path="impact.ts"
[[scripts]]
path="move.ts"
[[entities]]
name="ball"
body={body_type="dynamic"}
collider={shape="circle",radius=1.0}
[[entities]]
name="wall"
transform={position=[0.0,1.5,0.0]}
body={body_type="static"}
collider={shape="circle",radius=1.0}
"#,
    );
    write(
        "impact.ts",
        r#"export function onCollision(w){ w.state.set("outcome",2); }"#,
    );
    write(
        "move.ts",
        r#"export function onFixedUpdate(w) {
        if(w.input.wasKeyPressed("Space")) {
            w.state.set("outcome",1);
            w.assert(w.loadScene("next.toml"), "transition failed");
        }
    }"#,
    );
    write(
        "next.toml",
        r#"
[scene]
name="finish"
mode="2d"
[[scripts]]
path="first.ts"
[[scripts]]
path="last.ts"
"#,
    );
    for script in ["first.ts", "last.ts"] {
        write(
            script,
            r#"export function onFixedUpdate(w){w.state.set("done",true);}"#,
        );
    }
    write(
        "input.json",
        r#"{"scene":"arena","seed":7,"fixed_dt":0.016666668,"frames":[{"tick":1,"keys_down":["Space"],"axes":{}}]}"#,
    );
    let output = cli(dir)
        .args([
            "order-check",
            "scene.toml",
            "--ticks",
            "2",
            "--replay",
            "input.json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = report["conflicts"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["scene"], "arena");
    assert_eq!(rows[0]["tick"], 1);
    assert_eq!(rows[0]["calls"][0]["script"], "move.ts");
    assert_eq!(rows[0]["calls"][1]["script"], "impact.ts");
    assert_eq!(rows[0]["calls"][1]["hook"], "onCollision");
    assert_eq!(rows[1]["scene"], "finish");
    assert_eq!(rows[1]["tick"], 2);
    assert_eq!(rows[1]["calls"][0]["script"], "first.ts");
}
