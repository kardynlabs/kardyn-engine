//! Minimal stdio JSON-RPC 2.0 MCP server exposing `inspect`, `step`, and `capture`.

use crate::sim::Simulation;
use anyhow::Result;
use kardyn_render::HeadlessRenderer;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

pub fn run_mcp_stdio() -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    let mut sessions: HashMap<String, Simulation> = HashMap::new();
    let mut renderer: Option<HeadlessRenderer> = None;

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: format!("parse error: {e}"),
                    }),
                };
                serde_json::to_writer(&mut out, &resp)?;
                writeln!(&mut out)?;
                out.flush()?;
                continue;
            }
        };

        // Notifications have no id and require no reply.
        let Some(id) = req.id else {
            continue;
        };

        let response = match req.method.as_str() {
            "initialize" => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "kardyn",
                        "version": kardyn_core::VERSION
                    }
                })),
                error: None,
            },
            "ping" => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({})),
                error: None,
            },
            "tools/list" => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({
                    "tools": [
                        {
                            "name": "inspect",
                            "description": "Inspect structured state of a Kardyn scene (optionally stepping to a tick count).",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "scene": { "type": "string", "description": "Path to scene.toml or scene.json" },
                                    "ticks": { "type": "integer", "minimum": 0, "description": "Optional ticks to step from fresh state if session not yet active" }
                                },
                                "required": ["scene"]
                            }
                        },
                        {
                            "name": "step",
                            "description": "Advance a Kardyn scene simulation by N deterministic fixed ticks.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "scene": { "type": "string", "description": "Path to scene.toml or scene.json" },
                                    "ticks": { "type": "integer", "minimum": 1, "default": 1 },
                                    "reset": { "type": "boolean", "default": false }
                                },
                                "required": ["scene"]
                            }
                        },
                        {
                            "name": "capture",
                            "description": "Render the current (or stepped) scene state offscreen to a PNG file.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "scene": { "type": "string", "description": "Path to scene.toml or scene.json" },
                                    "out": { "type": "string", "description": "Output PNG file path" },
                                    "ticks": { "type": "integer", "minimum": 0 },
                                    "width": { "type": "integer", "default": 800 },
                                    "height": { "type": "integer", "default": 600 }
                                },
                                "required": ["scene", "out"]
                            }
                        }
                    ]
                })),
                error: None,
            },
            "tools/call" => {
                let name = req.params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = req
                    .params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match handle_tool_call(name, &args, &mut sessions, &mut renderer) {
                    Ok(payload) => JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: Some(json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": serde_json::to_string_pretty(&payload)?
                                }
                            ]
                        })),
                        error: None,
                    },
                    Err(e) => JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: Some(json!({
                            "isError": true,
                            "content": [
                                {
                                    "type": "text",
                                    "text": e.to_string()
                                }
                            ]
                        })),
                        error: None,
                    },
                }
            }
            other => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32601,
                    message: format!("method not found: {other}"),
                }),
            },
        };

        serde_json::to_writer(&mut out, &response)?;
        writeln!(&mut out)?;
        out.flush()?;
    }

    Ok(())
}

fn handle_tool_call(
    name: &str,
    args: &Value,
    sessions: &mut HashMap<String, Simulation>,
    renderer: &mut Option<HeadlessRenderer>,
) -> Result<Value> {
    let scene_path = args
        .get("scene")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing required string argument 'scene'"))?;

    match name {
        "inspect" => {
            let ticks = args.get("ticks").and_then(|v| v.as_u64());
            if !sessions.contains_key(scene_path) {
                let mut sim = Simulation::from_scene_file(scene_path)?;
                if let Some(t) = ticks {
                    sim.step_ticks(t)?;
                }
                sessions.insert(scene_path.to_string(), sim);
            } else if let Some(t) = ticks {
                // Fresh inspect when ticks is explicitly requested.
                let mut sim = Simulation::from_scene_file(scene_path)?;
                sim.step_ticks(t)?;
                sessions.insert(scene_path.to_string(), sim);
            }
            let snap = sessions[scene_path].snapshot();
            Ok(serde_json::to_value(snap)?)
        }
        "step" => {
            let ticks = args.get("ticks").and_then(|v| v.as_u64()).unwrap_or(1);
            let reset = args.get("reset").and_then(|v| v.as_bool()).unwrap_or(false);
            if reset || !sessions.contains_key(scene_path) {
                let sim = Simulation::from_scene_file(scene_path)?;
                sessions.insert(scene_path.to_string(), sim);
            }
            let sim = sessions.get_mut(scene_path).unwrap();
            sim.step_ticks(ticks)?;
            Ok(serde_json::to_value(sim.snapshot())?)
        }
        "capture" => {
            let out_path = args
                .get("out")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing required string argument 'out'"))?;
            let width = args.get("width").and_then(|v| v.as_u64()).unwrap_or(800) as u32;
            let height = args.get("height").and_then(|v| v.as_u64()).unwrap_or(600) as u32;
            let ticks = args.get("ticks").and_then(|v| v.as_u64());

            if !sessions.contains_key(scene_path) || ticks.is_some() {
                let mut sim = Simulation::from_scene_file(scene_path)?;
                if let Some(t) = ticks {
                    sim.step_ticks(t)?;
                }
                sessions.insert(scene_path.to_string(), sim);
            }
            let sim = &sessions[scene_path];
            let snap = sim.snapshot();
            let cam = sim.camera();

            if renderer.is_none() {
                *renderer = Some(HeadlessRenderer::new()?);
            }
            renderer
                .as_ref()
                .unwrap()
                .render_to_png(&snap, &cam, width, height, out_path)?;

            Ok(json!({
                "path": out_path,
                "width": width,
                "height": height,
                "tick": snap.tick,
                "entities": snap.entities.len()
            }))
        }
        other => anyhow::bail!("unknown tool: {other}"),
    }
}
