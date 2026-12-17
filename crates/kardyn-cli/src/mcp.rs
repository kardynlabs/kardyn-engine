//! Stdio JSON-RPC 2.0 MCP server exposing inspect, step, capture, mutate, raycast, profile, and determinism_diff.

use anyhow::Result;
use kardyn_core::{InputLog, Scene};
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::{Simulation, SimulationConfig};
use kardyn_script::SpawnEntitySpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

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

    let mut sessions: HashMap<String, McpSession> = HashMap::new();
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
                let name = req
                    .params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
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
            "description": "Non-destructively inspect the active session state of a Kardyn scene (or create/step a fresh ephemeral view when reset=true or ticks is supplied without altering an existing session).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 0 },
                    "reset": { "type": "boolean", "default": false }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "step",
            "description": "Advance a Kardyn scene session by N deterministic fixed ticks with optional input injection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 1, "default": 1 },
                    "reset": { "type": "boolean", "default": false },
                    "replay": { "type": "string" },
                    "keys_down": { "type": "array", "items": { "type": "string" } },
                    "axes": { "type": "object" }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "capture",
            "description": "Render the active session (or an ephemeral stepped view when ticks is supplied) offscreen to a PNG file via wgpu.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "out": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 0 },
                    "reset": { "type": "boolean", "default": false },
                    "width": { "type": "integer", "default": 800 },
                    "height": { "type": "integer", "default": 600 }
                },
                "required": ["scene", "out"]
            }
        },
        {
            "name": "mutate",
            "description": "Mutate an active scene session (set_position, set_velocity, apply_impulse, spawn_entity, despawn_entity, reload_scripts). Reports errors explicitly on missing or immovable entities.",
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
            "description": "Run N ticks on an isolated session and return per-subsystem timing breakdown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 1, "default": 120 },
                    "replay": { "type": "string" }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "determinism_diff",
            "description": "Run two independent passes of a scene for N ticks, checking bit-exact parity at every tick and reporting the first divergence.",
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
    if arr.len() < 2 || arr.len() > 3 {
        anyhow::bail!("'{field}' must have 2 or 3 numbers");
    }
    let x = arr[0]
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| anyhow::anyhow!("'{field}[0]' must be a finite number"))? as f32;
    let y = arr[1]
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| anyhow::anyhow!("'{field}[1]' must be a finite number"))? as f32;
    let z = if let Some(v) = arr.get(2) {
        v.as_f64()
            .filter(|n| n.is_finite())
            .ok_or_else(|| anyhow::anyhow!("'{field}[2]' must be a finite number"))? as f32
    } else {
        0.0
    };
    Ok([x, y, z])
}

#[derive(Clone)]
enum SessionOp {
    StepTicks(u64),
    StepWithInput {
        ticks: u64,
        keys: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
    },
    SetPosition {
        entity: String,
        pos: [f32; 3],
    },
    SetVelocity {
        entity: String,
        vel: [f32; 3],
    },
    ApplyImpulse {
        entity: String,
        impulse: [f32; 3],
    },
    SpawnEntity(SpawnEntitySpec),
    DespawnEntity(String),
    ReloadScripts(BTreeMap<PathBuf, String>),
}

struct McpSession {
    initial_scene: Scene,
    base_dir: PathBuf,
    replay: Option<InputLog>,
    initial_sources: BTreeMap<PathBuf, String>,
    sim: Simulation,
    ops: Vec<SessionOp>,
}

impl McpSession {
    fn new(scene_path: &str, replay: Option<InputLog>) -> Result<Self> {
        let sim = Simulation::from_scene_file_with_options(scene_path, false, replay.clone())?;
        let initial_scene = sim.scene_clone();
        let base_dir = sim.base_dir().to_path_buf();
        let initial_sources = sim.loaded_script_sources();
        Ok(Self {
            initial_scene,
            base_dir,
            replay,
            initial_sources,
            sim,
            ops: Vec::new(),
        })
    }

    fn apply_op(sim: &mut Simulation, op: &SessionOp) -> Result<()> {
        match op {
            SessionOp::StepTicks(ticks) => {
                sim.step_ticks(*ticks)?;
            }
            SessionOp::StepWithInput { ticks, keys, axes } => {
                for _ in 0..*ticks {
                    sim.step_once_with_input(keys.clone(), axes.clone())?;
                }
            }
            SessionOp::SetPosition { entity, pos } => {
                sim.set_position(entity, *pos)?;
            }
            SessionOp::SetVelocity { entity, vel } => {
                sim.set_velocity(entity, *vel)?;
            }
            SessionOp::ApplyImpulse { entity, impulse } => {
                sim.apply_impulse(entity, *impulse)?;
            }
            SessionOp::SpawnEntity(spec) => {
                if !sim.spawn_entity(spec.clone()) {
                    anyhow::bail!(
                        "failed to spawn entity (duplicate/invalid name, shape, or parameters)"
                    );
                }
            }
            SessionOp::DespawnEntity(entity) => {
                if !sim.despawn_entity(entity) {
                    anyhow::bail!("unknown entity '{entity}'");
                }
            }
            SessionOp::ReloadScripts(sources) => {
                sim.reload_script_sources(sources.clone())?;
            }
        }
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        let mut fresh = Simulation::from_scene_with_config(
            self.initial_scene.clone(),
            &self.base_dir,
            SimulationConfig {
                is_test: false,
                replay: self.replay.clone(),
                record_full_audio: false,
                script_sources: Some(self.initial_sources.clone()),
            },
        )?;
        for op in &self.ops {
            Self::apply_op(&mut fresh, op)?;
        }
        self.sim = fresh;
        Ok(())
    }

    /// Execute a multi-tick step atomically: on mid-batch failure, reconstruct the exact
    /// pre-call state from in-memory scene and script source snapshots without touching disk.
    fn execute_step_atomic(&mut self, op: SessionOp) -> Result<()> {
        if let Err(err) = Self::apply_op(&mut self.sim, &op) {
            if let Err(rb_err) = self.rollback() {
                return Err(anyhow::anyhow!("{err} (rollback also failed: {rb_err})"));
            }
            return Err(err);
        }
        self.ops.push(op);
        Ok(())
    }

    /// Execute a single-shot mutation op (already atomic on Simulation; never invokes rollback on Err).
    fn execute_mutate(&mut self, op: SessionOp) -> Result<()> {
        Self::apply_op(&mut self.sim, &op)?;
        self.ops.push(op);
        Ok(())
    }

    /// Transactionally reload scripts from disk, capturing their exact source snapshot on commit.
    fn reload_scripts_from_disk(&mut self) -> Result<()> {
        self.sim.reload_scripts()?;
        let snapshot_sources = self.sim.loaded_script_sources();
        self.ops.push(SessionOp::ReloadScripts(snapshot_sources));
        Ok(())
    }
}

fn ensure_session<'a>(
    sessions: &'a mut HashMap<String, McpSession>,
    scene_path: &str,
) -> Result<&'a mut McpSession> {
    if !sessions.contains_key(scene_path) {
        let session = McpSession::new(scene_path, None)?;
        sessions.insert(scene_path.to_string(), session);
    }
    Ok(sessions.get_mut(scene_path).unwrap())
}

fn handle_tool_call(
    name: &str,
    args: &Value,
    sessions: &mut HashMap<String, McpSession>,
    renderer: &mut Option<HeadlessRenderer>,
) -> Result<Value> {
    let scene_path = args
        .get("scene")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing required string argument 'scene'"))?;

    match name {
        "inspect" => {
            let ticks = args.get("ticks").and_then(|v| v.as_u64());
            let reset = args.get("reset").and_then(|v| v.as_bool()).unwrap_or(false);

            if reset {
                let mut session = McpSession::new(scene_path, None)?;
                if let Some(t) = ticks
                    && t > 0
                {
                    session.execute_step_atomic(SessionOp::StepTicks(t))?;
                }
                let snap = session.sim.snapshot();
                sessions.insert(scene_path.to_string(), session);
                return Ok(serde_json::to_value(snap)?);
            }

            // Never clobber an existing active session when inspecting with explicit `ticks`.
            if let Some(t) = ticks {
                let mut ephemeral = Simulation::from_scene_file(scene_path)?;
                ephemeral.step_ticks(t)?;
                return Ok(serde_json::to_value(ephemeral.snapshot())?);
            }

            let session = ensure_session(sessions, scene_path)?;
            Ok(serde_json::to_value(session.sim.snapshot())?)
        }
        "step" => {
            let ticks = args.get("ticks").and_then(|v| v.as_u64()).unwrap_or(1);
            let reset = args.get("reset").and_then(|v| v.as_bool()).unwrap_or(false);
            let has_input = args.get("keys_down").is_some() || args.get("axes").is_some();
            let replay_arg = args.get("replay").and_then(|v| v.as_str());

            // Validate incompatible arguments BEFORE touching or replacing any active session.
            if replay_arg.is_some() && has_input {
                anyhow::bail!("cannot mix keys_down/axes injection with an attached replay log");
            }
            if !reset
                && replay_arg.is_none()
                && has_input
                && sessions
                    .get(scene_path)
                    .is_some_and(|existing| existing.sim.has_replay())
            {
                anyhow::bail!(
                    "cannot mix keys_down/axes injection on a session with an attached replay log"
                );
            }

            let step_op = if has_input {
                let keys: BTreeSet<String> = match args.get("keys_down") {
                    None => BTreeSet::new(),
                    Some(v) => {
                        let arr = v.as_array().ok_or_else(|| {
                            anyhow::anyhow!("'keys_down' must be an array of strings")
                        })?;
                        let mut set = BTreeSet::new();
                        for (i, item) in arr.iter().enumerate() {
                            let s = item.as_str().ok_or_else(|| {
                                anyhow::anyhow!("'keys_down[{i}]' must be a string")
                            })?;
                            set.insert(s.to_owned());
                        }
                        set
                    }
                };
                let axes: BTreeMap<String, f32> = match args.get("axes") {
                    None => BTreeMap::new(),
                    Some(v) => {
                        let map = v.as_object().ok_or_else(|| {
                            anyhow::anyhow!("'axes' must be an object of numbers")
                        })?;
                        let mut out = BTreeMap::new();
                        for (k, val) in map {
                            let n = val.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                                anyhow::anyhow!("'axes.{k}' must be a finite number")
                            })?;
                            out.insert(k.clone(), n as f32);
                        }
                        out
                    }
                };
                SessionOp::StepWithInput { ticks, keys, axes }
            } else {
                SessionOp::StepTicks(ticks)
            };

            let replay = replay_arg.map(InputLog::from_file).transpose()?;
            if reset || replay.is_some() || !sessions.contains_key(scene_path) {
                let mut candidate = McpSession::new(scene_path, replay)?;
                if ticks > 0 {
                    candidate.execute_step_atomic(step_op)?;
                }
                let snap = candidate.sim.snapshot();
                sessions.insert(scene_path.to_string(), candidate);
                return Ok(serde_json::to_value(snap)?);
            }

            let session = sessions.get_mut(scene_path).unwrap();
            if ticks > 0 {
                session.execute_step_atomic(step_op)?;
            }
            Ok(serde_json::to_value(session.sim.snapshot())?)
        }
        "capture" => {
            let out_path = args
                .get("out")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing required string argument 'out'"))?;
            let width = args.get("width").and_then(|v| v.as_u64()).unwrap_or(800) as u32;
            let height = args.get("height").and_then(|v| v.as_u64()).unwrap_or(600) as u32;
            let ticks = args.get("ticks").and_then(|v| v.as_u64());
            let reset = args.get("reset").and_then(|v| v.as_bool()).unwrap_or(false);

            let (snap, cam, asset_root) = if reset {
                let mut session = McpSession::new(scene_path, None)?;
                if let Some(t) = ticks
                    && t > 0
                {
                    session.execute_step_atomic(SessionOp::StepTicks(t))?;
                }
                let res = (
                    session.sim.snapshot(),
                    session.sim.camera(),
                    session.sim.base_dir().to_path_buf(),
                );
                sessions.insert(scene_path.to_string(), session);
                res
            } else if let Some(t) = ticks {
                let mut ephemeral = Simulation::from_scene_file(scene_path)?;
                ephemeral.step_ticks(t)?;
                (
                    ephemeral.snapshot(),
                    ephemeral.camera(),
                    ephemeral.base_dir().to_path_buf(),
                )
            } else {
                let session = ensure_session(sessions, scene_path)?;
                (
                    session.sim.snapshot(),
                    session.sim.camera(),
                    session.sim.base_dir().to_path_buf(),
                )
            };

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
            if op == "reload_scripts" {
                let session = ensure_session(sessions, scene_path)?;
                session.reload_scripts_from_disk()?;
                let snap = session.sim.snapshot();
                return Ok(json!({
                    "ok": true,
                    "op": op,
                    "tick": snap.tick,
                    "entities": snap.entities.len()
                }));
            }
            let session_op = match op {
                "set_position" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    let v = parse_vec3(args.get("value"), "value")?;
                    SessionOp::SetPosition {
                        entity: ent.to_string(),
                        pos: v,
                    }
                }
                "set_velocity" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    let v = parse_vec3(args.get("value"), "value")?;
                    SessionOp::SetVelocity {
                        entity: ent.to_string(),
                        vel: v,
                    }
                }
                "apply_impulse" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    let v = parse_vec3(args.get("value"), "value")?;
                    SessionOp::ApplyImpulse {
                        entity: ent.to_string(),
                        impulse: v,
                    }
                }
                "spawn_entity" => {
                    let spec_val = args
                        .get("spec")
                        .ok_or_else(|| anyhow::anyhow!("missing 'spec' object"))?;
                    let spec: SpawnEntitySpec = serde_json::from_value(spec_val.clone())?;
                    SessionOp::SpawnEntity(spec)
                }
                "despawn_entity" => {
                    let ent = args
                        .get("entity")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow::anyhow!("missing 'entity'"))?;
                    SessionOp::DespawnEntity(ent.to_string())
                }
                other => anyhow::bail!("unknown mutate op: {other}"),
            };
            let session = ensure_session(sessions, scene_path)?;
            session.execute_mutate(session_op)?;
            let snap = session.sim.snapshot();
            Ok(json!({
                "ok": true,
                "op": op,
                "tick": snap.tick,
                "entities": snap.entities.len()
            }))
        }
        "raycast" => {
            let session = ensure_session(sessions, scene_path)?;
            let origin = parse_vec3(args.get("origin"), "origin")?;
            let dir = parse_vec3(args.get("direction"), "direction")?;
            let max_dist = args
                .get("max_distance")
                .and_then(|v| v.as_f64())
                .unwrap_or(50.0) as f32;
            let hit = session.sim.raycast(origin, dir, max_dist);
            Ok(json!({ "hit": hit }))
        }
        "profile" => {
            let ticks = args.get("ticks").and_then(|v| v.as_u64()).unwrap_or(120);
            let replay = args
                .get("replay")
                .and_then(|v| v.as_str())
                .map(InputLog::from_file)
                .transpose()?;
            let mut sim = Simulation::from_scene_file_with_options(scene_path, false, replay)?;
            let stats = sim.profile_ticks(ticks)?;
            Ok(serde_json::to_value(stats)?)
        }
        "determinism_diff" => {
            let replay = args
                .get("replay")
                .and_then(|v| v.as_str())
                .map(InputLog::from_file)
                .transpose()?;
            let probe = Simulation::from_scene_file_with_options(scene_path, true, replay.clone())?;
            let ticks = args
                .get("ticks")
                .and_then(|v| v.as_u64())
                .unwrap_or_else(|| probe.default_ticks());
            drop(probe);
            let (_, _, report) = Simulation::verify_determinism(scene_path, ticks, replay, true)?;
            Ok(serde_json::to_value(report)?)
        }
        other => anyhow::bail!("unknown tool: {other}"),
    }
}
