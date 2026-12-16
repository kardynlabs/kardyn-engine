//! Stdio JSON-RPC 2.0 MCP server exposing inspect, step, capture, mutate, raycast, profile, and determinism_diff.

use crate::sim::Simulation;
use anyhow::Result;
use kardyn_core::InputLog;
use kardyn_render::HeadlessRenderer;
use kardyn_script::SpawnEntitySpec;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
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
                    "tools": tool_definitions()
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

fn tool_definitions() -> Value {
    json!([
        {
            "name": "inspect",
            "description": "Inspect structured state of a Kardyn scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 0 }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "step",
            "description": "Advance a Kardyn scene simulation by N deterministic fixed ticks with optional input injection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 1, "default": 1 },
                    "reset": { "type": "boolean", "default": false },
                    "keys_down": { "type": "array", "items": { "type": "string" } },
                    "axes": { "type": "object" }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "capture",
            "description": "Render the active or stepped scene offscreen to a PNG file via wgpu.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "out": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 0 },
                    "width": { "type": "integer", "default": 800 },
                    "height": { "type": "integer", "default": 600 }
                },
                "required": ["scene", "out"]
            }
        },
        {
            "name": "mutate",
            "description": "Mutate an active scene session (set_position, set_velocity, apply_impulse, spawn_entity, despawn_entity, reload_scripts).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "op": {
                        "type": "string",
                        "enum": ["set_position", "set_velocity", "apply_impulse", "spawn_entity", "despawn_entity", "reload_scripts"]
                    },
                    "entity": { "type": "string" },
                    "value": { "type": "array", "items": { "type": "number" } },
                    "spec": { "type": "object" }
                },
                "required": ["scene", "op"]
            }
        },
        {
            "name": "raycast",
            "description": "Cast a physics ray into the active scene and return the closest hit.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "origin": { "type": "array", "items": { "type": "number" } },
                    "direction": { "type": "array", "items": { "type": "number" } },
                    "max_distance": { "type": "number", "default": 50.0 }
                },
                "required": ["scene", "origin", "direction"]
            }
        },
        {
            "name": "profile",
            "description": "Run N ticks and return per-subsystem timing breakdown (script ms, physics ms, ticks/sec).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 1, "default": 120 }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "determinism_diff",
            "description": "Run two independent passes of a scene for N ticks and verify bit-identical determinism.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 1 },
                    "replay": { "type": "string" }
                },
                "required": ["scene"]
            }
        }
    ])
}

fn parse_vec3(val: Option<&Value>, field: &str) -> Result<[f32; 3]> {
    let arr = val
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("missing array argument '{field}'"))?;
    if arr.len() < 2 {
        anyhow::bail!("'{field}' must have at least 2 numbers");
    }
    let x = arr[0].as_f64().unwrap_or(0.0) as f32;
    let y = arr[1].as_f64().unwrap_or(0.0) as f32;
    let z = arr.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    Ok([x, y, z])
}

fn ensure_session<'a>(
    sessions: &'a mut HashMap<String, Simulation>,
    scene_path: &str,
) -> Result<&'a mut Simulation> {
    if !sessions.contains_key(scene_path) {
        let sim = Simulation::from_scene_file(scene_path)?;
        sessions.insert(scene_path.to_string(), sim);
    }
    Ok(sessions.get_mut(scene_path).unwrap())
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
            if !sessions.contains_key(scene_path) || ticks.is_some() {
                let mut sim = Simulation::from_scene_file(scene_path)?;
                if let Some(t) = ticks {
                    sim.step_ticks(t)?;
                }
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
            let has_input = args.get("keys_down").is_some() || args.get("axes").is_some();
            if has_input {
                let keys: BTreeSet<String> = args
                    .get("keys_down")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let axes: BTreeMap<String, f32> = args
                    .get("axes")
                    .and_then(|v| v.as_object())
                    .map(|map| {
                        map.iter()
                            .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n as f32)))
                            .collect()
                    })
                    .unwrap_or_default();
                for _ in 0..ticks {
                    sim.step_once_with_input(keys.clone(), axes.clone())?;
                }
            } else {
                sim.step_ticks(ticks)?;
            }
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
            let asset_root = sim.base_dir().to_path_buf();

            if renderer.is_none() {
                *renderer = Some(HeadlessRenderer::new()?);
            }
            renderer.as_mut().unwrap().render_to_png(
                &snap,
                &cam,
                width,
                height,
                Some(&asset_root),
                out_path,
            )?;

            Ok(json!({
                "path": out_path,
                "width": width,
                "height": height,
                "tick": snap.tick,
                "entities": snap.entities.len()
            }))
        }
        "mutate" => {
            let op = args
                .get("op")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing required string argument 'op'"))?;
            let sim = ensure_session(sessions, scene_path)?;
            let applied = match op {
                "set_position" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    let v = parse_vec3(args.get("value"), "value")?;
                    sim.set_position(ent, v)
                }
                "set_velocity" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    let v = parse_vec3(args.get("value"), "value")?;
                    sim.set_velocity(ent, v)
                }
                "apply_impulse" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    let v = parse_vec3(args.get("value"), "value")?;
                    sim.apply_impulse(ent, v)
                }
                "spawn_entity" => {
                    let spec_val = args
                        .get("spec")
                        .ok_or_else(|| anyhow::anyhow!("missing 'spec' object"))?;
                    let spec: SpawnEntitySpec = serde_json::from_value(spec_val.clone())?;
                    sim.spawn_entity(spec)
                }
                "despawn_entity" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    sim.despawn_entity(ent)
                }
                "reload_scripts" => {
                    sim.reload_scripts()?;
                    true
                }
                other => anyhow::bail!("unknown mutate op: {other}"),
            };
            Ok(json!({
                "ok": applied,
                "op": op,
                "tick": sim.snapshot().tick,
                "entities": sim.snapshot().entities.len()
            }))
        }
        "raycast" => {
            let sim = ensure_session(sessions, scene_path)?;
            let origin = parse_vec3(args.get("origin"), "origin")?;
            let dir = parse_vec3(args.get("direction"), "direction")?;
            let max_dist = args
                .get("max_distance")
                .and_then(|v| v.as_f64())
                .unwrap_or(50.0) as f32;
            let hit = sim.raycast(origin, dir, max_dist);
            Ok(json!({ "hit": hit }))
        }
        "profile" => {
            let ticks = args.get("ticks").and_then(|v| v.as_u64()).unwrap_or(120);
            let mut sim = Simulation::from_scene_file(scene_path)?;
            let stats = sim.profile_ticks(ticks)?;
            Ok(serde_json::to_value(stats)?)
        }
        "determinism_diff" => {
            let replay = args
                .get("replay")
                .and_then(|v| v.as_str())
                .map(InputLog::from_file)
                .transpose()?;
            let mut sim_a = Simulation::from_scene_file(scene_path)?;
            let mut sim_b = Simulation::from_scene_file(scene_path)?;
            if let Some(log) = replay {
                sim_a = sim_a.with_replay(log.clone());
                sim_b = sim_b.with_replay(log);
            }
            let ticks = args
                .get("ticks")
                .and_then(|v| v.as_u64())
                .unwrap_or_else(|| sim_a.default_ticks());
            sim_a.step_ticks(ticks)?;
            sim_b.step_ticks(ticks)?;
            let snap_a = sim_a.snapshot();
            let snap_b = sim_b.snapshot();

            let mut diffs = Vec::new();
            if snap_a.entities.len() != snap_b.entities.len() {
                diffs.push(json!({
                    "field": "entity_count",
                    "run_a": snap_a.entities.len(),
                    "run_b": snap_b.entities.len()
                }));
            } else {
                for (ea, eb) in snap_a.entities.iter().zip(snap_b.entities.iter()) {
                    if ea != eb {
                        diffs.push(json!({
                            "entity": ea.name,
                            "pos_a": ea.position,
                            "pos_b": eb.position,
                            "vel_a": ea.linear_velocity,
                            "vel_b": eb.linear_velocity
                        }));
                    }
                }
            }
            if snap_a.logs != snap_b.logs {
                diffs.push(json!({ "field": "logs", "mismatch": true }));
            }
            if snap_a.audio_events != snap_b.audio_events {
                diffs.push(json!({ "field": "audio_events", "mismatch": true }));
            }

            Ok(json!({
                "deterministic": diffs.is_empty(),
                "scene": snap_a.scene_name,
                "ticks": ticks,
                "diff_count": diffs.len(),
                "diffs": diffs
            }))
        }
        other => anyhow::bail!("unknown tool: {other}"),
    }
}
