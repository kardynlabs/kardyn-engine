//! Stdio JSON-RPC 2.0 MCP server exposing inspect, step, capture, mutate, raycast, profile, order_check, and determinism_diff.

use anyhow::Result;
use kardyn_core::{EntitySnapshot, InputLog, Scene, WorldSnapshot};
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::{SceneHistory, Simulation, SimulationConfig};
use kardyn_script::{ScriptSnapshot, SpawnEntitySpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

mod archive;
mod reloads;
use archive::ArchivedOps;
use reloads::ReloadHistory;

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default, deserialize_with = "request_id")]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

// A missing ID denotes a notification. An explicit invalid ID must never reach a tool.
fn request_id<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Value>, D::Error> {
    let id = Value::deserialize(de)?;
    if id.is_string() || id.is_i64() || id.is_u64() {
        Ok(Some(id))
    } else {
        Err(serde::de::Error::custom(
            "expected a string or integer request ID",
        ))
    }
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

        let req = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
            // Serde also accepts positional arrays for structs. Only objects are MCP requests.
            Ok(req) if trimmed.starts_with('{') && req.jsonrpc == "2.0" => req,
            invalid => {
                let error = match invalid {
                    Err(e) if !e.is_data() => JsonRpcError {
                        code: -32700,
                        message: format!("parse error: {e}"),
                    },
                    _ => JsonRpcError {
                        code: -32600,
                        message: "invalid JSON-RPC 2.0 request".into(),
                    },
                };
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(error),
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
            "description": "Inspect the active session. Explicit ticks or replay use a temporary view unless reset=true. Optional entities, tags, and compact filter large scenes down to focused state.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 0 },
                    "reset": { "type": "boolean", "default": false },
                    "replay": { "type": "string" },
                    "entities": { "type": "array", "items": { "type": "string" } },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "compact": { "type": "boolean" }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "step",
            "description": "Advance a Kardyn scene session by N deterministic fixed ticks with optional input injection or replay and optional entity/tag filtering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 1, "default": 1 },
                    "reset": { "type": "boolean", "default": false },
                    "replay": { "type": "string" },
                    "keys_down": { "type": "array", "items": { "type": "string" } },
                    "axes": { "type": "object", "additionalProperties": { "type": "number" } },
                    "entities": { "type": "array", "items": { "type": "string" } },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "compact": { "type": "boolean" }
                },
                "required": ["scene"]
            }
        },
        {
            "name": "capture",
            "description": "Render the active session to PNG. Explicit ticks or replay use a temporary view. With reset=true, replace the session on success.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "out": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 0 },
                    "reset": { "type": "boolean", "default": false },
                    "replay": { "type": "string" },
                    "width": { "type": "integer", "minimum": 1, "maximum": 4096, "default": 800 },
                    "height": { "type": "integer", "minimum": 1, "maximum": 4096, "default": 600 }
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
                    "value": { "type": "array", "minItems": 2, "maxItems": 3, "items": { "type": "number" } },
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
                    "origin": { "type": "array", "minItems": 2, "maxItems": 3, "items": { "type": "number" } },
                    "direction": { "type": "array", "minItems": 2, "maxItems": 3, "items": { "type": "number" } },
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
            "name": "order_check",
            "description": "Find competing state.set and startMelee requests from distinct scripts within a tick. Runs independently of the active session. Check truncated before interpreting an empty result.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scene": { "type": "string" },
                    "ticks": { "type": "integer", "minimum": 1, "maximum": 100000, "default": 120 },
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

// Defaults apply only to omitted arguments. Reject malformed values before touching the session.
fn optional<'a, T: Deserialize<'a>>(args: &'a Value, key: &str) -> Result<Option<T>> {
    args.get(key)
        .map(|v| T::deserialize(v).map_err(|e| anyhow::anyhow!("invalid '{key}': {e}")))
        .transpose()
}

#[derive(Debug, Default, Clone)]
pub(crate) struct SnapshotFilter {
    pub entities: Vec<String>,
    pub tags: Vec<String>,
    pub compact: Option<bool>,
}

impl SnapshotFilter {
    fn from_args(args: &Value) -> Result<Self> {
        let entities = optional::<Vec<String>>(args, "entities")?.unwrap_or_default();
        let tags = optional::<Vec<String>>(args, "tags")?.unwrap_or_default();
        let compact = optional::<bool>(args, "compact")?;
        Ok(Self {
            entities,
            tags,
            compact,
        })
    }

    pub(crate) fn has_entity_filter(&self) -> bool {
        !self.entities.is_empty() || !self.tags.is_empty()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.has_entity_filter() || self.compact == Some(true)
    }

    fn use_compact(&self) -> bool {
        self.compact.unwrap_or_else(|| self.has_entity_filter())
    }
}

fn compact_entity(entity: &EntitySnapshot) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), json!(entity.id));
    obj.insert("name".into(), json!(entity.name));
    if !entity.tags.is_empty() {
        obj.insert("tags".into(), json!(entity.tags));
    }
    obj.insert("position".into(), json!(entity.position));
    obj.insert("rotation".into(), json!(entity.rotation));
    obj.insert("scale".into(), json!(entity.scale));
    obj.insert("linear_velocity".into(), json!(entity.linear_velocity));
    if let Some(combat) = &entity.combat {
        obj.insert("combat".into(), json!(combat));
    }
    if let Some(npc) = &entity.npc {
        obj.insert("npc".into(), json!(npc));
    }
    if let Some(animation) = &entity.animation {
        obj.insert("animation".into(), json!(animation));
    }
    if entity.emissive.iter().any(|&v| v != 0.0) {
        obj.insert("emissive".into(), json!(entity.emissive));
    }
    obj.insert("color".into(), json!(entity.color));
    Value::Object(obj)
}

pub(crate) fn format_snapshot(snap: &WorldSnapshot, filter: &SnapshotFilter) -> Result<Value> {
    if !filter.is_active() {
        return Ok(serde_json::to_value(snap)?);
    }

    let filter_by_selector = filter.has_entity_filter();
    let name_set: BTreeSet<&str> = filter.entities.iter().map(String::as_str).collect();
    let tag_set: BTreeSet<&str> = filter.tags.iter().map(String::as_str).collect();

    let matched: Vec<&EntitySnapshot> = if filter_by_selector {
        snap.entities
            .iter()
            .filter(|e| {
                name_set.contains(e.name.as_str())
                    || e.tags.iter().any(|t| tag_set.contains(t.as_str()))
            })
            .collect()
    } else {
        snap.entities.iter().collect()
    };

    let matched_ids: BTreeSet<_> = matched.iter().map(|e| e.id).collect();
    let matched_names: BTreeSet<&str> = matched.iter().map(|e| e.name.as_str()).collect();
    let mut missing_entities = Vec::new();
    let mut seen_missing = BTreeSet::new();
    for requested in &filter.entities {
        if !matched_names.contains(requested.as_str()) && seen_missing.insert(requested.as_str()) {
            missing_entities.push(requested.clone());
        }
    }

    let collisions: Vec<_> = if filter_by_selector {
        snap.collisions
            .iter()
            .filter(|c| matched_ids.contains(&c.entity_a) || matched_ids.contains(&c.entity_b))
            .cloned()
            .collect()
    } else {
        snap.collisions.clone()
    };

    let inventories: BTreeMap<_, _> = if filter_by_selector {
        snap.inventories
            .iter()
            .filter(|(k, _)| matched_names.contains(k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    } else {
        snap.inventories.clone()
    };

    let components: BTreeMap<_, _> = if filter_by_selector {
        snap.components
            .iter()
            .filter(|(k, _)| matched_names.contains(k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    } else {
        snap.components.clone()
    };

    let impacts: BTreeMap<_, _> = if filter_by_selector {
        snap.impacts
            .iter()
            .filter(|(k, _)| matched_names.contains(k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    } else {
        snap.impacts.clone()
    };

    if !filter.use_compact() {
        let mut filtered = snap.clone();
        filtered.entities = matched.into_iter().cloned().collect();
        filtered.collisions = collisions;
        filtered.inventories = inventories;
        filtered.components = components;
        filtered.impacts = impacts;
        return Ok(serde_json::to_value(filtered)?);
    }

    let mut obj = serde_json::Map::new();
    obj.insert("scene_name".into(), json!(snap.scene_name));
    obj.insert("mode".into(), json!(snap.mode));
    obj.insert("tick".into(), json!(snap.tick));
    obj.insert("elapsed_secs".into(), json!(snap.elapsed_secs));
    obj.insert("total_entities".into(), json!(snap.entities.len()));
    obj.insert("matched_entities".into(), json!(matched.len()));
    if !missing_entities.is_empty() {
        obj.insert("missing_entities".into(), json!(missing_entities));
    }
    obj.insert(
        "entities".into(),
        Value::Array(matched.into_iter().map(compact_entity).collect()),
    );
    obj.insert("hud".into(), json!(snap.hud));
    obj.insert("state".into(), json!(snap.state));
    if !snap.point_lights.is_empty() {
        obj.insert("point_lights".into(), json!(snap.point_lights));
    }
    if !collisions.is_empty() {
        obj.insert("collisions".into(), json!(collisions));
    }
    if !snap.audio_events.is_empty() {
        obj.insert("audio_events".into(), json!(snap.audio_events));
    }
    if !snap.events.is_empty() {
        obj.insert("events".into(), json!(snap.events));
    }
    if !inventories.is_empty() {
        obj.insert("inventories".into(), json!(inventories));
    }
    if !components.is_empty() {
        obj.insert("components".into(), json!(components));
    }
    if !impacts.is_empty() {
        obj.insert("impacts".into(), json!(impacts));
    }
    if !snap.logs.is_empty() {
        obj.insert("logs".into(), json!(snap.logs));
    }
    Ok(Value::Object(obj))
}

fn tick_count(args: &Value, minimum: u64) -> Result<Option<u64>> {
    let ticks = optional::<u64>(args, "ticks")?;
    if ticks.is_some_and(|n| n < minimum) {
        anyhow::bail!("'ticks' must be at least {minimum}");
    }
    Ok(ticks)
}

fn dimension(args: &Value, key: &str, default: u32) -> Result<u32> {
    let n = optional(args, key)?.unwrap_or(default);
    anyhow::ensure!((1..=4096).contains(&n), "'{key}' must be in 1..=4096");
    Ok(n)
}

fn finite_float(value: &Value, field: &str) -> Result<f32> {
    value
        .as_f64()
        .map(|n| n as f32)
        .filter(|n| n.is_finite())
        .ok_or_else(|| anyhow::anyhow!("'{field}' must be a finite number"))
}

fn parse_vec3(val: Option<&Value>, field: &str) -> Result<[f32; 3]> {
    let arr = val
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("missing array argument '{field}'"))?;
    if arr.len() < 2 || arr.len() > 3 {
        anyhow::bail!("'{field}' must have 2 or 3 numbers");
    }
    let x = finite_float(&arr[0], &format!("{field}[0]"))?;
    let y = finite_float(&arr[1], &format!("{field}[1]"))?;
    let z = arr
        .get(2)
        .map(|v| finite_float(v, &format!("{field}[2]")))
        .transpose()?
        .unwrap_or(0.0);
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
    SpawnEntity(Box<SpawnEntitySpec>),
    DespawnEntity(String),
    ReloadScripts(usize),
}

// Borrow live history or consume decoded spawns without copying a large spawn spec.
enum SpawnRef<'a> {
    Borrowed(&'a SpawnEntitySpec),
    Owned(Box<SpawnEntitySpec>),
}

impl SpawnRef<'_> {
    fn into_owned(self) -> SpawnEntitySpec {
        match self {
            Self::Borrowed(spec) => spec.clone(),
            Self::Owned(spec) => *spec,
        }
    }
}

enum ReplayedOp<'a> {
    StepTicks(u64),
    StepWithInput {
        ticks: u64,
        keys: &'a BTreeSet<String>,
        axes: &'a BTreeMap<String, f32>,
    },
    SetPosition {
        entity: &'a str,
        pos: [f32; 3],
    },
    SetVelocity {
        entity: &'a str,
        vel: [f32; 3],
    },
    ApplyImpulse {
        entity: &'a str,
        impulse: [f32; 3],
    },
    SpawnEntity(SpawnRef<'a>),
    DespawnEntity(&'a str),
    ReloadScripts(usize),
}

impl SessionOp {
    fn as_replayed(&self) -> ReplayedOp<'_> {
        match self {
            SessionOp::StepTicks(ticks) => ReplayedOp::StepTicks(*ticks),
            SessionOp::StepWithInput { ticks, keys, axes } => ReplayedOp::StepWithInput {
                ticks: *ticks,
                keys,
                axes,
            },
            SessionOp::SetPosition { entity, pos } => ReplayedOp::SetPosition { entity, pos: *pos },
            SessionOp::SetVelocity { entity, vel } => ReplayedOp::SetVelocity { entity, vel: *vel },
            SessionOp::ApplyImpulse { entity, impulse } => ReplayedOp::ApplyImpulse {
                entity,
                impulse: *impulse,
            },
            SessionOp::SpawnEntity(spec) => ReplayedOp::SpawnEntity(SpawnRef::Borrowed(spec)),
            SessionOp::DespawnEntity(entity) => ReplayedOp::DespawnEntity(entity),
            SessionOp::ReloadScripts(index) => ReplayedOp::ReloadScripts(*index),
        }
    }
}

const RECENT_OPS: usize = 1024;
struct McpSession {
    history: SceneHistory,
    initial_scene: Scene,
    base_dir: PathBuf,
    replay: Option<InputLog>,
    initial_scripts: ScriptSnapshot,
    sim: Simulation,
    ops: Vec<SessionOp>,
    needs_reset: bool,
    archive: ArchivedOps,
    reloads: ReloadHistory,
}

impl McpSession {
    fn new(scene_path: &str, replay: Option<InputLog>) -> Result<Self> {
        let path = std::fs::canonicalize(scene_path)?;
        let base_dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("scene path has no parent"))?
            .to_owned();
        let initial_scene = Scene::from_file(&path)?;
        let history = SceneHistory::default();
        let sim = Simulation::from_scene_with_history(
            initial_scene.clone(),
            &base_dir,
            SimulationConfig {
                replay: replay.clone(),
                ..Default::default()
            },
            kardyn_runtime::SaveStorage::Memory,
            Some(history.clone()),
        )?;
        history.commit();
        let initial_scripts = sim.script_snapshot();
        Ok(Self {
            history,
            initial_scene,
            base_dir,
            replay,
            initial_scripts,
            sim,
            ops: Vec::new(),
            needs_reset: false,
            archive: ArchivedOps::default(),
            reloads: ReloadHistory::default(),
        })
    }

    fn apply_op(sim: &mut Simulation, op: ReplayedOp<'_>, reloads: &ReloadHistory) -> Result<()> {
        match op {
            ReplayedOp::StepTicks(ticks) => {
                sim.step_ticks(ticks)?;
            }
            ReplayedOp::StepWithInput { ticks, keys, axes } => {
                for _ in 0..ticks {
                    sim.step_once_with_input(keys.clone(), axes.clone())?;
                }
            }
            ReplayedOp::SetPosition { entity, pos } => {
                sim.set_position(entity, pos)?;
            }
            ReplayedOp::SetVelocity { entity, vel } => {
                sim.set_velocity(entity, vel)?;
            }
            ReplayedOp::ApplyImpulse { entity, impulse } => {
                sim.apply_impulse(entity, impulse)?;
            }
            ReplayedOp::SpawnEntity(spec) => {
                if !sim.spawn_entity(spec.into_owned()) {
                    anyhow::bail!(
                        "failed to spawn entity (duplicate/invalid name, shape, or parameters)"
                    );
                }
            }
            ReplayedOp::DespawnEntity(entity) => {
                if !sim.despawn_entity(entity) {
                    anyhow::bail!("unknown entity '{entity}'");
                }
            }
            ReplayedOp::ReloadScripts(index) => {
                sim.reload_script_snapshot(reloads.load(index)?)?;
            }
        }
        Ok(())
    }

    fn ensure_usable(&self) -> Result<()> {
        anyhow::ensure!(
            !self.needs_reset,
            "session recovery failed, use reset=true to start again"
        );
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        self.sim = self.history.replay(|| {
            let mut fresh = Simulation::from_scene_with_history(
                self.initial_scene.clone(),
                &self.base_dir,
                SimulationConfig {
                    is_test: false,
                    replay: self.replay.clone(),
                    record_full_audio: false,
                    script_snapshot: Some(self.initial_scripts.clone()),
                },
                kardyn_runtime::SaveStorage::Memory,
                Some(self.history.clone()),
            )?;
            self.archive
                .replay(|op| Self::apply_op(&mut fresh, op, &self.reloads))?;
            for op in &self.ops {
                Self::apply_op(&mut fresh, op.as_replayed(), &self.reloads)?;
            }
            Ok(fresh)
        })?;
        Ok(())
    }

    /// Execute a multi-tick step atomically: on mid-batch failure, reconstruct the exact
    /// pre-call state from the session history without rereading edited scenes or scripts.
    fn execute_step_atomic(&mut self, op: SessionOp) -> Result<()> {
        self.archive.make_room(&mut self.ops)?;
        if let Err(err) = Self::apply_op(&mut self.sim, op.as_replayed(), &self.reloads) {
            if let Err(rb_err) = self.rollback() {
                self.needs_reset = true;
                return Err(anyhow::anyhow!(
                    "{err} (rollback also failed: {rb_err}). Use reset=true to start again"
                ));
            }
            return Err(err);
        }
        self.history.commit();
        // A stream of plain step calls needs just one rollback record per uninterrupted run.
        if let (Some(SessionOp::StepTicks(prev)), SessionOp::StepTicks(n)) =
            (self.ops.last_mut(), &op)
            && let Some(total) = prev.checked_add(*n)
        {
            *prev = total;
        } else {
            self.ops.push(op);
        }
        Ok(())
    }

    /// Execute a single-shot mutation op (already atomic on Simulation; never invokes rollback on Err).
    fn execute_mutate(&mut self, op: SessionOp) -> Result<()> {
        self.archive.make_room(&mut self.ops)?;
        Self::apply_op(&mut self.sim, op.as_replayed(), &self.reloads)?;
        self.ops.push(op);
        Ok(())
    }

    /// Transactionally reload scripts from disk, capturing their exact snapshot on commit.
    fn reload_scripts_from_disk(&mut self) -> Result<()> {
        self.archive.make_room(&mut self.ops)?;
        self.reloads.prepare()?;
        self.sim.reload_scripts()?;
        let index = self.reloads.commit(self.sim.script_snapshot());
        self.ops.push(SessionOp::ReloadScripts(index));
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
    let session = sessions.get_mut(scene_path).unwrap();
    session.ensure_usable()?;
    Ok(session)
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
            let ticks = tick_count(args, 0)?;
            let reset = optional(args, "reset")?.unwrap_or(false);
            let replay_arg = optional::<&str>(args, "replay")?;
            let filter = SnapshotFilter::from_args(args)?;

            if reset {
                let replay = replay_arg.map(InputLog::from_file).transpose()?;
                let mut session = McpSession::new(scene_path, replay)?;
                if let Some(t) = ticks
                    && t > 0
                {
                    session.execute_step_atomic(SessionOp::StepTicks(t))?;
                }
                let snap = session.sim.snapshot();
                sessions.insert(scene_path.to_string(), session);
                return format_snapshot(&snap, &filter);
            }

            // Never clobber an existing active session when inspecting with explicit `ticks` or `replay`.
            if ticks.is_some() || replay_arg.is_some() {
                let replay = replay_arg.map(InputLog::from_file).transpose()?;
                let mut ephemeral = super::load_sim(scene_path.as_ref(), false, replay)?;
                if let Some(t) = ticks
                    && t > 0
                {
                    ephemeral.step_ticks(t)?;
                }
                return format_snapshot(&ephemeral.snapshot(), &filter);
            }

            let session = ensure_session(sessions, scene_path)?;
            format_snapshot(&session.sim.snapshot(), &filter)
        }
        "step" => {
            let ticks = tick_count(args, 1)?.unwrap_or(1);
            let reset = optional(args, "reset")?.unwrap_or(false);
            let has_input = args.get("keys_down").is_some() || args.get("axes").is_some();
            let replay_arg = optional::<&str>(args, "replay")?;
            let filter = SnapshotFilter::from_args(args)?;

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
                            out.insert(k.clone(), finite_float(val, &format!("axes.{k}"))?);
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
                candidate.execute_step_atomic(step_op)?;
                let snap = candidate.sim.snapshot();
                sessions.insert(scene_path.to_string(), candidate);
                return format_snapshot(&snap, &filter);
            }

            let session = ensure_session(sessions, scene_path)?;
            session.execute_step_atomic(step_op)?;
            format_snapshot(&session.sim.snapshot(), &filter)
        }
        "capture" => {
            let out_path = args
                .get("out")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing required string argument 'out'"))?;
            let width = dimension(args, "width", 800)?;
            let height = dimension(args, "height", 600)?;
            let ticks = tick_count(args, 0)?;
            let reset = optional(args, "reset")?.unwrap_or(false);
            let replay_arg = optional::<&str>(args, "replay")?;

            // A failed render or write must leave the previous session intact.
            let mut candidate = None;
            let sim = if !reset
                && ticks.is_none()
                && replay_arg.is_none()
                && let Some(active) = sessions.get(scene_path)
            {
                active.ensure_usable()?;
                &active.sim
            } else {
                let replay = replay_arg.map(InputLog::from_file).transpose()?;
                let fresh = candidate.insert(McpSession::new(scene_path, replay)?);
                if let Some(t) = ticks
                    && t > 0
                {
                    fresh.execute_step_atomic(SessionOp::StepTicks(t))?;
                }
                &fresh.sim
            };
            let snap = sim.snapshot();
            if renderer.is_none() {
                *renderer = Some(HeadlessRenderer::new()?);
            }
            renderer.as_mut().unwrap().render_to_png(
                &snap,
                &sim.camera(),
                width,
                height,
                Some(sim.base_dir()),
                out_path,
            )?;
            if (reset || (ticks.is_none() && replay_arg.is_none()))
                && let Some(fresh) = candidate
            {
                sessions.insert(scene_path.to_string(), fresh);
            }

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
                    let spec: Box<SpawnEntitySpec> = serde_json::from_value(spec_val.clone())?;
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
            let origin = parse_vec3(args.get("origin"), "origin")?;
            let dir = parse_vec3(args.get("direction"), "direction")?;
            let max_dist = args
                .get("max_distance")
                .map(|v| finite_float(v, "max_distance"))
                .transpose()?
                .unwrap_or(50.0);
            let session = ensure_session(sessions, scene_path)?;
            let hit = session.sim.raycast(origin, dir, max_dist);
            Ok(json!({ "hit": hit }))
        }
        "profile" => {
            let ticks = tick_count(args, 1)?.unwrap_or(120);
            let replay = optional::<&str>(args, "replay")?
                .map(InputLog::from_file)
                .transpose()?;
            let mut sim = super::load_sim(scene_path.as_ref(), false, replay)?;
            let stats = sim.profile_ticks(ticks)?;
            Ok(serde_json::to_value(stats)?)
        }
        "order_check" => {
            let ticks = tick_count(args, 1)?.unwrap_or(120);
            let replay = optional::<&str>(args, "replay")?
                .map(InputLog::from_file)
                .transpose()?;
            Ok(serde_json::to_value(Simulation::check_script_order(
                scene_path, ticks, replay,
            )?)?)
        }
        "determinism_diff" => {
            let replay = optional::<&str>(args, "replay")?
                .map(InputLog::from_file)
                .transpose()?;
            let probe = Simulation::from_scene_file_with_options(scene_path, true, replay.clone())?;
            let ticks = tick_count(args, 1)?.unwrap_or_else(|| probe.default_ticks());
            drop(probe);
            let (_, _, report) = Simulation::verify_determinism(scene_path, ticks, replay, true)?;
            Ok(serde_json::to_value(report)?)
        }
        other => anyhow::bail!("unknown tool: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;

    fn scene() -> &'static str {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/platformer-2d/scene.toml"
        )
    }

    #[test]
    fn plain_steps_compact_without_crossing_injected_input() {
        let mut session = McpSession::new(scene(), None).unwrap();
        for _ in 0..100 {
            session
                .execute_step_atomic(SessionOp::StepTicks(1))
                .unwrap();
        }
        session
            .execute_step_atomic(SessionOp::StepWithInput {
                ticks: 2,
                keys: BTreeSet::from(["ArrowRight".to_string()]),
                axes: BTreeMap::new(),
            })
            .unwrap();
        session
            .execute_step_atomic(SessionOp::StepTicks(3))
            .unwrap();
        assert!(matches!(
            session.ops.as_slice(),
            [
                SessionOp::StepTicks(100),
                SessionOp::StepWithInput { .. },
                SessionOp::StepTicks(3)
            ]
        ));
        let before = serde_json::to_value(session.sim.snapshot()).unwrap();
        session.rollback().unwrap();
        assert_eq!(
            before,
            serde_json::to_value(session.sim.snapshot()).unwrap()
        );
    }

    #[test]
    fn rollback_reuses_each_transition_and_discards_failed_visits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = root.join("scene.toml");
        let level = root.join("level.toml");
        let write_scene = |path: &std::path::Path, name: &str, script: &str| {
            std::fs::write(
                path,
                format!(
                    r#"
[scene]
mode = "2d"
name = "{name}"
[[scripts]]
path = "{script}"
[[entities]]
name = "{name}"
"#
                ),
            )
            .unwrap();
        };
        write_scene(&entry, "start", "start.ts");
        write_scene(&level, "first", "level.ts");
        std::fs::write(
            root.join("start.ts"),
            r#"
            export function onInit(w) {
                if (w.loadScene("missing.toml")) throw new Error("unexpected file");
                w.loadScene("level.toml");
            }
        "#,
        )
        .unwrap();
        std::fs::write(root.join("value.ts"), "export const label = 'original';").unwrap();
        std::fs::write(
            root.join("level.ts"),
            r#"
            import {label} from "./value.ts";
            export function onInit(w) { w.log(label); }
            export function onFixedUpdate(w) {
                if (w.tick === 3) w.loadScene("level.toml");
                if (w.tick === 6) throw new Error("fixture failure");
            }
        "#,
        )
        .unwrap();
        let mut session = McpSession::new(entry.to_str().unwrap(), None).unwrap();
        session
            .execute_step_atomic(SessionOp::StepTicks(2))
            .unwrap();
        let first = serde_json::to_value(session.sim.snapshot()).unwrap();
        assert_eq!(first["scene_name"], "first");
        write_scene(&level, "discarded", "level.ts");
        assert!(
            session
                .execute_step_atomic(SessionOp::StepTicks(5))
                .is_err()
        );
        assert_eq!(serde_json::to_value(session.sim.snapshot()).unwrap(), first);
        write_scene(&level, "second", "level.ts");
        std::fs::write(root.join("value.ts"), "export const label = 'second';").unwrap();
        session
            .execute_step_atomic(SessionOp::StepTicks(2))
            .unwrap();
        let second = serde_json::to_value(session.sim.snapshot()).unwrap();
        assert_eq!(second["scene_name"], "second");
        assert_eq!(second["logs"], json!(["original", "second"]));
        write_scene(&root.join("missing.toml"), "later", "start.ts");
        write_scene(&level, "edited", "start.ts");
        std::fs::remove_file(root.join("value.ts")).unwrap();
        for remove in [false, true] {
            if remove {
                std::fs::remove_file(&level).unwrap();
                std::fs::remove_file(root.join("level.ts")).unwrap();
            }
            let error = session
                .execute_step_atomic(SessionOp::StepTicks(3))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("fixture failure") && !error.contains("rollback also failed"),
                "{error}"
            );
            assert_eq!(
                serde_json::to_value(session.sim.snapshot()).unwrap(),
                second
            );
        }
        session
            .execute_step_atomic(SessionOp::StepTicks(1))
            .unwrap();
        assert_eq!(session.sim.snapshot().tick, 5);
    }

    #[test]
    fn archived_reloads_keep_each_import_after_a_failed_edit_and_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let scene = dir.path().join("scene.toml");
        let game = dir.path().join("game.ts");
        let value = dir.path().join("value.ts");
        std::fs::write(
            &scene,
            r#"
[scene]
mode = "2d"
name = "edits"
[[scripts]]
path = "game.ts"
[[entities]]
name = "hero"
"#,
        )
        .unwrap();
        std::fs::write(
            &game,
            r#"
            import {label} from "./value.ts";
            export function onFixedUpdate(w) {
                if (w.tick === 5) throw new Error("stop");
                w.log(label);
            }
        "#,
        )
        .unwrap();
        std::fs::write(&value, "export const label = 'initial';").unwrap();
        let mut session = McpSession::new(scene.to_str().unwrap(), None).unwrap();
        for label in ["first", "second", "first"] {
            std::fs::write(&value, format!("export const label = '{label}';")).unwrap();
            session.reload_scripts_from_disk().unwrap();
            session
                .execute_step_atomic(SessionOp::StepTicks(1))
                .unwrap();
        }
        let before = serde_json::to_value(session.sim.snapshot()).unwrap();
        std::fs::write(&value, "export const label = ;").unwrap();
        assert!(session.reload_scripts_from_disk().is_err());
        std::fs::remove_file(&game).unwrap();
        std::fs::remove_file(&value).unwrap();
        for _ in 0..2 {
            let err = session
                .execute_step_atomic(SessionOp::StepTicks(2))
                .unwrap_err();
            assert!(err.to_string().contains("stop"));
            session.ensure_usable().unwrap();
            assert_eq!(
                serde_json::to_value(session.sim.snapshot()).unwrap(),
                before
            );
        }
        session
            .execute_step_atomic(SessionOp::StepTicks(1))
            .unwrap();
        assert_eq!(session.sim.snapshot().tick, 4);
    }

    #[test]
    fn mixed_commands_replay_across_multiple_archive_boundaries() {
        let mut session = McpSession::new(scene(), None).unwrap();
        session.reload_scripts_from_disk().unwrap();
        for i in 0..RECENT_OPS + 7 {
            session
                .execute_mutate(SessionOp::SetPosition {
                    entity: "player".into(),
                    pos: [(i % 3) as f32, 3.0, 0.0],
                })
                .unwrap();
            session
                .execute_step_atomic(SessionOp::StepWithInput {
                    ticks: 1,
                    keys: BTreeSet::new(),
                    axes: BTreeMap::from([("move".into(), 0.12345)]),
                })
                .unwrap();
        }
        assert!(session.archive.bytes > 0);
        assert_eq!(session.ops.len(), 15);
        let before = serde_json::to_value(session.sim.snapshot()).unwrap();
        session.rollback().unwrap();
        assert_eq!(
            before,
            serde_json::to_value(session.sim.snapshot()).unwrap()
        );
    }

    #[test]
    fn failed_script_batch_rolls_back_without_touching_player_saves() {
        let dir = tempfile::tempdir().unwrap();
        let scene = dir.path().join("scene.toml");
        std::fs::write(&scene, "[scene]\nmode='2d'\nname='rollback'\n[[scripts]]\npath='test.ts'\n[[entities]]\nname='box'").unwrap();
        std::fs::write(
            dir.path().join("test.ts"),
            r#"
            let ticks = 0;
            export function onFixedUpdate(w) {
                ticks++;
                w.saveSlot("progress");
                if (ticks === 4) throw new Error("test failure");
            }
        "#,
        )
        .unwrap();
        let mut session = McpSession::new(scene.to_str().unwrap(), None).unwrap();
        session
            .execute_step_atomic(SessionOp::StepTicks(2))
            .unwrap();
        let before = serde_json::to_value(session.sim.snapshot()).unwrap();
        assert!(
            session
                .execute_step_atomic(SessionOp::StepTicks(3))
                .is_err()
        );
        assert_eq!(
            before,
            serde_json::to_value(session.sim.snapshot()).unwrap()
        );
        session
            .execute_step_atomic(SessionOp::StepTicks(1))
            .unwrap();
        assert_eq!(session.sim.snapshot().tick, 3);
        assert!(!dir.path().join(".kardyn-saves").exists());

        // Simulate an unreadable history. Never expose the partially advanced simulation.
        session.archive.file = Some(tempfile::tempfile().unwrap());
        session.archive.bytes = 1;
        let key = scene.to_str().unwrap();
        let mut sessions = HashMap::from([(key.to_owned(), session)]);
        let mut call = |tool, args| handle_tool_call(tool, &args, &mut sessions, &mut None);
        let err = call("step", json!({"scene":key})).unwrap_err();
        assert!(err.to_string().contains("rollback also failed"));
        assert!(call("inspect", json!({"scene":key})).is_err());
        let fresh = call("inspect", json!({"scene":key,"reset":true})).unwrap();
        assert_eq!(fresh["tick"], 0);
    }

    #[test]
    fn invalid_requests_and_failed_capture_preserve_active_session() {
        let root = tempfile::tempdir().unwrap();
        let png = root.path().join("capture.png");
        let mut sessions = HashMap::new();
        let mut renderer = None;
        let mut call = |tool, mut args: Value| {
            args["scene"] = json!(scene());
            handle_tool_call(tool, &args, &mut sessions, &mut renderer)
        };
        let before = call("step", json!({"ticks":12})).unwrap();
        for (tool, args) in [
            ("step", json!({"ticks":-2})),
            ("step", json!({"ticks":0})),
            ("step", json!({"reset":"false"})),
            ("step", json!({"replay":false})),
            ("step", json!({"axes":{"move":1e100}})),
            (
                "mutate",
                json!({"op":"set_position", "entity":"player", "value":[1e100,0]}),
            ),
            ("inspect", json!({"ticks":null})),
            ("profile", json!({"ticks":0})),
            ("determinism_diff", json!({"ticks":0})),
            (
                "capture",
                json!({"out":png,"width":4294967360u64,"height":64}),
            ),
            ("capture", json!({"out":png,"height":4097})),
        ] {
            assert!(call(tool, args.clone()).is_err(), "{tool} {args}");
        }
        assert!(!png.exists());
        let err = call(
            "capture",
            json!({"out":root.path(),"width":64,"height":64,"reset":true}),
        )
        .unwrap_err();
        assert!(err.to_string().contains("PNG"), "{err}");
        assert_eq!(call("inspect", json!({})).unwrap(), before);
        call(
            "capture",
            json!({"out":png,"width":64,"height":64,"reset":true,"ticks":2}),
        )
        .unwrap();
        assert!(png.is_file());
        assert_eq!(call("inspect", json!({})).unwrap()["tick"], 2);
    }

    #[test]
    fn mixed_history_with_all_mutations_rolls_back_across_archive_without_source_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let scene_path = root.join("scene.toml");
        let script_path = root.join("sim.ts");
        std::fs::write(
            &scene_path,
            r#"
[scene]
mode = "2d"
name = "mixed_archive"
[[scripts]]
path = "sim.ts"
[[entities]]
name = "hero"
[entities.transform]
position = [0.0, 2.0, 0.0]
[entities.body]
body_type = "dynamic"
mass = 1.0
[entities.collider]
shape = "box"
half_extents = [0.5, 0.5, 0.5]
"#,
        )
        .unwrap();
        std::fs::write(
            &script_path,
            r#"
export function onFixedUpdate(w) {
    if (w.tick === 600) throw new Error("mid-batch boom");
}
"#,
        )
        .unwrap();

        let mut session = McpSession::new(scene_path.to_str().unwrap(), None).unwrap();
        session.reload_scripts_from_disk().unwrap();

        // Exercise SpawnEntity, SetVelocity, ApplyImpulse, SetPosition, StepWithInput,
        // StepTicks, and DespawnEntity across archive chunk boundaries.
        session
            .execute_mutate(SessionOp::SpawnEntity(Box::new(SpawnEntitySpec {
                mesh_source: None,
                name: "temp_box".into(),
                tags: vec!["temp".into()],
                position: [1.25_f32, 3.5_f32, -0.0_f32],
                rotation_deg: [0.0, 0.0, 0.0],
                body_type: Some("dynamic".into()),
                mass: 2.0,
                friction: 0.4,
                restitution: 0.1,
                fixed_rotation: true,
                ccd: false,
                shape: Some("box".into()),
                half_extents: Some([0.5, 0.5, 0.5]),
                radius: None,
                half_height: None,
                layer: 1,
                mask: u32::MAX,
                color: [0.2, 0.4, 0.6, 1.0],
                linear_velocity: [0.12345_f32, 0.0, 0.0],
                parent: None,
                parent_bone: None,
            })))
            .unwrap();
        session
            .execute_mutate(SessionOp::SetVelocity {
                entity: "hero".into(),
                vel: [0.12345679_f32, -0.25_f32, 0.0],
            })
            .unwrap();
        session
            .execute_mutate(SessionOp::ApplyImpulse {
                entity: "hero".into(),
                impulse: [0.05_f32, 0.1_f32, 0.0],
            })
            .unwrap();
        session
            .execute_step_atomic(SessionOp::StepTicks(2))
            .unwrap();
        session
            .execute_mutate(SessionOp::DespawnEntity("temp_box".into()))
            .unwrap();

        // Fill past one full archive chunk (596 ticks + 596 mutations > RECENT_OPS = 1024).
        for i in 0..596 {
            session
                .execute_mutate(SessionOp::SetPosition {
                    entity: "hero".into(),
                    pos: [((i % 17) as f32) * 0.12345_f32, 2.0_f32, 0.0],
                })
                .unwrap();
            session
                .execute_step_atomic(SessionOp::StepWithInput {
                    ticks: 1,
                    keys: if i % 2 == 0 {
                        BTreeSet::from(["Space".into()])
                    } else {
                        BTreeSet::new()
                    },
                    axes: BTreeMap::from([("move".into(), 0.12345_f32)]),
                })
                .unwrap();
        }
        assert!(session.archive.bytes > 0);
        assert!(session.ops.len() < RECENT_OPS);
        assert_eq!(session.sim.snapshot().tick, 598);

        // Delete source files before triggering a failing batch to prove no disk dependency.
        std::fs::remove_file(&scene_path).unwrap();
        std::fs::remove_file(&script_path).unwrap();

        let before = serde_json::to_value(session.sim.snapshot()).unwrap();
        let err = session
            .execute_step_atomic(SessionOp::StepTicks(5))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("mid-batch boom") && !err.contains("rollback also failed"),
            "{err}"
        );
        assert_eq!(
            serde_json::to_value(session.sim.snapshot()).unwrap(),
            before
        );

        // Session must remain usable after successful rollback.
        session
            .execute_step_atomic(SessionOp::StepTicks(1))
            .unwrap();
        assert_eq!(session.sim.snapshot().tick, 599);

        // Corrupt the archived chunk header and verify the failed rollback locks the session.
        let file = session.archive.file.as_mut().unwrap();
        file.rewind().unwrap();
        file.write_all(b"XXXX").unwrap();
        let err = session
            .execute_step_atomic(SessionOp::StepTicks(2))
            .unwrap_err()
            .to_string();
        assert!(err.contains("rollback also failed"), "{err}");
        assert!(session.ensure_usable().is_err());
    }
}
