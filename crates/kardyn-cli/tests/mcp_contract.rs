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
