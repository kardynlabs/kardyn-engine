//! Reusable deterministic simulation runtime wiring core, physics, scripting,
//! tilemaps, input replay, profiling, per-tick determinism verification, and hot reload.

mod abilities;
mod animation;
mod combat;
mod components;
mod ik;
mod impacts;
mod inventory;
mod mixing;
mod navigation;
mod order;
pub use order::OrderReport;
mod perception;
mod pool;
pub mod replicated_state;
pub mod replication;
mod scene_history;
mod settings;
mod storage;
mod third_person;
mod transitions;
use inventory::SavedProgress;
use kardyn_script::third_person::{Motion, MotorInput, OrbitInput, OrbitView};
pub use scene_history::SceneHistory;
use settings::Settings;

use anyhow::{Context, Result};
use glam::{Quat, Vec3};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use kardyn_audio::LiveAudioSink;
use kardyn_core::animation::Parameter;
use kardyn_core::animation_motion::{AnimationEvent, MotionSpec};
use kardyn_core::combat::{CombatState, MeleeSpec, TargetArc};
use kardyn_core::inventory::Inventories;
use kardyn_core::{
    AlphaMode, AnimationState, AudioBus, AudioBusVolumes, AudioClipDesc, AudioEvent, BodyDesc,
    BodyType, CameraDesc, ColliderDesc, ColliderShape, CollisionEvent, DebugLine, DeterministicRng,
    EntityAllocator, EntityDesc, EntityId, EntitySnapshot, HudItem, InputLog, InputState,
    ParticleEmitterDesc, ParticleSnapshot, PhysicsMode, PointLightDesc, PostProcessDesc, RaySpan,
    RaycastHit, RenderPrimitive, RoundImpact, RoundSpec, Scene, SimClock, SnapshotDiff, TextAlign,
    TileVisualQuad, TrailDesc, TrailSegment, TransformDesc, WorldSnapshot,
};
use kardyn_physics::{CharacterMoveOptions, PhysicsWorld};
use kardyn_render::AssetCache;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use kardyn_render::WindowHost;
use kardyn_script::{
    AnimationControlSpec, CharacterMoveOptionsSpec, ParticleBurstSpec, PointLightUpdateSpec,
    PostProcessUpdateSpec, ScriptCharacterMoveResult, ScriptEntityView, ScriptHost, ScriptRuntime,
    ScriptSnapshot, SlotLoad, SpawnEntitySpec,
};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime};
use thiserror::Error;

const MAX_LOG_HISTORY: usize = 2048;
const MAX_AUDIO_EVENT_HISTORY: usize = 4096;
const MAX_PARTICLES: usize = 1024;
const MAX_DEBUG_LINES: usize = 4096;
const MAX_HUD_ITEMS: usize = 256;

struct LiveParticle {
    profile: Option<Rc<kardyn_core::particles::ParticleProfile>>,
    tail_offset: Vec3,
    streak_seconds: f32,
    camera_space: bool,
    position: Vec3,
    velocity: Vec3,
    color: [f32; 4],
    color_end: [f32; 4],
    size_end: f32,
    size: f32,
    age: f32,
    lifetime: f32,
    gravity_scale: f32,
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("replay log mismatch: {0}")]
    ReplayMismatch(String),
    #[error("unknown entity '{0}'")]
    UnknownEntity(String),
    #[error("entity '{0}' has no dynamic/kinematic physics body for '{1}'")]
    ImmovableEntity(String, &'static str),
    #[error("invalid non-finite vector for '{0}'")]
    InvalidVector(&'static str),
    #[error("physics error on '{0}': {1}")]
    Physics(String, String),
}

struct TrailPoint {
    position: Vec3,
    age: f32,
}

type BonePose = (Vec3, Quat, Vec3);
type CachedBonePose = (EntityId, u64, Option<BonePose>);

struct EntityRecord {
    source_index: Option<usize>,
    combat: Option<Box<CombatState>>,
    emitter: Option<ParticleEmitterDesc>,
    emitter_credit: f64,
    trail: Option<TrailDesc>,
    trail_points: Vec<TrailPoint>,
    id: EntityId,
    name: String,
    tags: Vec<String>,
    parent: Option<String>,
    parent_bone: Option<String>,
    local_pos: Vec3,
    local_rot: Quat,
    local_scale: Vec3,
    static_pos: Vec3,
    static_rot: Quat,
    scale: Vec3,
    body_type: Option<BodyType>,
    collider: Option<ColliderDesc>,
    primitive: Option<RenderPrimitive>,
    color: [f32; 4],
    terrain: Option<Box<kardyn_core::terrain::TerrainDesc>>,
    render_size: [f32; 3],
    mesh_path: Option<String>,
    texture_path: Option<String>,
    normal_texture_path: Option<String>,
    metallic_roughness_texture_path: Option<String>,
    normal_scale: f32,
    emissive: [f32; 3],
    uv_rect: [f32; 4],
    metallic: f32,
    roughness: f32,
    camera_space: bool,
    cast_shadow: bool,
    alpha_mode: Option<AlphaMode>,
    alpha_cutoff: f32,
    double_sided: bool,
    animation: Option<AnimationState>,
    machine: Option<Box<animation::Machine>>,
    anim_epoch: u64,
    cached_bone_pose: Option<CachedBonePose>,
}

struct SimCore {
    scene: Scene,
    base_dir: PathBuf,
    camera: CameraDesc,
    shake_intensity: f32,
    shake_remaining: f32,
    shake_duration: f32,
    shake_offset: [f32; 3],
    post_process: PostProcessDesc,
    point_lights: Vec<PointLightDesc>,
    particles: Vec<LiveParticle>,
    debug_lines: Vec<DebugLine>,
    hud: Vec<HudItem>,
    menu: Option<kardyn_core::menu::Menu>,
    menu_action: Option<kardyn_core::menu::Action>,
    default_follow_offset_3d: [f32; 3],
    clock: SimClock,
    rng: DeterministicRng,
    allocator: EntityAllocator,
    entities: Vec<EntityRecord>,
    id_to_idx: HashMap<EntityId, usize>,
    name_to_idx: HashMap<String, usize>,
    tag_index: HashMap<String, Vec<usize>>,
    parent_idx: Vec<Option<usize>>,
    has_children: Vec<bool>,
    hierarchy_order: Vec<usize>,
    tile_visuals: Vec<TileVisualQuad>,
    physics: PhysicsWorld,
    navigation: navigation::Navigation,
    controls: third_person::Controls,
    assets: AssetCache,
    motion_meshes: HashMap<String, std::sync::Arc<kardyn_render::LoadedMesh>>,
    bone_meshes: HashMap<String, std::sync::Arc<kardyn_render::LoadedMesh>>,
    input: InputState,
    network_pending: Option<kardyn_script::network::SessionSnapshot>,
    network_active: kardyn_script::network::SessionSnapshot,
    network_input: Option<kardyn_script::network::LocalInput>,
    settings: Settings,
    localization: kardyn_core::localization::Localization,
    pending_rumble: Option<(f32, f32)>,
    has_replay: bool,
    is_test: bool,
    last_collisions: Vec<CollisionEvent>,
    total_collisions: usize,
    audio_events: Vec<AudioEvent>,
    pending_live_audio: Vec<AudioEvent>,
    audio_buses: AudioBusVolumes,
    audio_mixer: kardyn_core::audio::AudioMixerState,
    record_full_audio: bool,
    recorded_audio_events: Vec<AudioEvent>,
    persistent_state: BTreeMap<String, String>,
    storage: SaveStorage,
    pending_writes: Option<storage::PendingWrites>,
    inventories: Inventories,
    incoming: HashMap<EntityId, Vec3>,
    impacts: BTreeMap<String, kardyn_core::impacts::ImpactWatch>,
    components: kardyn_core::components::Components,
    events: kardyn_core::components::Events,
    pools: pool::Pools,
    save_slots: BTreeMap<String, SavedProgress>,
    scene_history: Option<SceneHistory>,
    pending_scene_transition: Option<String>,
    preload: Option<transitions::Preload>,
    persistent: BTreeSet<EntityId>,
    logs: Vec<String>,
    assertion_failure: Option<String>,
}

impl SimCore {
    fn read_slot(&self, path: &Path) -> std::result::Result<SavedProgress, SlotLoad> {
        self.pending_writes
            .as_ref()
            .and_then(|writes| writes.slot(path))
            .map_or_else(|| SavedProgress::read(path), |slot| Ok(slot.clone()))
    }

    fn commit_initialization(&mut self) -> Result<()> {
        if let Some(writes) = self.pending_writes.take() {
            writes
                .commit(|path| self.validate_slot_replacement(path))
                .context("failed to commit initialized storage")?;
        }
        Ok(())
    }

    fn validate_slot_replacement(&self, path: &Path) -> Result<()> {
        match SavedProgress::read(path) {
            Ok(old) if old.compatible(&self.inventories) => Ok(()),
            Err(SlotLoad::Missing) => Ok(()),
            _ => anyhow::bail!("slot cannot be replaced: {}", path.display()),
        }
    }

    fn motion(&self, rec: &EntityRecord) -> kardyn_physics::BodyState {
        if rec.body_type.is_some()
            && let Some(state) = self.physics.body_state(rec.id)
        {
            return state;
        }
        kardyn_physics::BodyState {
            position: rec.static_pos,
            rotation: rec.static_rot,
            linear_velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
        }
    }

    fn entity_view(&self, rec: &EntityRecord) -> ScriptEntityView {
        let motion = self.motion(rec);
        ScriptEntityView {
            name: rec.name.clone(),
            tags: rec.tags.clone(),
            position: motion.position.to_array(),
            rotation: motion.rotation.to_array(),
            linear_velocity: motion.linear_velocity.to_array(),
            angular_velocity: motion.angular_velocity.to_array(),
        }
    }

    fn update_camera_follow(&mut self) {
        if self.place_orbit() {
            return;
        }
        let Some(target_name) = self.camera.follow.clone() else {
            return;
        };
        let Some(&idx) = self.name_to_idx.get(&target_name) else {
            return;
        };
        let pos = {
            let rec = &self.entities[idx];
            if rec.body_type.is_some()
                && let Some(state) = self.physics.body_state(rec.id)
            {
                state.position
            } else {
                rec.static_pos
            }
        };
        match self.scene.scene.mode {
            PhysicsMode::Mode2D => {
                let off = Vec3::from_array(self.camera.follow_offset.unwrap_or([0.0, 0.0, 0.0]));
                self.camera.target = [pos.x + off.x, pos.y + off.y, 0.0];
                self.camera.position = [pos.x + off.x, pos.y + off.y, self.camera.position[2]];
            }
            PhysicsMode::Mode3D => {
                let off = Vec3::from_array(
                    self.camera
                        .follow_offset
                        .unwrap_or(self.default_follow_offset_3d),
                );
                self.camera.target = [pos.x, pos.y, pos.z];
                self.camera.position = [pos.x + off.x, pos.y + off.y, pos.z + off.z];
            }
        }
    }

    fn rebuild_hierarchy(&mut self) {
        let count = self.entities.len();
        self.parent_idx.clear();
        self.parent_idx.resize(count, None);
        self.has_children.clear();
        self.has_children.resize(count, false);
        self.hierarchy_order.clear();

        let mut any_parent = false;
        for (i, rec) in self.entities.iter().enumerate() {
            if let Some(parent_name) = rec.parent.as_deref()
                && let Some(&p_idx) = self.name_to_idx.get(parent_name)
                && p_idx != i
            {
                self.parent_idx[i] = Some(p_idx);
                self.has_children[p_idx] = true;
                any_parent = true;
            }
        }
        if !any_parent {
            return;
        }

        fn visit(
            idx: usize,
            parent_idx: &[Option<usize>],
            visited: &mut [bool],
            visiting: &mut [bool],
            order: &mut Vec<usize>,
        ) {
            if visited[idx] || visiting[idx] {
                return;
            }
            visiting[idx] = true;
            if let Some(p) = parent_idx[idx] {
                visit(p, parent_idx, visited, visiting, order);
                order.push(idx);
            }
            visiting[idx] = false;
            visited[idx] = true;
        }

        let mut visited = vec![false; count];
        let mut visiting = vec![false; count];
        for i in 0..count {
            if self.parent_idx[i].is_some() {
                visit(
                    i,
                    &self.parent_idx,
                    &mut visited,
                    &mut visiting,
                    &mut self.hierarchy_order,
                );
            }
        }
    }

    #[inline]
    fn maybe_sync_hierarchy_for(&mut self, idx: usize) {
        if !self.hierarchy_order.is_empty()
            && (self.parent_idx.get(idx).copied().flatten().is_some()
                || self.has_children.get(idx).copied().unwrap_or(false))
        {
            self.sync_hierarchy_transforms();
        }
    }

    fn push_log(&mut self, message: String) {
        if self.logs.len() >= MAX_LOG_HISTORY {
            self.logs.remove(0);
        }
        self.logs.push(message);
    }

    fn push_audio_event(&mut self, ev: AudioEvent) {
        if self.record_full_audio {
            self.recorded_audio_events.push(ev.clone());
        }
        if self.pending_live_audio.len() >= MAX_AUDIO_EVENT_HISTORY {
            self.pending_live_audio.remove(0);
        }
        self.pending_live_audio.push(ev.clone());
        if self.audio_events.len() >= MAX_AUDIO_EVENT_HISTORY {
            self.audio_events.remove(0);
        }
        self.audio_events.push(ev);
    }

    fn set_position_checked(&mut self, name: &str, pos: [f32; 3]) -> Result<(), RuntimeError> {
        if !pos.iter().all(|v| v.is_finite()) {
            return Err(RuntimeError::InvalidVector("set_position"));
        }
        let &idx = self
            .name_to_idx
            .get(name)
            .ok_or_else(|| RuntimeError::UnknownEntity(name.to_string()))?;
        let v = Vec3::from_array(pos);
        let has_parent = self.entities[idx].parent.is_some();
        if has_parent {
            self.entities[idx].local_pos = v;
        } else {
            let rec = &mut self.entities[idx];
            rec.local_pos = v;
            if rec.body_type.is_some() {
                self.physics
                    .set_position(rec.id, v)
                    .map_err(|e| RuntimeError::Physics(name.to_string(), e.to_string()))?;
            }
            rec.static_pos = v;
            self.controls.reset_motor(rec.id);
            if self.navigation.npc_state(rec.id).is_some() {
                self.navigation.movers.remove(&rec.id);
            }
            if let Some(state) = &mut rec.combat {
                state.recoil = [0.; 3];
            }
        }
        self.maybe_sync_hierarchy_for(idx);
        Ok(())
    }

    fn sync_hierarchy_transforms(&mut self) {
        if self.hierarchy_order.is_empty() {
            return;
        }
        for order_i in 0..self.hierarchy_order.len() {
            let idx = self.hierarchy_order[order_i];
            let Some(p_idx) = self.parent_idx[idx] else {
                continue;
            };
            let (p_pos, p_rot, p_scale) = {
                let p_rec = &self.entities[p_idx];
                if p_rec.parent.is_none()
                    && p_rec.body_type.is_some()
                    && let Some(state) = self.physics.body_state(p_rec.id)
                {
                    (state.position, state.rotation, p_rec.scale)
                } else {
                    (p_rec.static_pos, p_rec.static_rot, p_rec.scale)
                }
            };
            let (anchor_pos, anchor_rot, anchor_scale) = if let Some(bone_name) =
                self.entities[idx].parent_bone.as_deref()
                && let Some(mesh_rel) = self.entities[p_idx].mesh_path.as_deref()
            {
                let parent_id = self.entities[p_idx].id;
                let parent_epoch = self.entities[p_idx].anim_epoch;
                let bone_pose = if let Some((cached_pid, cached_epoch, cached_pose)) =
                    self.entities[idx].cached_bone_pose
                    && cached_pid == parent_id
                    && cached_epoch == parent_epoch
                {
                    cached_pose
                } else {
                    let loaded = if let Some(m) = self.bone_meshes.get(mesh_rel) {
                        Some(std::sync::Arc::clone(m))
                    } else {
                        let full = {
                            let p = Path::new(mesh_rel);
                            if p.is_absolute() {
                                p.to_path_buf()
                            } else {
                                self.base_dir.join(p)
                            }
                        };
                        if let Ok((_, loaded)) = self.assets.load_gltf(&full) {
                            self.bone_meshes
                                .insert(mesh_rel.to_string(), std::sync::Arc::clone(&loaded));
                            Some(loaded)
                        } else {
                            None
                        }
                    };
                    let pose = loaded.and_then(|m| {
                        m.evaluate_node_transform(
                            bone_name,
                            self.entities[p_idx].animation.as_ref(),
                        )
                    });
                    self.entities[idx].cached_bone_pose = Some((parent_id, parent_epoch, pose));
                    pose
                };
                if let Some((b_pos, b_rot, b_scale)) = bone_pose {
                    let eff_p_scale = p_scale * Vec3::from_array(self.entities[p_idx].render_size);
                    (
                        p_pos + p_rot * (b_pos * eff_p_scale),
                        (p_rot * b_rot).normalize(),
                        eff_p_scale * b_scale,
                    )
                } else {
                    (p_pos, p_rot, p_scale)
                }
            } else {
                (p_pos, p_rot, p_scale)
            };

            let rec = &mut self.entities[idx];
            let w_pos = anchor_pos + anchor_rot * (rec.local_pos * anchor_scale);
            let w_rot = (anchor_rot * rec.local_rot).normalize();
            let w_scale = anchor_scale * rec.local_scale;
            rec.static_pos = w_pos;
            rec.static_rot = w_rot;
            rec.scale = w_scale;
            if matches!(rec.body_type, Some(BodyType::Kinematic | BodyType::Static)) {
                let _ = self.physics.set_position(rec.id, w_pos);
                let _ = self.physics.set_rotation(rec.id, w_rot);
            }
        }
    }

    fn set_parent_by_name(
        &mut self,
        child: &str,
        parent: Option<&str>,
        bone: Option<&str>,
    ) -> bool {
        let Some(&c_idx) = self.name_to_idx.get(child) else {
            return false;
        };
        if self.entities[c_idx].body_type == Some(BodyType::Dynamic) {
            return false;
        }
        let Some(parent_name) = parent else {
            let rec = &mut self.entities[c_idx];
            rec.parent = None;
            rec.parent_bone = None;
            rec.cached_bone_pose = None;
            rec.local_pos = rec.static_pos;
            rec.local_rot = rec.static_rot;
            rec.local_scale = rec.scale;
            self.rebuild_hierarchy();
            return true;
        };
        if parent_name == child || !self.name_to_idx.contains_key(parent_name) {
            return false;
        }
        if let Some(b) = bone
            && b.trim().is_empty()
        {
            return false;
        }
        // Reject cycles by walking ancestors of the proposed parent.
        let mut cur = Some(parent_name.to_string());
        let mut hops = 0usize;
        while let Some(name) = cur {
            if name == child || hops > self.entities.len() {
                return false;
            }
            hops += 1;
            cur = self
                .name_to_idx
                .get(&name)
                .and_then(|&i| self.entities[i].parent.clone());
        }
        let rec = &mut self.entities[c_idx];
        rec.parent = Some(parent_name.to_string());
        rec.parent_bone = bone.map(|s| s.to_string());
        rec.cached_bone_pose = None;
        self.rebuild_hierarchy();
        self.sync_hierarchy_transforms();
        true
    }

    fn set_velocity_checked(&mut self, name: &str, vel: [f32; 3]) -> Result<(), RuntimeError> {
        if !vel.iter().all(|v| v.is_finite()) {
            return Err(RuntimeError::InvalidVector("set_velocity"));
        }
        let &idx = self
            .name_to_idx
            .get(name)
            .ok_or_else(|| RuntimeError::UnknownEntity(name.to_string()))?;
        let rec = &self.entities[idx];
        match rec.body_type {
            Some(BodyType::Dynamic | BodyType::Kinematic) => self
                .physics
                .set_linear_velocity(rec.id, Vec3::from_array(vel))
                .map_err(|e| RuntimeError::Physics(name.to_string(), e.to_string())),
            _ => Err(RuntimeError::ImmovableEntity(
                name.to_string(),
                "set_velocity",
            )),
        }
    }

    fn apply_impulse_checked(&mut self, name: &str, impulse: [f32; 3]) -> Result<(), RuntimeError> {
        if !impulse.iter().all(|v| v.is_finite()) {
            return Err(RuntimeError::InvalidVector("apply_impulse"));
        }
        let &idx = self
            .name_to_idx
            .get(name)
            .ok_or_else(|| RuntimeError::UnknownEntity(name.to_string()))?;
        let rec = &self.entities[idx];
        match rec.body_type {
            Some(BodyType::Dynamic) => self
                .physics
                .apply_impulse(rec.id, Vec3::from_array(impulse))
                .map_err(|e| RuntimeError::Physics(name.to_string(), e.to_string())),
            _ => Err(RuntimeError::ImmovableEntity(
                name.to_string(),
                "apply_impulse",
            )),
        }
    }

    fn set_angular_velocity_checked(
        &mut self,
        name: &str,
        angular_velocity: [f32; 3],
    ) -> Result<(), RuntimeError> {
        if !angular_velocity.iter().all(|v| v.is_finite()) {
            return Err(RuntimeError::InvalidVector("set_angular_velocity"));
        }
        let &idx = self
            .name_to_idx
            .get(name)
            .ok_or_else(|| RuntimeError::UnknownEntity(name.to_string()))?;
        let rec = &self.entities[idx];
        match rec.body_type {
            Some(BodyType::Dynamic | BodyType::Kinematic) => self
                .physics
                .set_angular_velocity(rec.id, Vec3::from_array(angular_velocity))
                .map_err(|e| RuntimeError::Physics(name.to_string(), e.to_string())),
            _ => Err(RuntimeError::ImmovableEntity(
                name.to_string(),
                "set_angular_velocity",
            )),
        }
    }

    fn apply_angular_impulse_checked(
        &mut self,
        name: &str,
        impulse: [f32; 3],
    ) -> Result<(), RuntimeError> {
        if !impulse.iter().all(|v| v.is_finite()) {
            return Err(RuntimeError::InvalidVector("apply_angular_impulse"));
        }
        let &idx = self
            .name_to_idx
            .get(name)
            .ok_or_else(|| RuntimeError::UnknownEntity(name.to_string()))?;
        let rec = &self.entities[idx];
        match rec.body_type {
            Some(BodyType::Dynamic) => self
                .physics
                .apply_angular_impulse(rec.id, Vec3::from_array(impulse))
                .map_err(|e| RuntimeError::Physics(name.to_string(), e.to_string())),
            _ => Err(RuntimeError::ImmovableEntity(
                name.to_string(),
                "apply_angular_impulse",
            )),
        }
    }

    fn spawn_dynamic_spec(&mut self, spec: SpawnEntitySpec) -> bool {
        if spec.name.trim().is_empty()
            || spec.name.contains("__col_")
            || spec.name.contains("__tile_")
            || self.name_to_idx.contains_key(&spec.name)
            || !spec.position.iter().all(|v| v.is_finite())
            || !spec.rotation_deg.iter().all(|v| v.is_finite())
            || !spec.linear_velocity.iter().all(|v| v.is_finite())
            || !spec.mass.is_finite()
            || spec.mass <= 0.0
            || !spec.friction.is_finite()
            || spec.friction < 0.0
            || !spec.restitution.is_finite()
        {
            return false;
        }
        let mode = self.scene.scene.mode;
        let mesh = if let Some(source) = &spec.mesh_source {
            let Some(render) = self
                .scene
                .entities
                .iter()
                .find(|entity| &entity.name == source)
                .and_then(|entity| entity.render.as_ref())
                .filter(|r| {
                    mode == PhysicsMode::Mode3D
                        && r.primitive == RenderPrimitive::Mesh
                        && r.mesh.is_some()
                })
            else {
                return false;
            };
            Some(render)
        } else {
            None
        };
        let shape_kind = spec.shape.as_deref().unwrap_or(match mode {
            PhysicsMode::Mode2D => "circle",
            PhysicsMode::Mode3D => "box",
        });

        let (collider_shape, render_prim, render_size) = match shape_kind {
            "box" => {
                let he = spec.half_extents.unwrap_or([0.5, 0.5, 0.5]);
                if !he.iter().all(|v| v.is_finite()) || he[0] <= 0.0 || he[1] <= 0.0 {
                    return false;
                }
                if mode == PhysicsMode::Mode3D && he[2] <= 0.0 {
                    return false;
                }
                (
                    ColliderShape::Box { half_extents: he },
                    RenderPrimitive::Box,
                    he,
                )
            }
            "circle" if mode == PhysicsMode::Mode2D => {
                let r = spec.radius.unwrap_or(0.4);
                if !r.is_finite() || r <= 0.0 {
                    return false;
                }
                (
                    ColliderShape::Circle { radius: r },
                    RenderPrimitive::Circle,
                    [r, r, r],
                )
            }
            "sphere" if mode == PhysicsMode::Mode3D => {
                let r = spec.radius.unwrap_or(0.4);
                if !r.is_finite() || r <= 0.0 {
                    return false;
                }
                (
                    ColliderShape::Sphere { radius: r },
                    RenderPrimitive::Sphere,
                    [r, r, r],
                )
            }
            "capsule" => {
                let r = spec.radius.unwrap_or(0.35);
                let hh = spec.half_height.unwrap_or(0.5);
                if !r.is_finite() || r <= 0.0 || !hh.is_finite() || hh <= 0.0 {
                    return false;
                }
                (
                    ColliderShape::Capsule {
                        radius: r,
                        half_height: hh,
                    },
                    RenderPrimitive::Capsule,
                    [r, hh, r],
                )
            }
            _ => return false,
        };

        if let Some(parent_name) = &spec.parent {
            if !self.name_to_idx.contains_key(parent_name) {
                return false;
            }
            if spec.body_type.as_deref() == Some("dynamic") {
                return false;
            }
        }
        if let Some(bone) = &spec.parent_bone
            && (bone.trim().is_empty() || spec.parent.is_none())
        {
            return false;
        }

        let transform = TransformDesc {
            position: spec.position,
            rotation_deg: spec.rotation_deg,
            scale: [1.0, 1.0, 1.0],
        };

        let id = self.allocator.spawn();
        let mut spawned_collider: Option<ColliderDesc> = None;
        let body_type = if let Some(bt_str) = &spec.body_type {
            let bt = match bt_str.as_str() {
                "static" => BodyType::Static,
                "kinematic" => BodyType::Kinematic,
                "dynamic" => BodyType::Dynamic,
                _ => {
                    self.allocator.despawn(id);
                    return false;
                }
            };
            let body = BodyDesc {
                body_type: bt,
                mass: spec.mass,
                friction: spec.friction,
                restitution: spec.restitution.clamp(0.0, 2.0),
                linear_velocity: spec.linear_velocity,
                angular_velocity: [0.0; 3],
                linear_damping: 0.02,
                angular_damping: 0.02,
                gravity_scale: 1.0,
                fixed_rotation: spec.fixed_rotation,
                ccd: spec.ccd,
            };
            let collider = ColliderDesc {
                shape: collider_shape,
                is_sensor: false,
                layer: spec.layer,
                mask: spec.mask,
            };
            if self
                .physics
                .add_entity(id, spec.name.clone(), &transform, &body, &collider)
                .is_err()
            {
                self.allocator.despawn(id);
                return false;
            }
            spawned_collider = Some(collider);
            Some(bt)
        } else {
            None
        };

        let tags = dedup_tags(&spec.tags);
        let idx = self.entities.len();
        self.id_to_idx.insert(id, idx);
        self.name_to_idx.insert(spec.name.clone(), idx);
        for tag in &tags {
            self.tag_index.entry(tag.clone()).or_default().push(idx);
        }
        let has_parent = spec.parent.is_some();
        self.entities.push(EntityRecord {
            source_index: None,
            combat: None,
            emitter: None,
            emitter_credit: 0.0,
            trail: None,
            trail_points: Vec::new(),
            id,
            name: spec.name,
            tags,
            parent: spec.parent,
            parent_bone: spec.parent_bone,
            local_pos: transform.position_vec(),
            local_rot: transform.rotation_quat(),
            local_scale: Vec3::ONE,
            static_pos: transform.position_vec(),
            static_rot: transform.rotation_quat(),
            scale: Vec3::ONE,
            body_type,
            collider: spawned_collider,
            primitive: Some(if mesh.is_some() {
                RenderPrimitive::Mesh
            } else {
                render_prim
            }),
            color: spec.color,
            terrain: None,
            render_size: mesh.map_or(render_size, |r| r.size.unwrap_or([1.0; 3])),
            mesh_path: mesh.and_then(|r| r.mesh.clone()),
            texture_path: None,
            normal_texture_path: None,
            metallic_roughness_texture_path: None,
            normal_scale: mesh.map_or(1.0, |r| r.normal_scale),
            emissive: [0.0; 3],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            metallic: 0.05,
            roughness: 0.55,
            camera_space: false,
            cast_shadow: mode == PhysicsMode::Mode3D,
            alpha_mode: None,
            alpha_cutoff: 0.5,
            double_sided: false,
            animation: None,
            machine: None,
            anim_epoch: 1,
            cached_bone_pose: None,
        });
        if has_parent {
            self.rebuild_hierarchy();
            self.sync_hierarchy_transforms();
        } else {
            self.parent_idx.push(None);
            self.has_children.push(false);
        }
        true
    }

    fn set_animation_control(&mut self, name: &str, spec: AnimationControlSpec) -> bool {
        if let Some(speed) = spec.speed
            && (!speed.is_finite() || speed < 0.0)
        {
            return false;
        }
        if let Some(bd) = spec.blend_duration
            && (!bd.is_finite() || bd < 0.0)
        {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let record = &mut self.entities[idx];
        let anim = record.animation.get_or_insert_with(AnimationState::default);
        let outgoing = anim.clone();

        let mut clip_changed = false;
        if let Some(clip) = spec.clip {
            let trimmed = clip.trim();
            let next_clip = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
            // An explicit clip hands control back to manual playback.
            record.machine = None;
            anim.machine = None;
            clip_changed = next_clip != anim.clip;
            if clip_changed {
                anim.mix = None;
            }
            anim.clip = next_clip;
        }
        if let Some(playing) = spec.playing {
            anim.playing = playing;
        }
        if let Some(looping) = spec.looping {
            anim.looping = looping;
        }
        if let Some(speed) = spec.speed {
            anim.speed = speed;
        }
        if spec.reset_time {
            anim.time = 0.0;
            if let Some(active) = &mut anim.machine {
                active.time_remainder = 0.;
            }
        }
        if clip_changed || spec.reset_time {
            if let Some(motion) = &mut anim.motion {
                motion.time_remainder = 0.;
                motion.events.clear();
                motion.delta = [0.; 3];
            }
            animation::blend_from(anim, outgoing, spec.blend_duration.unwrap_or_default());
        }
        record.anim_epoch = record.anim_epoch.wrapping_add(1);
        true
    }

    fn set_light_control(&mut self, name: &str, spec: PointLightUpdateSpec) -> bool {
        if name.trim().is_empty() {
            return false;
        }
        if let Some(p) = spec.position
            && !p.iter().all(|v| v.is_finite())
        {
            return false;
        }
        if let Some(c) = spec.color
            && (!c.iter().all(|v| v.is_finite()) || c.iter().any(|&v| v < 0.0))
        {
            return false;
        }
        if let Some(i) = spec.intensity
            && (!i.is_finite() || i < 0.0)
        {
            return false;
        }
        if let Some(r) = spec.range
            && (!r.is_finite() || r <= 0.0)
        {
            return false;
        }
        if let Some(Some(d)) = spec.direction
            && (!d.iter().all(|v| v.is_finite()) || Vec3::from_array(d).length_squared() < 1e-6)
        {
            return false;
        }
        if let Some(Some(c)) = spec.cone_deg
            && (!c.is_finite() || c <= 0.5 || c >= 179.0)
        {
            return false;
        }

        if let Some(existing) = self.point_lights.iter_mut().find(|l| l.name == name) {
            if let Some(p) = spec.position {
                existing.position = p;
            }
            if let Some(c) = spec.color {
                existing.color = c;
            }
            if let Some(i) = spec.intensity {
                existing.intensity = i;
            }
            if let Some(r) = spec.range {
                existing.range = r;
            }
            if let Some(d) = spec.direction {
                existing.direction = d;
            }
            if let Some(cd) = spec.cone_deg {
                existing.cone_deg = cd;
            }
            if let Some(sc) = spec.shadow_caster
                && existing.direction.is_some()
            {
                existing.shadow_caster = sc;
            }
            return true;
        }
        if self.point_lights.len() >= PointLightDesc::LIMIT {
            return false;
        }
        let direction = spec.direction.flatten();
        self.point_lights.push(PointLightDesc {
            name: name.to_string(),
            position: spec.position.unwrap_or([0.0, 2.0, 0.0]),
            color: spec.color.unwrap_or([1.0, 0.92, 0.80]),
            intensity: spec.intensity.unwrap_or(4.0),
            range: spec.range.unwrap_or(10.0),
            direction,
            cone_deg: spec.cone_deg.flatten(),
            shadow_caster: direction.is_some() && spec.shadow_caster.unwrap_or(false),
        });
        true
    }

    fn advance_effects(&mut self, dt: f32) {
        for idx in 0..self.entities.len() {
            let has_trail = self.entities[idx].trail.is_some();
            let has_active_emitter = self.entities[idx]
                .emitter
                .as_ref()
                .is_some_and(|d| d.enabled);
            if !has_trail && !has_active_emitter {
                continue;
            }
            let (pos, rot) = {
                let rec = &self.entities[idx];
                if rec.body_type.is_some()
                    && let Some(state) = self.physics.body_state(rec.id)
                {
                    (state.position, state.rotation)
                } else {
                    (rec.static_pos, rec.static_rot)
                }
            };
            let rec = &mut self.entities[idx];
            if let Some(desc) = &rec.trail {
                for point in &mut rec.trail_points {
                    point.age += dt;
                }
                rec.trail_points.retain(|p| p.age < desc.lifetime);
                if desc.enabled
                    && rec.trail_points.last().is_none_or(|p| {
                        p.position.distance(pos) >= desc.min_distance && p.position != pos
                    })
                {
                    if rec.trail_points.len() >= 4096 {
                        rec.trail_points.remove(0);
                    }
                    rec.trail_points.push(TrailPoint {
                        position: pos,
                        age: 0.0,
                    });
                }
            }
            let Some(desc) = rec.emitter.as_ref().filter(|d| d.enabled) else {
                continue;
            };
            rec.emitter_credit += f64::from(desc.rate) * f64::from(dt);
            let count = rec.emitter_credit.floor().min(MAX_PARTICLES as f64) as usize;
            rec.emitter_credit = rec.emitter_credit.fract();
            if count == 0 {
                continue;
            }
            let profile = desc.profile.clone().map(Rc::new);
            let base = Vec3::from_array(desc.velocity);
            for _ in 0..count {
                let jitter = Vec3::new(
                    self.rng.next_f32() * 2.0 - 1.0,
                    self.rng.next_f32() * 2.0 - 1.0,
                    self.rng.next_f32() * 2.0 - 1.0,
                );
                if self.particles.len() >= MAX_PARTICLES {
                    self.particles.remove(0);
                }
                let velocity = profile
                    .as_ref()
                    .and_then(|p| p.sample_cone(base, desc.spread, self.scene.scene.mode, jitter))
                    .unwrap_or_else(|| base + jitter * desc.spread);
                self.particles.push(LiveParticle {
                    profile: profile.clone(),
                    tail_offset: Vec3::ZERO,
                    streak_seconds: 0.0,
                    camera_space: false,
                    position: pos + rot * (Vec3::from_array(desc.offset) * rec.scale),
                    velocity: rot * velocity,
                    color: desc.color_start,
                    color_end: desc.color_end,
                    size: desc.size_start,
                    size_end: desc.size_end,
                    age: 0.0,
                    lifetime: desc.lifetime,
                    gravity_scale: desc.gravity_scale,
                });
            }
        }
    }

    fn trail_segments(&self) -> Vec<TrailSegment> {
        let mut segments = Vec::new();
        for rec in &self.entities {
            let Some(desc) = &rec.trail else {
                continue;
            };
            for (segment_index, pair) in rec.trail_points.windows(2).enumerate() {
                let fades: [f32; 2] = std::array::from_fn(|i| {
                    if segment_index == 0 && i == 0 {
                        0.0
                    } else {
                        (1.0 - pair[i].age / desc.lifetime).clamp(0.0, 1.0)
                    }
                });
                segments.push(TrailSegment {
                    start: pair[0].position.to_array(),
                    end: pair[1].position.to_array(),
                    widths: fades.map(|f| desc.width * f),
                    colors: std::array::from_fn(|i| {
                        std::array::from_fn(|c| {
                            let value = desc.color_end[c]
                                + (desc.color_start[c] - desc.color_end[c]) * fades[i];
                            if c == 3 { value * fades[i] } else { value }
                        })
                    }),
                });
            }
        }
        segments
    }

    fn spawn_particle_burst(&mut self, spec: ParticleBurstSpec) -> bool {
        if !spec.tail_offset.iter().all(|v| v.is_finite())
            || !spec.streak_seconds.is_finite()
            || spec.streak_seconds < 0.0
            || !spec.position.iter().all(|v| v.is_finite())
            || !spec.velocity.iter().all(|v| v.is_finite())
            || !spec.color.iter().all(|v| v.is_finite())
            || !spec.spread.is_finite()
            || spec.spread < 0.0
            || !spec.size.is_finite()
            || spec.size <= 0.0
            || !spec.lifetime.is_finite()
            || spec.lifetime <= 0.0
            || !spec.gravity_scale.is_finite()
            || spec
                .profile
                .as_ref()
                .is_some_and(|p| !p.is_valid_for(spec.velocity, spec.spread, self.scene.scene.mode))
        {
            return false;
        }
        let count = spec.count.clamp(1, 128) as usize;
        let base_pos = Vec3::from_array(spec.position);
        let base_vel = Vec3::from_array(spec.velocity);
        let is_2d = self.scene.scene.mode == PhysicsMode::Mode2D;
        let profile = spec.profile.map(Rc::new);

        for _ in 0..count {
            if self.particles.len() >= MAX_PARTICLES {
                self.particles.remove(0);
            }
            let rx = self.rng.next_f32() * 2.0 - 1.0;
            let ry = self.rng.next_f32() * 2.0 - 1.0;
            let rz = if is_2d {
                0.0
            } else {
                self.rng.next_f32() * 2.0 - 1.0
            };
            let magnitude = self.rng.next_f32();
            let life_jitter = 0.75 + self.rng.next_f32() * 0.5;
            let velocity = profile
                .as_ref()
                .and_then(|p| {
                    let samples = Vec3::new(rx, ry, magnitude * 2.0 - 1.0);
                    p.sample_cone(base_vel, spec.spread, self.scene.scene.mode, samples)
                })
                .unwrap_or_else(|| {
                    let jitter_dir = Vec3::new(rx, ry, rz).normalize_or(Vec3::Y);
                    base_vel + jitter_dir * (magnitude * spec.spread)
                });
            self.particles.push(LiveParticle {
                profile: profile.clone(),
                tail_offset: Vec3::from_array(spec.tail_offset),
                streak_seconds: spec.streak_seconds,
                camera_space: spec.camera_space,
                position: base_pos,
                velocity,
                color: spec.color,
                color_end: [spec.color[0], spec.color[1], spec.color[2], 0.0],
                size_end: spec.size * 0.45,
                size: spec.size,
                age: 0.0,
                lifetime: spec.lifetime * life_jitter,
                gravity_scale: spec.gravity_scale,
            });
        }
        true
    }

    fn compute_camera_ray(&self, norm_x: f32, norm_y: f32, aspect: f32) -> ([f32; 3], [f32; 3]) {
        let nx = if norm_x.is_finite() {
            norm_x.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let ny = if norm_y.is_finite() {
            norm_y.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let asp = if aspect.is_finite() && aspect > 1e-4 {
            aspect
        } else {
            4.0 / 3.0
        };
        let ndc_x = nx * 2.0 - 1.0;
        let ndc_y = 1.0 - ny * 2.0;

        match self.scene.scene.mode {
            PhysicsMode::Mode2D => {
                let half_h = self.camera.ortho_height * 0.5;
                let half_w = half_h * asp;
                let wx = self.camera.target[0] + ndc_x * half_w;
                let wy = self.camera.target[1] + ndc_y * half_h;
                ([wx, wy, 0.0], [0.0, 0.0, -1.0])
            }
            PhysicsMode::Mode3D => {
                let eye = Vec3::from_array(self.camera.position);
                let target = Vec3::from_array(self.camera.target);
                let up = Vec3::from_array(self.camera.up).normalize_or(Vec3::Y);
                let forward = (target - eye).normalize_or(-Vec3::Z);
                let right = forward.cross(up).normalize_or(Vec3::X);
                let cam_up = right.cross(forward).normalize_or(Vec3::Y);
                let tan_half = self.camera.tan_half_fov(asp);
                let dir =
                    (forward + right * (ndc_x * asp * tan_half) + cam_up * (ndc_y * tan_half))
                        .normalize_or(forward);
                (eye.to_array(), dir.to_array())
            }
        }
    }

    fn despawn_by_name(&mut self, name: &str) -> bool {
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let rec = self.entities.remove(idx);
        self.persistent.remove(&rec.id);
        self.navigation.forget_npc(rec.id);
        self.navigation.movers.remove(&rec.id);
        self.controls.forget(rec.id);
        self.impacts.remove(name);
        self.components.forget(rec.id);
        if rec.body_type.is_some() {
            let _ = self.physics.remove_entity(rec.id);
        }
        self.allocator.despawn(rec.id);
        for child in &mut self.entities {
            if child.parent.as_deref() == Some(name) {
                child.parent = None;
                child.parent_bone = None;
                child.local_pos = child.static_pos;
                child.local_rot = child.static_rot;
                child.local_scale = child.scale;
            }
        }
        let name_key = self.remove_entity_indices(idx, &rec);
        self.pools.on_entity_despawned(rec, name_key);
        true
    }

    fn snapshot(&self) -> WorldSnapshot {
        self.build_snapshot(true)
    }

    fn render_snapshot(&self) -> WorldSnapshot {
        self.build_snapshot(false)
    }

    fn build_snapshot(&self, include_history: bool) -> WorldSnapshot {
        let has_npcs = self.navigation.has_npcs();
        let mut entities = Vec::with_capacity(self.entities.len());
        for rec in &self.entities {
            let motion = self.motion(rec);
            entities.push(EntitySnapshot {
                npc: if has_npcs {
                    self.navigation.npc_state(rec.id).cloned().map(Box::new)
                } else {
                    None
                },
                combat: rec.combat.clone(),
                id: rec.id,
                name: rec.name.clone(),
                tags: rec.tags.clone(),
                position: motion.position.to_array(),
                rotation: motion.rotation.to_array(),
                scale: rec.scale.to_array(),
                linear_velocity: motion.linear_velocity.to_array(),
                angular_velocity: motion.angular_velocity.to_array(),
                heightfield: rec.collider.as_ref().and_then(|c| {
                    matches!(c.shape, ColliderShape::Heightfield { .. }).then(|| c.shape.clone())
                }),
                primitive: rec.primitive,
                color: rec.color,
                terrain: rec.terrain.clone(),
                render_size: rec.render_size,
                mesh_path: rec.mesh_path.clone(),
                texture_path: rec.texture_path.clone(),
                normal_texture_path: rec.normal_texture_path.clone(),
                metallic_roughness_texture_path: rec.metallic_roughness_texture_path.clone(),
                normal_scale: rec.normal_scale,
                emissive: rec.emissive,
                uv_rect: rec.uv_rect,
                metallic: rec.metallic,
                roughness: rec.roughness,
                camera_space: rec.camera_space,
                cast_shadow: rec.cast_shadow,
                alpha_mode: rec.alpha_mode,
                alpha_cutoff: rec.alpha_cutoff,
                double_sided: rec.double_sided,
                animation: rec.animation.clone(),
            });
        }

        let mut particles = Vec::with_capacity(self.particles.len());
        for p in &self.particles {
            let age = (p.age / p.lifetime).clamp(0.0, 1.0);
            let life_left = (1.0 - age).clamp(0.0, 1.0);
            let mut color =
                std::array::from_fn(|i| p.color_end[i] + (p.color[i] - p.color_end[i]) * life_left);
            let mut size = p.size_end + (p.size - p.size_end) * life_left;
            if let Some(profile) = &p.profile {
                if !profile.color_curve.is_empty() {
                    color = profile.color_at(age, p.color, p.color_end);
                }
                if !profile.size_curve.is_empty() {
                    size = profile.size_at(age, p.size, p.size_end);
                }
            }
            particles.push(ParticleSnapshot {
                tail_offset: (p.tail_offset - p.velocity * p.streak_seconds).to_array(),
                camera_space: p.camera_space,
                position: p.position.to_array(),
                color,
                size,
            });
        }

        let mut eff_camera = self.camera.clone();
        if self.shake_offset != [0.0; 3] {
            for i in 0..3 {
                eff_camera.position[i] += self.shake_offset[i];
                eff_camera.target[i] += self.shake_offset[i] * 0.5;
            }
        }

        WorldSnapshot {
            font: self.scene.scene.font.clone(),
            scene_name: self.scene.scene.name.clone(),
            mode: self.scene.scene.mode,
            tick: self.clock.tick(),
            elapsed_secs: self.clock.elapsed_secs(),
            background: self.scene.scene.background,
            camera: eff_camera,
            lighting: self.scene.lighting.clone().unwrap_or_default(),
            post_process: self.post_process.clone(),
            point_lights: self.point_lights.clone(),
            entities,
            tile_visuals: self.tile_visuals.clone(),
            particles,
            trails: self.trail_segments(),
            debug_lines: self.debug_lines.clone(),
            hud: {
                let mut items = self.hud.clone();
                if let Some(menu) = &self.menu {
                    items.push(HudItem::Menu {
                        state: Box::new(menu.clone()),
                    });
                }
                items
            },
            collisions: if include_history {
                self.last_collisions.clone()
            } else {
                Vec::new()
            },
            audio_events: if include_history {
                self.audio_events.clone()
            } else {
                Vec::new()
            },
            impacts: if include_history {
                self.impacts.clone()
            } else {
                Default::default()
            },
            components: if include_history {
                self.component_snapshot()
            } else {
                BTreeMap::new()
            },
            events: if include_history {
                self.events.clone()
            } else {
                Default::default()
            },
            persistent_entities: if include_history {
                self.persistent_names()
            } else {
                Vec::new()
            },
            inventories: if include_history {
                self.inventories.contents().clone()
            } else {
                BTreeMap::new()
            },
            state: if include_history {
                self.persistent_state.clone()
            } else {
                BTreeMap::new()
            },
            logs: if include_history {
                self.logs.clone()
            } else {
                Vec::new()
            },
        }
    }
}

impl ScriptHost for SimCore {
    fn network_snapshot(&self) -> kardyn_script::network::SessionSnapshot {
        self.network_active.clone()
    }
    fn network_submit_input(&mut self, input: kardyn_script::network::LocalInput) -> bool {
        if !self.network_active.online || !input.valid() {
            return false;
        }
        self.network_input = Some(input);
        true
    }
    fn tick(&self) -> u64 {
        self.clock.tick()
    }

    fn dt(&self) -> f32 {
        self.clock.fixed_dt()
    }

    fn elapsed_secs(&self) -> f64 {
        self.clock.elapsed_secs()
    }

    fn has_replay(&self) -> bool {
        self.has_replay
    }

    fn is_test(&self) -> bool {
        self.is_test
    }

    fn get_entity(&self, name: &str) -> Option<ScriptEntityView> {
        let &idx = self.name_to_idx.get(name)?;
        Some(self.entity_view(&self.entities[idx]))
    }

    fn list_entities(&self) -> Vec<ScriptEntityView> {
        self.entities.iter().map(|r| self.entity_view(r)).collect()
    }

    fn find_by_tag(&self, tag: &str) -> Vec<ScriptEntityView> {
        let Some(indices) = self.tag_index.get(tag) else {
            return Vec::new();
        };
        indices
            .iter()
            .filter_map(|&idx| self.entities.get(idx))
            .map(|r| self.entity_view(r))
            .collect()
    }

    fn set_position(&mut self, name: &str, pos: [f32; 3]) -> bool {
        self.set_position_checked(name, pos).is_ok()
    }

    fn set_rotation_deg(&mut self, name: &str, rot_deg: [f32; 3]) -> bool {
        if !rot_deg.iter().all(|v| v.is_finite()) {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let q = Quat::from_euler(
            glam::EulerRot::XYZ,
            rot_deg[0].to_radians(),
            rot_deg[1].to_radians(),
            rot_deg[2].to_radians(),
        );
        let rec = &mut self.entities[idx];
        rec.local_rot = q;
        if rec.parent.is_none() {
            rec.static_rot = q;
            if rec.body_type.is_some() {
                let _ = self.physics.set_rotation(rec.id, q);
            }
        }
        self.maybe_sync_hierarchy_for(idx);
        true
    }

    fn set_scale(&mut self, name: &str, scale: [f32; 3]) -> bool {
        if !scale.iter().all(|v| v.is_finite() && *v > 0.0) {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let sv = Vec3::from_array(scale);
        let rec = &mut self.entities[idx];
        rec.local_scale = sv;
        if rec.parent.is_none() {
            rec.scale = sv;
        }
        self.maybe_sync_hierarchy_for(idx);
        true
    }

    fn set_color(&mut self, name: &str, color: [f32; 4]) -> bool {
        if !color.iter().all(|v| v.is_finite()) {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        self.entities[idx].color = color;
        true
    }

    fn set_emissive(&mut self, name: &str, emissive: [f32; 3]) -> bool {
        if !emissive.iter().all(|v| v.is_finite() && *v >= 0.0) {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        self.entities[idx].emissive = emissive;
        true
    }

    fn set_velocity(&mut self, name: &str, vel: [f32; 3]) -> bool {
        self.set_velocity_checked(name, vel).is_ok()
    }

    fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) -> bool {
        self.apply_impulse_checked(name, impulse).is_ok()
    }

    fn set_angular_velocity(&mut self, name: &str, angular_velocity: [f32; 3]) -> bool {
        self.set_angular_velocity_checked(name, angular_velocity)
            .is_ok()
    }

    fn apply_angular_impulse(&mut self, name: &str, impulse: [f32; 3]) -> bool {
        self.apply_angular_impulse_checked(name, impulse).is_ok()
    }

    fn spawn_entity(&mut self, spec: SpawnEntitySpec) -> bool {
        self.spawn_dynamic_spec(spec)
    }

    fn despawn_entity(&mut self, name: &str) -> bool {
        self.despawn_by_name(name)
    }

    fn set_parent(&mut self, child: &str, parent: Option<&str>, bone: Option<&str>) -> bool {
        self.set_parent_by_name(child, parent, bone)
    }

    fn set_camera_fov(&mut self, degrees: f32) {
        if self.scene.scene.mode == PhysicsMode::Mode3D && degrees > 1.0 && degrees < 179.0 {
            self.camera.fov_deg = degrees;
        }
    }

    fn set_camera(&mut self, pos: [f32; 3], target: [f32; 3], ortho_height: Option<f32>) {
        let pos_ok = pos.iter().all(|v| v.is_finite());
        let target_ok = target.iter().all(|v| v.is_finite());
        if pos_ok && target_ok {
            let valid_3d = self.scene.scene.mode != PhysicsMode::Mode3D
                || (Vec3::from_array(pos) - Vec3::from_array(target)).length_squared() >= 1e-6;
            if valid_3d {
                self.controls.reset_camera();
                self.camera.position = pos;
                self.camera.target = target;
            }
        }
        if let Some(h) = ortho_height
            && h.is_finite()
            && h > 0.0
        {
            self.camera.ortho_height = h;
        }
    }

    fn shake_camera(&mut self, intensity: f32, duration: f32) {
        if intensity.is_finite() && intensity > 0.0 && duration.is_finite() && duration > 0.0 {
            self.shake_intensity = self.shake_intensity.max(intensity.min(5.0));
            self.shake_duration = duration.min(10.0);
            self.shake_remaining = self.shake_remaining.max(self.shake_duration);
        }
    }

    fn set_post_process(&mut self, spec: PostProcessUpdateSpec) {
        if let Some(t) = spec.tonemap {
            self.post_process.tonemap = t;
        }
        if let Some(e) = spec.exposure
            && e.is_finite()
            && e > 0.0
        {
            self.post_process.exposure = e;
        }
        if let Some(bi) = spec.bloom_intensity
            && bi.is_finite()
            && bi >= 0.0
        {
            self.post_process.bloom_intensity = bi;
        }
        if let Some(bt) = spec.bloom_threshold
            && bt.is_finite()
            && bt >= 0.0
        {
            self.post_process.bloom_threshold = bt;
        }
        if let Some(v) = spec.contact_shadows
            && (0.0..=1.0).contains(&v)
        {
            self.post_process.contact_shadows = v;
        }
        if let Some(decals) = spec.decals
            && decals.len() <= kardyn_core::scene::Decal::LIMIT
            && decals.iter().all(|d| d.valid())
        {
            self.post_process.decals = decals;
        }
        if let Some(si) = spec.ssao_intensity
            && si.is_finite()
            && (0.0..=3.0).contains(&si)
        {
            self.post_process.ssao_intensity = si;
        }
        if let Some(sr) = spec.ssao_radius
            && sr.is_finite()
            && sr > 0.0
        {
            self.post_process.ssao_radius = sr;
        }
        if let Some(fc) = spec.fog_color {
            match fc {
                Some(rgb) if rgb.iter().all(|v| v.is_finite() && *v >= 0.0) => {
                    self.post_process.fog_color = Some(rgb);
                }
                None => self.post_process.fog_color = None,
                _ => {}
            }
        }
        if let Some(fs) = spec.fog_start
            && fs.is_finite()
            && fs >= 0.0
        {
            self.post_process.fog_start = fs;
        }
        if let Some(fe) = spec.fog_end
            && fe.is_finite()
            && fe > self.post_process.fog_start
        {
            self.post_process.fog_end = fe;
        }
    }

    fn save_slot(&mut self, slot: &str) -> bool {
        let Some(clean) = sanitize_slot_name(slot) else {
            return false;
        };
        let saved = self.progress();
        if !saved.valid_state() {
            return false;
        }
        if let Some(dir) = self.storage.directory(&self.base_dir) {
            let save = || -> Result<()> {
                storage::recover(&dir)?;
                let target = storage::Target::Slot(clean.clone());
                let path = target.path(&dir)?;
                storage::regular_file_exists(&path)?;
                // Protect unreadable and newer saves even if a script skips loadSlot.
                let replace = match self.read_slot(&path) {
                    Ok(old) if old.compatible(&self.inventories) => true,
                    Err(SlotLoad::Missing) => false,
                    _ => anyhow::bail!("slot cannot be replaced: {}", path.display()),
                };
                if let Some(writes) = &mut self.pending_writes {
                    writes.stage_slot(&dir, target, saved, replace)
                } else {
                    let data = serde_json::to_vec_pretty(&saved)?;
                    storage::write(&dir, target, &data, replace, |path| {
                        self.validate_slot_replacement(path)
                    })
                }
            };
            if let Err(error) = save() {
                eprintln!("[save] failed to write slot {clean}: {error}");
                return false;
            }
        } else {
            self.save_slots.insert(clean, saved);
        }
        true
    }

    fn load_slot(&mut self, slot: &str) -> bool {
        self.load_slot_status(slot) == SlotLoad::Loaded
    }

    fn load_slot_status(&mut self, slot: &str) -> SlotLoad {
        let Some(clean) = sanitize_slot_name(slot) else {
            return SlotLoad::Invalid;
        };
        // A file may have been replaced or damaged since the last successful save.
        let saved = if let Some(dir) = self.storage.directory(&self.base_dir) {
            let path = storage::recover(&dir)
                .and_then(|()| storage::Target::Slot(clean).path(&dir))
                .and_then(|path| storage::regular_file_exists(&path).map(|_| path));
            let Ok(path) = path else {
                return SlotLoad::Unavailable;
            };
            match self.read_slot(&path) {
                Ok(progress) => progress,
                Err(status) => return status,
            }
        } else {
            let Some(progress) = self.save_slots.get(&clean) else {
                return SlotLoad::Missing;
            };
            progress.clone()
        };
        if self.restore_progress(&saved) {
            SlotLoad::Loaded
        } else {
            SlotLoad::Invalid
        }
    }

    fn debug_clear(&mut self) {
        self.debug_lines.clear();
    }

    fn debug_line(&mut self, start: [f32; 3], end: [f32; 3], color: [f32; 4]) {
        if self.debug_lines.len() < MAX_DEBUG_LINES
            && start.iter().all(|v| v.is_finite())
            && end.iter().all(|v| v.is_finite())
            && color.iter().all(|v| v.is_finite())
        {
            self.debug_lines.push(DebugLine { start, end, color });
        }
    }

    fn debug_box(&mut self, center: [f32; 3], half_extents: [f32; 3], color: [f32; 4]) {
        if !center.iter().all(|v| v.is_finite())
            || !half_extents.iter().all(|v| v.is_finite())
            || !color.iter().all(|v| v.is_finite())
        {
            return;
        }
        let [cx, cy, cz] = center;
        let [hx, hy, hz] = half_extents;
        let c = [
            [cx - hx, cy - hy, cz - hz],
            [cx + hx, cy - hy, cz - hz],
            [cx + hx, cy + hy, cz - hz],
            [cx - hx, cy + hy, cz - hz],
            [cx - hx, cy - hy, cz + hz],
            [cx + hx, cy - hy, cz + hz],
            [cx + hx, cy + hy, cz + hz],
            [cx - hx, cy + hy, cz + hz],
        ];
        let edges = [
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (4, 5),
            (5, 6),
            (6, 7),
            (7, 4),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];
        for (a, b) in edges {
            self.debug_line(c[a], c[b], color);
        }
    }

    fn debug_sphere(&mut self, center: [f32; 3], radius: f32, color: [f32; 4]) {
        if !center.iter().all(|v| v.is_finite())
            || !radius.is_finite()
            || radius <= 0.0
            || !color.iter().all(|v| v.is_finite())
        {
            return;
        }
        let [cx, cy, cz] = center;
        let segs = 16;
        for i in 0..segs {
            let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
            let (s0, c0) = (a0.sin() * radius, a0.cos() * radius);
            let (s1, c1) = (a1.sin() * radius, a1.cos() * radius);
            self.debug_line([cx + c0, cy, cz + s0], [cx + c1, cy, cz + s1], color);
            self.debug_line([cx + c0, cy + s0, cz], [cx + c1, cy + s1, cz], color);
            self.debug_line([cx, cy + c0, cz + s0], [cx, cy + c1, cz + s1], color);
        }
    }

    fn move_third_person(&mut self, name: &str, input: MotorInput) -> Option<Motion> {
        self.drive(name, input)
    }
    fn orbit_camera(&mut self, name: &str, input: OrbitInput) -> Option<OrbitView> {
        self.aim_orbit(name, input)
    }

    fn move_character(
        &mut self,
        name: &str,
        delta: [f32; 3],
        options: CharacterMoveOptionsSpec,
    ) -> Option<ScriptCharacterMoveResult> {
        if !delta.iter().all(|v| v.is_finite()) {
            return None;
        }
        let &idx = self.name_to_idx.get(name)?;
        let rec = &mut self.entities[idx];
        rec.body_type?;
        let mut capsule_half_height = None;
        if rec.body_type == Some(BodyType::Kinematic)
            && let Some(ColliderDesc {
                shape:
                    ColliderShape::Capsule {
                        radius,
                        half_height,
                    },
                ..
            }) = &mut rec.collider
        {
            if let Some(next) = options.capsule_half_height
                && next != *half_height
                && self
                    .physics
                    .resize_capsule(rec.id, *radius, *half_height, next)
                    .ok()?
            {
                *half_height = next;
                if rec.primitive == Some(RenderPrimitive::Capsule) {
                    rec.render_size[1] = next;
                }
            }
            capsule_half_height = Some(*half_height);
        }
        let phys_opts = CharacterMoveOptions {
            max_slope_deg: options.max_slope_deg,
            step_height: options.step_height,
            skin_width: options.skin_width,
            max_slides: options.max_slides,
        };
        let res = self
            .physics
            .move_character(rec.id, Vec3::from_array(delta), phys_opts)
            .ok()?;
        rec.static_pos = res.position;
        if rec.parent.is_none() {
            rec.local_pos = res.position;
        }
        self.maybe_sync_hierarchy_for(idx);
        Some(ScriptCharacterMoveResult {
            capsule_half_height,
            position: res.position.to_array(),
            grounded: res.grounded,
            hit_wall: res.hit_wall,
            hit_ceiling: res.hit_ceiling,
            ground_normal: res.ground_normal.to_array(),
        })
    }

    fn play_sound(&mut self, clip: String, volume: f32, pitch: f32) {
        self.play_sound_on_bus(clip, volume, pitch, None);
    }

    fn play_sound_on_bus(&mut self, clip: String, volume: f32, pitch: f32, bus: Option<&str>) {
        if !volume.is_finite() || !pitch.is_finite() {
            return;
        }
        let target_bus = match bus {
            None => AudioBus::Sfx,
            Some(name) => match AudioBus::parse_sub_bus(name) {
                Some(b) => b,
                None => return,
            },
        };
        self.push_audio_event(AudioEvent::one_shot_on_bus(
            self.clock.tick(),
            clip,
            volume,
            pitch,
            target_bus,
        ));
    }

    fn play_sound_at(
        &mut self,
        clip: String,
        position: [f32; 3],
        volume: f32,
        pitch: f32,
        max_distance: f32,
        radius: f32,
    ) {
        self.play_sound_at_on_bus(clip, position, volume, pitch, max_distance, radius, None);
    }

    fn play_sound_at_on_bus(
        &mut self,
        clip: String,
        position: [f32; 3],
        volume: f32,
        pitch: f32,
        max_distance: f32,
        radius: f32,
        bus: Option<&str>,
    ) {
        if !position.iter().all(|v| v.is_finite()) || !volume.is_finite() || !pitch.is_finite() {
            return;
        }
        let target_bus = match bus {
            None => AudioBus::Sfx,
            Some(name) => match AudioBus::parse_sub_bus(name) {
                Some(b) => b,
                None => return,
            },
        };
        let (pan, atten) = kardyn_core::audio::spatial_with_radius(
            position,
            self.camera.position,
            self.camera.target,
            self.camera.up,
            if max_distance.is_finite() && max_distance > 0.0 {
                max_distance
            } else {
                20.0
            },
            radius,
        );
        let eff_vol = (volume.max(0.0) * atten).clamp(0.0, 2.0);
        if eff_vol <= 1e-4 {
            return;
        }
        self.push_audio_event(AudioEvent {
            tick: self.clock.tick(),
            clip,
            volume: eff_vol,
            pitch,
            pan,
            position: Some(position),
            looping: false,
            is_music: false,
            fade_secs: 0.0,
            bus_change: None,
            bus: (target_bus != AudioBus::Sfx).then_some(target_bus),
            mixer_command: None,
        });
    }

    fn play_music(&mut self, clip: String, volume: f32, looping: bool, pitch: f32, fade_secs: f32) {
        if !volume.is_finite() || !pitch.is_finite() {
            return;
        }
        self.push_audio_event(AudioEvent {
            tick: self.clock.tick(),
            clip,
            volume: volume.clamp(0.0, 2.0),
            pitch: pitch.clamp(0.125, 8.0),
            pan: 0.0,
            position: None,
            looping,
            is_music: true,
            fade_secs: if fade_secs.is_finite() {
                fade_secs.max(0.)
            } else {
                0.
            },
            bus_change: None,
            bus: None,
            mixer_command: None,
        });
    }

    fn stop_music(&mut self, fade_secs: f32) {
        self.push_audio_event(AudioEvent {
            tick: self.clock.tick(),
            clip: String::new(),
            volume: 0.0,
            pitch: 1.0,
            pan: 0.0,
            position: None,
            looping: false,
            is_music: true,
            fade_secs: if fade_secs.is_finite() {
                fade_secs.max(0.)
            } else {
                0.
            },
            bus_change: None,
            bus: None,
            mixer_command: None,
        });
    }

    fn transition_music(&mut self, spec: kardyn_core::audio::MusicTransitionSpec) -> bool {
        if !spec.validate() {
            return false;
        }
        if !self.scene.audio.iter().any(|c| c.name == spec.clip) {
            return false;
        }
        self.push_audio_event(AudioEvent::music_transition(self.clock.tick(), spec));
        true
    }

    fn set_audio_bus_volume(&mut self, bus: &str, volume: f32) -> bool {
        self.set_audio_bus_volume_ramp(bus, volume, 0.0)
    }

    fn set_audio_bus_volume_ramp(&mut self, bus: &str, volume: f32, fade_secs: f32) -> bool {
        let Some(bus) = AudioBus::parse(bus) else {
            return false;
        };
        if !kardyn_core::audio::is_valid_audio_ramp_secs(fade_secs) {
            return false;
        }
        if !self.audio_buses.set(bus, volume) {
            return false;
        }
        self.push_audio_event(AudioEvent::bus_volume_ramp(
            self.clock.tick(),
            bus,
            self.audio_buses.get(bus),
            fade_secs,
        ));
        true
    }

    fn get_audio_bus_volume(&self, bus: &str) -> f32 {
        AudioBus::parse(bus)
            .map(|b| self.audio_buses.get(b))
            .unwrap_or(1.0)
    }

    fn set_audio_bus_filter(&mut self, bus: &str, spec: kardyn_core::audio::BusFilterSpec) -> bool {
        let Some(bus) = AudioBus::parse(bus) else {
            return false;
        };
        if !self.audio_mixer.set_filter(bus, spec) {
            return false;
        }
        self.push_audio_event(AudioEvent::bus_filter(self.clock.tick(), bus, spec));
        true
    }

    fn get_audio_bus_filter(&self, bus: &str) -> kardyn_core::audio::BusFilterSpec {
        AudioBus::parse(bus)
            .map(|b| self.audio_mixer.get_filter(b))
            .unwrap_or_default()
    }

    fn set_audio_bus_send(&mut self, bus: &str, level: f32, fade_secs: f32) -> bool {
        let Some(bus) = AudioBus::parse_sub_bus(bus) else {
            return false;
        };
        if !self.audio_mixer.set_send(bus, level, fade_secs) {
            return false;
        }
        self.push_audio_event(AudioEvent::bus_send(
            self.clock.tick(),
            bus,
            level,
            fade_secs,
        ));
        true
    }

    fn get_audio_bus_send(&self, bus: &str) -> f32 {
        AudioBus::parse_sub_bus(bus)
            .map(|b| self.audio_mixer.get_send(b))
            .unwrap_or(0.0)
    }

    fn set_audio_aux_effect(&mut self, spec: kardyn_core::audio::AuxEffectSpec) -> bool {
        if !self.audio_mixer.set_aux_effect(spec) {
            return false;
        }
        self.push_audio_event(AudioEvent::aux_effect(self.clock.tick(), spec));
        true
    }

    fn get_audio_aux_effect(&self) -> kardyn_core::audio::AuxEffectSpec {
        self.audio_mixer.get_aux_effect()
    }

    fn preload_scene(&mut self, path: String) -> bool {
        self.prepare_scene(path)
    }

    fn set_persistent(&mut self, name: &str, enabled: bool) -> bool {
        self.mark_persistent(name, enabled)
    }

    fn load_scene(&mut self, relative_path: String) -> bool {
        if self
            .preload
            .as_ref()
            .is_some_and(|p| p.matches(&relative_path))
        {
            self.pending_scene_transition = Some(relative_path);
            return true;
        }
        if relative_path.trim().is_empty() {
            return false;
        }
        let candidate = self.base_dir.join(&relative_path);
        let exists = self.scene_history.as_ref().map_or_else(
            || candidate.is_file(),
            |history| history.request(&candidate),
        );
        if !exists {
            return false;
        }
        self.pending_scene_transition = Some(relative_path);
        true
    }

    fn state_get(&self, key: &str) -> Option<String> {
        self.persistent_state.get(key).cloned()
    }

    fn state_set(&mut self, key: String, json_value: String) {
        if !key.is_empty()
            && (self.persistent_state.len() < 1024 || self.persistent_state.contains_key(&key))
        {
            self.persistent_state.insert(key, json_value);
        }
    }

    fn state_delete(&mut self, key: &str) -> bool {
        self.persistent_state.remove(key).is_some()
    }

    fn state_keys(&self) -> Vec<String> {
        self.persistent_state.keys().cloned().collect()
    }

    fn state_clear(&mut self) {
        self.persistent_state.clear();
    }

    fn set_animation_motion(&mut self, name: &str, spec: Option<MotionSpec>) -> bool {
        self.configure_motion(name, spec)
    }
    fn animation_events(&self, name: &str) -> Vec<AnimationEvent> {
        self.motion_state(name)
            .map(|m| m.events.clone())
            .unwrap_or_default()
    }
    fn root_motion(&self, name: &str) -> Option<[f32; 3]> {
        self.motion_state(name)
            .filter(|m| m.spec.root.is_some())
            .map(|m| m.delta)
    }
    fn animation_state(&self, name: &str) -> Option<String> {
        let anim = self.entities[*self.name_to_idx.get(name)?]
            .animation
            .as_ref()?;
        Some(anim.machine.as_ref()?.state.clone())
    }

    fn set_animation_parameter(&mut self, name: &str, key: &str, value: Parameter) -> bool {
        self.name_to_idx
            .get(name)
            .and_then(|&idx| self.entities[idx].animation.as_mut())
            .and_then(|a| a.machine.as_mut())
            .is_some_and(|m| m.set(key, value))
    }

    fn animation_mix(&mut self, name: &str, command: kardyn_script::MixControl) -> bool {
        self.control_mix(name, command)
    }

    fn set_ik(&mut self, name: &str, chains: Vec<kardyn_core::ik::Chain>) -> bool {
        self.replace_ik(name, chains)
    }

    fn set_animation(&mut self, name: &str, spec: AnimationControlSpec) -> bool {
        self.set_animation_control(name, spec)
    }

    fn set_light(&mut self, name: &str, spec: PointLightUpdateSpec) -> bool {
        self.set_light_control(name, spec)
    }

    fn set_emitter(&mut self, name: &str, spec: Option<ParticleEmitterDesc>) -> bool {
        if spec
            .as_ref()
            .is_some_and(|d| !d.is_valid_for(self.scene.scene.mode))
        {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        self.entities[idx].emitter = spec;
        self.entities[idx].emitter_credit = 0.0;
        true
    }
    fn set_trail(&mut self, name: &str, spec: Option<TrailDesc>) -> bool {
        if spec.as_ref().is_some_and(|d| !d.is_valid()) {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        self.entities[idx].trail = spec;
        self.entities[idx].trail_points.clear();
        true
    }
    fn spawn_particles(&mut self, spec: ParticleBurstSpec) -> bool {
        self.spawn_particle_burst(spec)
    }

    fn set_menu(&mut self, mut menu: Option<kardyn_core::menu::Menu>) -> bool {
        if let Some(state) = &mut menu {
            state.sync_scale(&self.input);
        }
        self.menu = menu;
        self.menu_action = None;
        true
    }

    fn menu_action(&self) -> Option<kardyn_core::menu::Action> {
        self.menu_action.clone()
    }

    fn is_paused(&self) -> bool {
        self.menu.as_ref().is_some_and(|menu| menu.paused())
    }

    fn hud_clear(&mut self) {
        self.hud.clear();
    }

    fn hud_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        if self.hud.len() < MAX_HUD_ITEMS
            && x.is_finite()
            && y.is_finite()
            && w.is_finite()
            && h.is_finite()
            && color.iter().all(|v| v.is_finite())
        {
            self.hud.push(HudItem::Rect { x, y, w, h, color });
        }
    }

    fn hud_panel(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill_color: [f32; 4],
        border_color: [f32; 4],
        border_px: f32,
    ) {
        self.hud_rounded_panel(x, y, w, h, fill_color, border_color, border_px, 0.);
    }

    fn hud_rounded_panel(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill_color: [f32; 4],
        border_color: [f32; 4],
        border_px: f32,
        roundness: f32,
    ) {
        if self.hud.len() < MAX_HUD_ITEMS
            && x.is_finite()
            && y.is_finite()
            && w.is_finite()
            && h.is_finite()
            && border_px.is_finite()
            && roundness.is_finite()
            && fill_color.iter().all(|v| v.is_finite())
            && border_color.iter().all(|v| v.is_finite())
        {
            self.hud.push(HudItem::Panel {
                x,
                y,
                w,
                h,
                fill_color,
                border_color,
                border_px: border_px.clamp(0.0, 24.0),
                // Square panels omit this field on the wire, so canonicalize -0.
                roundness: if roundness <= 0.0 {
                    0.0
                } else {
                    roundness.min(0.5)
                },
            });
        }
    }

    fn hud_bar(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        value: f32,
        bg: [f32; 4],
        fill: [f32; 4],
    ) {
        if self.hud.len() < MAX_HUD_ITEMS
            && x.is_finite()
            && y.is_finite()
            && w.is_finite()
            && h.is_finite()
            && value.is_finite()
            && bg.iter().all(|v| v.is_finite())
            && fill.iter().all(|v| v.is_finite())
        {
            self.hud.push(HudItem::Bar {
                x,
                y,
                w,
                h,
                value: value.clamp(0.0, 1.0),
                bg_color: bg,
                fill_color: fill,
            });
        }
    }

    fn hud_text(&mut self, x: f32, y: f32, text: String, scale: f32, color: [f32; 4], align: &str) {
        if self.hud.len() < MAX_HUD_ITEMS
            && x.is_finite()
            && y.is_finite()
            && scale.is_finite()
            && scale > 0.0
            && color.iter().all(|v| v.is_finite())
        {
            self.hud.push(HudItem::Text {
                x,
                y,
                text,
                scale,
                color,
                align: TextAlign::parse(align),
            });
        }
    }

    fn bind_action(&mut self, name: String, keys: Vec<String>) -> bool {
        self.input.bind_action(name, keys)
    }
    fn define_input_profile(
        &mut self,
        name: String,
        bindings: kardyn_core::input::ActionBindings,
    ) -> bool {
        self.input.define_profile(name, bindings)
    }
    fn switch_input_profile(&mut self, name: &str) -> bool {
        self.input.switch_profile(name)
    }
    fn rebind_input_profile(&mut self, profile: &str, action: String, keys: Vec<String>) -> bool {
        self.input.rebind_profile(profile, action, keys)
    }
    fn active_input_profile(&self) -> String {
        self.input.active_profile().into()
    }
    fn input_profile_names(&self) -> Vec<String> {
        self.input.profile_names()
    }
    fn export_input_profiles(&self) -> String {
        self.input.export_profiles()
    }
    fn import_input_profiles(&mut self, json: &str) -> bool {
        self.input.import_profiles(json)
    }
    fn action_state(&self, name: &str) -> (bool, bool) {
        self.input.action_state(name)
    }
    fn rumble(&mut self, strength: f32, seconds: f32) {
        if !self.has_replay
            && !self.is_test
            && strength.is_finite()
            && seconds.is_finite()
            && strength >= 0.
            && seconds >= 0.
        {
            self.pending_rumble = Some((strength.min(1.), seconds.min(5.)));
        }
    }
    fn configure_localization(&mut self, json: &str) -> bool {
        self.localization.configure_json(json)
    }
    fn set_locale(&mut self, locale: &str) -> bool {
        self.localization.set_locale(locale)
    }
    fn locale(&self) -> String {
        self.localization.locale().into()
    }
    fn translate(&self, key: &str, params_json: &str) -> String {
        self.localization.t_json(key, params_json)
    }
    fn setting(&self, key: &str) -> Option<String> {
        self.settings.get(key)
    }
    fn set_setting(&mut self, key: String, value: String) -> bool {
        self.settings.set(key, value, self.pending_writes.as_mut())
    }

    fn is_key_down(&self, key: &str) -> bool {
        self.input.is_key_down(key)
    }

    fn was_key_pressed(&self, key: &str) -> bool {
        self.input.was_key_pressed(key)
    }

    fn was_key_released(&self, key: &str) -> bool {
        self.input.was_key_released(key)
    }

    fn is_mouse_down(&self, button: &str) -> bool {
        self.input.is_mouse_down(button)
    }

    fn was_mouse_pressed(&self, button: &str) -> bool {
        self.input.was_mouse_pressed(button)
    }

    fn was_mouse_released(&self, button: &str) -> bool {
        self.input.was_mouse_released(button)
    }

    fn mouse_position(&self) -> [f32; 2] {
        self.input.mouse_position()
    }

    fn mouse_delta(&self) -> [f32; 2] {
        self.input.mouse_delta()
    }

    fn scroll_delta(&self) -> [f32; 2] {
        self.input.scroll_delta()
    }

    fn input_axis(&self, name: &str) -> f32 {
        self.input.axis(name)
    }

    fn camera_ray(&self, norm_x: f32, norm_y: f32, aspect: f32) -> ([f32; 3], [f32; 3]) {
        self.compute_camera_ray(norm_x, norm_y, aspect)
    }

    fn raycast(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_distance: f32,
        exclude: Option<&str>,
    ) -> Option<RaycastHit> {
        let ignored = exclude
            .and_then(|name| self.name_to_idx.get(name))
            .map(|&idx| self.entities[idx].id);
        self.physics
            .raycast_excluding(
                Vec3::from_array(origin),
                Vec3::from_array(dir),
                max_distance,
                ignored,
            )
            .ok()
            .flatten()
    }

    fn ability(
        &mut self,
        actor: &str,
        request: kardyn_script::abilities::Request,
    ) -> kardyn_script::abilities::Reply {
        self.ability_request(actor, request)
    }
    fn component_data(
        &mut self,
        request: kardyn_script::components::Request,
    ) -> kardyn_script::components::Reply {
        self.component_request(request)
    }

    fn inventory(
        &mut self,
        request: kardyn_script::inventory::Request,
    ) -> kardyn_script::inventory::Reply {
        inventory::dispatch(&mut self.inventories, request)
    }

    fn navigation(
        &mut self,
        request: kardyn_script::navigation::Request,
    ) -> kardyn_script::navigation::Reply {
        self.navigate(request)
    }

    fn navigation_status(&mut self, name: &str) -> &'static str {
        self.name_to_idx.get(name).map_or("idle", |&idx| {
            self.navigation.mover_status(self.entities[idx].id)
        })
    }

    fn pool(&mut self, op: kardyn_script::pool::Op<'_>) -> kardyn_script::pool::Reply {
        self.pool_request(op)
    }

    fn interaction_target(&self, actor: &str, arc: TargetArc) -> Option<String> {
        let rec = &self.entities[*self.name_to_idx.get(actor)?];
        if rec.combat.as_ref().is_some_and(|c| c.health == Some(0)) {
            return None;
        }
        self.targets(rec, &arc).into_iter().next()
    }
    fn start_melee(&mut self, actor: &str, spec: MeleeSpec) -> bool {
        self.begin_swing(actor, spec)
    }
    fn set_health(&mut self, name: &str, points: u32) -> bool {
        let Some(&i) = self.name_to_idx.get(name) else {
            return false;
        };
        self.entities[i]
            .combat
            .get_or_insert_with(Default::default)
            .set_health(points);
        if points == 0 {
            self.navigation.defeat_npc(self.entities[i].id);
        }
        true
    }
    fn damage(&mut self, name: &str, amount: u32) -> Option<u32> {
        let victim = &mut self.entities[*self.name_to_idx.get(name)?];
        let combat = victim.combat.as_mut()?;
        let damage = combat.damage(amount)?;
        if combat.health == Some(0) {
            self.navigation.defeat_npc(victim.id);
        }
        Some(damage)
    }
    fn combat_state(&self, name: &str) -> Option<kardyn_script::combat::Status> {
        let rec = &self.entities[*self.name_to_idx.get(name)?];
        let state = rec.combat.as_deref();
        Some(kardyn_script::combat::Status {
            health: state.and_then(|s| s.health),
            phase: state.map_or("idle", CombatState::phase),
            hits: state.map(|s| s.hits.clone()).unwrap_or_default(),
        })
    }

    fn spatial_query(&self, spec: kardyn_script::SpatialQuery) -> Vec<String> {
        self.perceive(spec)
    }

    fn raycast_all(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        range: f32,
        exclude: Option<&str>,
    ) -> Vec<RaySpan> {
        let ignored = exclude
            .and_then(|name| self.name_to_idx.get(name))
            .map(|&idx| self.entities[idx].id);
        self.physics
            .raycast_all(origin.into(), dir.into(), range, ignored)
            .unwrap_or_default()
    }

    fn fire_round(&mut self, spec: RoundSpec) -> Vec<RoundImpact> {
        let mut impacts = Vec::new();
        if !spec.energy.is_finite()
            || spec.energy <= 0.0
            || !spec.momentum.is_finite()
            || spec.momentum < 0.0
            || spec
                .resistance_by_tag
                .values()
                .any(|r| !r.is_finite() || *r < 0.0)
        {
            return impacts;
        }
        let direction = Vec3::from_array(spec.direction).normalize_or_zero();
        let mut energy = spec.energy;
        for mut span in self.raycast_all(
            spec.origin,
            spec.direction,
            spec.max_distance,
            spec.exclude.as_deref(),
        ) {
            let rec = &self.entities[self.name_to_idx[&span.entry.name]];
            let resistance = rec
                .tags
                .iter()
                .filter_map(|tag| spec.resistance_by_tag.get(tag).copied())
                .reduce(f32::max);
            let energy_in = energy;
            energy = match (resistance, &span.exit) {
                (Some(cost), Some(exit)) => {
                    (energy - cost * (exit.distance - span.entry.distance)).max(0.0)
                }
                _ => 0.0,
            };
            // At fixed mass momentum scales with the square root of energy.
            let impulse =
                spec.momentum * ((energy_in / spec.energy).sqrt() - (energy / spec.energy).sqrt());
            if rec.body_type == Some(BodyType::Dynamic)
                && impulse > 0.0
                && let Err(err) = self.physics.apply_impulse_at_point(
                    rec.id,
                    direction * impulse,
                    span.entry.point.into(),
                )
            {
                self.push_log(format!(
                    "Point impulse failed on {}: {err}",
                    span.entry.name
                ));
            }
            if energy == 0.0 {
                span.exit = None;
            }
            impacts.push(RoundImpact {
                span,
                energy_in,
                energy_out: energy,
                impulse,
            });
            if energy == 0.0 {
                break;
            }
        }
        impacts
    }

    fn next_rand(&mut self) -> f32 {
        self.rng.next_f32()
    }

    fn log(&mut self, message: String) {
        self.push_log(message);
    }

    fn record_assertion_failure(&mut self, message: String) {
        if self.assertion_failure.is_none() {
            self.assertion_failure = Some(message);
        }
    }

    fn take_assertion_failure(&mut self) -> Option<String> {
        self.assertion_failure.take()
    }
}

/// Per-subsystem timing breakdown returned by `profile`.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileStats {
    pub scene_name: String,
    pub mode: PhysicsMode,
    pub ticks: u64,
    pub total_ms: f64,
    pub script_ms: f64,
    pub physics_ms: f64,
    pub ticks_per_sec: f64,
    pub entity_count: usize,
    pub tile_visual_count: usize,
    pub total_collisions: usize,
    pub audio_events: usize,
}

/// Result of per-tick bit-exact determinism verification across two independent runs.
#[derive(Debug, Clone, Serialize)]
pub struct DeterminismReport {
    pub deterministic: bool,
    pub scene: String,
    pub ticks_checked: u64,
    pub first_diff: Option<SnapshotDiff>,
}

#[derive(Default)]
struct ProfileAccum {
    script_ns: u128,
    physics_ns: u128,
}

/// Save destinations are independent of script test mode. Tooling can run normal
/// gameplay callbacks without reading or writing a player's save files.
#[derive(Clone, Debug)]
pub enum SaveStorage {
    SceneLocal,
    Memory,
    Directory(PathBuf),
}

impl SaveStorage {
    fn directory(&self, base: &Path) -> Option<PathBuf> {
        match self {
            Self::SceneLocal => Some(base.join(".kardyn-saves")),
            Self::Directory(path) => Some(path.clone()),
            Self::Memory => None,
        }
    }
}

/// Configuration options for constructing a [`Simulation`].
#[derive(Debug, Default, Clone)]
pub struct SimulationConfig {
    pub is_test: bool,
    pub replay: Option<InputLog>,
    /// Record the complete unbounded audio event stream starting before `onInit`.
    pub record_full_audio: bool,
    /// Optional in-memory script snapshot used instead of reading script files from disk.
    pub script_snapshot: Option<ScriptSnapshot>,
}

/// Complete deterministic simulation session with replay validation, recording, and hot reload.
pub struct Simulation {
    scene_path: Option<PathBuf>,
    base_dir: PathBuf,
    script_paths: Vec<PathBuf>,
    prefab_paths: Vec<PathBuf>,
    watched_mtimes: HashMap<PathBuf, Option<SystemTime>>,
    core: Rc<RefCell<SimCore>>,
    scripts: ScriptRuntime,
    replay: Option<InputLog>,
    recorder: Option<InputLog>,
    scene_transitioned: bool,
    recorded_audio_clips: Vec<AudioClipDesc>,
}

impl Simulation {
    pub fn from_scene_file(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_scene_file_with_config(path, SimulationConfig::default())
    }

    /// Record from a clean start. Isolate slots and preferences before any script runs,
    /// so replaying the input log does not depend on an existing player's progress.
    pub fn from_scene_file_for_recording(path: impl AsRef<Path>) -> Result<Self> {
        let mut sim = Self::from_scene_file_with_storage(
            path,
            SimulationConfig::default(),
            SaveStorage::Memory,
        )?;
        sim.enable_recording();
        Ok(sim)
    }

    pub fn from_scene_file_with_options(
        path: impl AsRef<Path>,
        is_test: bool,
        replay: Option<InputLog>,
    ) -> Result<Self> {
        Self::from_scene_file_with_config(
            path,
            SimulationConfig {
                is_test,
                replay,
                record_full_audio: false,
                script_snapshot: None,
            },
        )
    }

    pub fn from_scene_file_with_config(
        path: impl AsRef<Path>,
        config: SimulationConfig,
    ) -> Result<Self> {
        Self::from_scene_file_with_storage(path, config, SaveStorage::SceneLocal)
    }

    pub fn from_scene_file_with_storage(
        path: impl AsRef<Path>,
        config: SimulationConfig,
        storage: SaveStorage,
    ) -> Result<Self> {
        let path = path.as_ref();
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let scene = Scene::from_file(&canonical)
            .with_context(|| format!("failed to load scene {}", canonical.display()))?;
        let base_dir = canonical
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut sim = Self::from_scene_with_storage(scene, &base_dir, config, storage)?;
        sim.scene_path = Some(canonical);
        sim.refresh_watched_mtimes();
        Ok(sim)
    }

    pub fn from_scene(scene: Scene, base_dir: &Path) -> Result<Self> {
        Self::from_scene_with_config(scene, base_dir, SimulationConfig::default())
    }

    pub fn from_scene_with_options(
        scene: Scene,
        base_dir: &Path,
        is_test: bool,
        replay: Option<InputLog>,
    ) -> Result<Self> {
        Self::from_scene_with_config(
            scene,
            base_dir,
            SimulationConfig {
                is_test,
                replay,
                record_full_audio: false,
                script_snapshot: None,
            },
        )
    }

    pub fn from_scene_with_config(
        scene: Scene,
        base_dir: &Path,
        config: SimulationConfig,
    ) -> Result<Self> {
        Self::from_scene_with_storage(scene, base_dir, config, SaveStorage::SceneLocal)
    }

    pub fn from_scene_with_storage(
        scene: Scene,
        base_dir: &Path,
        config: SimulationConfig,
        storage: SaveStorage,
    ) -> Result<Self> {
        Self::from_scene_with_history(scene, base_dir, config, storage, None)
    }

    /// Install the journal before onInit so even requests made during startup are replayable.
    pub fn from_scene_with_history(
        scene: Scene,
        base_dir: &Path,
        config: SimulationConfig,
        storage: SaveStorage,
        scene_history: Option<SceneHistory>,
    ) -> Result<Self> {
        let SimulationConfig {
            is_test,
            replay,
            record_full_audio,
            script_snapshot,
        } = config;
        if let Some(log) = &replay {
            validate_replay_metadata(&scene, log)?;
        }
        let storage = if is_test || replay.is_some() {
            SaveStorage::Memory
        } else {
            storage
        };
        let storage_dir = storage.directory(base_dir);
        if let Some(dir) = &storage_dir {
            storage::recover(dir)?;
        }

        let clock = SimClock::new(scene.scene.fixed_dt);
        let rng = DeterministicRng::from_seed(scene.scene.seed);
        let mut allocator = EntityAllocator::new();
        let mut physics =
            PhysicsWorld::new(scene.scene.mode, Vec3::from_array(scene.scene.gravity))?;

        let mut tile_visuals = Vec::new();
        for tm in &scene.tilemaps {
            for (span_idx, span) in tm.build_collider_spans().into_iter().enumerate() {
                let id = allocator.spawn();
                let name = format!("{}__col_{}", tm.name, span_idx);
                let transform = TransformDesc {
                    position: [span.center[0], span.center[1], 0.0],
                    ..Default::default()
                };
                let body = BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: tm.friction,
                    restitution: tm.restitution,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: true,
                    ccd: false,
                };
                let collider = ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [span.half_extents[0], span.half_extents[1], 0.1],
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                };
                physics.add_entity(id, name, &transform, &body, &collider)?;
            }

            for cell in tm.build_render_cells() {
                tile_visuals.push(TileVisualQuad {
                    position: cell.center,
                    half_size: cell.half_size,
                    color: cell.color,
                    texture_path: tm.texture.clone(),
                    uv_rect: cell.uv_rect,
                });
            }
        }

        let mut entities = Vec::with_capacity(scene.entities.len());
        let mut name_to_idx = HashMap::with_capacity(scene.entities.len());
        let mut tag_index: HashMap<String, Vec<usize>> = HashMap::new();

        for ent in &scene.entities {
            let id = allocator.spawn();
            let body_type = if let (Some(body), Some(collider)) = (&ent.body, &ent.collider) {
                physics
                    .add_entity_with_root(
                        id,
                        ent.name.clone(),
                        &ent.transform,
                        body,
                        collider,
                        Some(base_dir),
                    )
                    .with_context(|| {
                        let origin = ent
                            .prefab
                            .as_deref()
                            .map(|p| format!(" (prefab '{p}')"))
                            .unwrap_or_default();
                        match &collider.shape {
                            ColliderShape::ConvexHull { mesh }
                            | ColliderShape::TriMesh { mesh } => {
                                format!("entity '{}' collider.mesh '{mesh}'{origin}", ent.name)
                            }
                            _ => format!("entity '{}' collider{origin}", ent.name),
                        }
                    })?;
                Some(body.body_type)
            } else {
                None
            };

            let props = derive_render_props(ent, scene.scene.mode);
            let tags = dedup_tags(&ent.tags);
            let idx = entities.len();
            name_to_idx.insert(ent.name.clone(), idx);
            for tag in &tags {
                tag_index.entry(tag.clone()).or_default().push(idx);
            }
            entities.push(EntityRecord {
                source_index: Some(idx),
                combat: ent.health.map(|points| {
                    Box::new(CombatState {
                        health: Some(points),
                        ..Default::default()
                    })
                }),
                emitter: ent.emitter.clone(),
                emitter_credit: 0.0,
                trail: ent.trail.clone(),
                trail_points: Vec::new(),
                id,
                name: ent.name.clone(),
                tags,
                parent: ent.parent.clone(),
                parent_bone: ent.parent_bone.clone(),
                local_pos: ent.transform.position_vec(),
                local_rot: ent.transform.rotation_quat(),
                local_scale: ent.transform.scale_vec(),
                static_pos: ent.transform.position_vec(),
                static_rot: ent.transform.rotation_quat(),
                scale: ent.transform.scale_vec(),
                body_type,
                collider: ent.collider.clone(),
                primitive: props.primitive,
                color: props.color,
                terrain: ent.render.as_ref().and_then(|r| r.terrain.clone()),
                render_size: props.render_size,
                mesh_path: props.mesh_path,
                texture_path: props.texture_path,
                normal_texture_path: props.normal_texture_path,
                metallic_roughness_texture_path: props.metallic_roughness_texture_path,
                normal_scale: props.normal_scale,
                emissive: props.emissive,
                uv_rect: props.uv_rect,
                metallic: props.metallic,
                roughness: props.roughness,
                camera_space: props.camera_space,
                cast_shadow: props.cast_shadow,
                alpha_mode: props.alpha_mode,
                alpha_cutoff: props.alpha_cutoff,
                double_sided: props.double_sided,
                machine: None,
                anim_epoch: 1,
                cached_bone_pose: None,
                animation: ent.animation.as_ref().map(|a| AnimationState {
                    clip: a.clip.clone(),
                    playing: a.playing,
                    looping: a.looping,
                    speed: a.speed,
                    time: a.time,
                    ..Default::default()
                }),
            });
        }

        // Create declared physics joints between registered rigid bodies.
        for joint in &scene.joints {
            let Some(&idx_a) = name_to_idx.get(&joint.entity_a) else {
                anyhow::bail!(
                    "joint '{}' references unknown entity '{}'",
                    joint.name,
                    joint.entity_a
                );
            };
            let Some(&idx_b) = name_to_idx.get(&joint.entity_b) else {
                anyhow::bail!(
                    "joint '{}' references unknown entity '{}'",
                    joint.name,
                    joint.entity_b
                );
            };
            physics
                .add_joint(entities[idx_a].id, entities[idx_b].id, joint)
                .with_context(|| format!("failed to create joint '{}'", joint.name))?;
        }

        let point_lights = scene.lights.clone();

        let script_paths: Vec<PathBuf> = scene
            .scripts
            .iter()
            .map(|s| base_dir.join(&s.path))
            .collect();
        let prefab_paths = scene.referenced_prefabs(base_dir);
        let camera = scene.camera.clone().unwrap_or_default();
        let raw_3d_offset = Vec3::from_array(camera.position) - Vec3::from_array(camera.target);
        let default_follow_offset_3d = if raw_3d_offset.length_squared() >= 1e-6 {
            raw_3d_offset.to_array()
        } else {
            [0.0, 4.0, 10.0]
        };

        let post_process = scene.post_process.clone().unwrap_or_default();
        let core = Rc::new(RefCell::new(SimCore {
            scene,
            base_dir: base_dir.to_path_buf(),
            camera,
            shake_intensity: 0.0,
            shake_remaining: 0.0,
            shake_duration: 0.0,
            shake_offset: [0.0; 3],
            post_process,
            point_lights,
            particles: Vec::new(),
            debug_lines: Vec::new(),
            hud: Vec::new(),
            menu: None,
            menu_action: None,
            default_follow_offset_3d,
            clock,
            rng,
            allocator,
            id_to_idx: entities
                .iter()
                .enumerate()
                .map(|(i, e)| (e.id, i))
                .collect(),
            entities,
            name_to_idx,
            tag_index,
            parent_idx: Vec::new(),
            has_children: Vec::new(),
            hierarchy_order: Vec::new(),
            tile_visuals,
            navigation: Default::default(),
            controls: Default::default(),
            physics,
            assets: AssetCache::new(),
            motion_meshes: HashMap::new(),
            bone_meshes: HashMap::new(),
            input: InputState::new(),
            network_pending: None,
            network_active: Default::default(),
            network_input: None,
            has_replay: replay.is_some(),
            is_test,
            last_collisions: Vec::new(),
            total_collisions: 0,
            audio_events: Vec::new(),
            pending_live_audio: Vec::new(),
            audio_buses: AudioBusVolumes::default(),
            audio_mixer: Default::default(),
            record_full_audio,
            recorded_audio_events: Vec::new(),
            persistent_state: BTreeMap::new(),
            pending_rumble: None,
            localization: Default::default(),
            settings: Settings::load(storage_dir),
            storage,
            incoming: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            pools: Default::default(),
            inventories: Inventories::default(),
            pending_writes: Some(storage::PendingWrites::default()),
            save_slots: BTreeMap::new(),
            scene_history,
            pending_scene_transition: None,
            preload: None,
            persistent: BTreeSet::new(),
            logs: Vec::new(),
            assertion_failure: None,
        }));
        {
            let mut c = core.borrow_mut();
            c.bind_animation_machines()?;
            c.rebuild_hierarchy();
            c.sync_hierarchy_transforms();
            c.update_camera_follow();
        }

        let mut scripts = ScriptRuntime::new(core.clone())?;
        if let Some(snapshot) = script_snapshot {
            if !snapshot.entry_paths.is_empty() {
                scripts.load_snapshot(snapshot)?;
            }
        } else {
            for sp in &script_paths {
                scripts
                    .load_file(sp)
                    .with_context(|| format!("failed to load script {}", sp.display()))?;
            }
        }
        scripts.call_init()?;
        core.borrow_mut().sync_hierarchy_transforms();
        core.borrow_mut().place_orbit();
        core.borrow_mut().commit_initialization()?;

        let initial_clips: Vec<AudioClipDesc> = core
            .borrow()
            .scene
            .audio
            .iter()
            .map(|c| {
                let mut resolved = c.clone();
                if let Some(rel_p) = &resolved.path
                    && !Path::new(rel_p).is_absolute()
                {
                    resolved.path = Some(base_dir.join(rel_p).display().to_string());
                }
                resolved
            })
            .collect();
        Ok(Self {
            scene_path: None,
            base_dir: base_dir.to_path_buf(),
            script_paths,
            prefab_paths,
            watched_mtimes: HashMap::new(),
            core,
            scripts,
            replay,
            recorder: None,
            scene_transitioned: false,
            recorded_audio_clips: initial_clips,
        })
    }

    /// Run two independent passes for `ticks` and compare bit-exact snapshots on every single tick.
    pub fn verify_determinism(
        scene_path: impl AsRef<Path>,
        ticks: u64,
        replay: Option<InputLog>,
        is_test: bool,
    ) -> Result<(WorldSnapshot, usize, DeterminismReport)> {
        let mut sim_a = Self::from_scene_file_with_options(&scene_path, is_test, replay.clone())?;
        let mut sim_b = Self::from_scene_file_with_options(&scene_path, is_test, replay)?;

        let scene_name = sim_a.snapshot().scene_name;
        if let Some(diff) = sim_a.snapshot().first_bit_diff(&sim_b.snapshot()) {
            return Ok((
                sim_a.snapshot(),
                sim_a.total_collisions(),
                DeterminismReport {
                    deterministic: false,
                    scene: scene_name,
                    ticks_checked: 0,
                    first_diff: Some(diff),
                },
            ));
        }

        for _ in 0..ticks {
            sim_a.step_once()?;
            sim_b.step_once()?;
            if let Some(diff) = sim_a.snapshot().first_bit_diff(&sim_b.snapshot()) {
                return Ok((
                    sim_a.snapshot(),
                    sim_a.total_collisions(),
                    DeterminismReport {
                        deterministic: false,
                        scene: scene_name,
                        ticks_checked: diff.tick,
                        first_diff: Some(diff),
                    },
                ));
            }
        }

        Ok((
            sim_a.snapshot(),
            sim_a.total_collisions(),
            DeterminismReport {
                deterministic: true,
                scene: scene_name,
                ticks_checked: ticks,
                first_diff: None,
            },
        ))
    }

    pub fn has_replay(&self) -> bool {
        self.replay.is_some()
    }

    /// Start logging inputs in the current session without changing existing state or storage.
    /// Use [`Self::from_scene_file_for_recording`] for a clean start isolated from player data.
    pub fn enable_recording(&mut self) {
        let core = self.core.borrow();
        self.recorder = Some(InputLog::new(
            core.scene.scene.name.clone(),
            core.scene.scene.seed,
            core.scene.scene.fixed_dt,
        ));
    }

    pub fn take_recorded_log(&mut self) -> Option<InputLog> {
        self.recorder.take()
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Clone the resolved [`Scene`] definition used to build this simulation.
    pub fn scene_clone(&self) -> Scene {
        self.core.borrow().scene.clone()
    }

    /// Return a disk-independent snapshot of the active script generation (entry paths, sources, imports).
    pub fn script_snapshot(&self) -> ScriptSnapshot {
        self.scripts.loaded_snapshot()
    }

    /// Parse a scene and resolve all transitive script imports without invoking `onInit`.
    /// Used by `kardyn package` for secondary scenes whose `onInit` expects state carried from a prior scene.
    pub fn inspect_scene_for_packaging(path: impl AsRef<Path>) -> Result<(Scene, ScriptSnapshot)> {
        let path = path.as_ref();
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let scene = Scene::from_file(&canonical)
            .with_context(|| format!("failed to load scene {}", canonical.display()))?;
        let base_dir = canonical.parent().unwrap_or_else(|| Path::new("."));
        let scripts = Self::inspect_scripts_for_packaging(&scene, base_dir)?;
        Ok((scene, scripts))
    }

    /// Inspect a previously resolved scene without re-reading the scene or running its hooks.
    pub fn inspect_scripts_for_packaging(scene: &Scene, base_dir: &Path) -> Result<ScriptSnapshot> {
        let script_paths: Vec<PathBuf> = scene
            .scripts
            .iter()
            .map(|s| base_dir.join(&s.path))
            .collect();
        let mut dummy_sim = Self::from_scene_with_storage(
            Scene {
                scripts: Vec::new(),
                ..scene.clone()
            },
            base_dir,
            SimulationConfig::default(),
            SaveStorage::Memory,
        )?;
        for sp in &script_paths {
            dummy_sim
                .scripts
                .load_file(sp)
                .with_context(|| format!("failed to load script {}", sp.display()))?;
        }
        Ok(dummy_sim.scripts.loaded_snapshot())
    }

    /// Reload scripts strictly from an in-memory [`ScriptSnapshot`] without touching disk.
    pub fn reload_script_snapshot(&mut self, snapshot: ScriptSnapshot) -> Result<()> {
        if !snapshot.entry_paths.is_empty() {
            self.scripts.load_snapshot(snapshot)?;
            self.core.borrow_mut().set_menu(None);
        }
        let mut core = self.core.borrow_mut();
        if core.scene_history.is_some() {
            core.push_log(format!(
                "hot-reloaded {} script(s)",
                self.script_paths.len()
            ));
        }
        Ok(())
    }

    pub fn fixed_dt(&self) -> f32 {
        self.core.borrow().clock.fixed_dt()
    }

    /// Seed declared by the active scene, before any random numbers are drawn.
    pub fn scene_seed(&self) -> u64 {
        self.core.borrow().scene.scene.seed
    }

    pub fn default_ticks(&self) -> u64 {
        self.core.borrow().scene.scene.default_ticks
    }

    pub fn audio_clips(&self) -> Vec<AudioClipDesc> {
        self.core.borrow().scene.audio.clone()
    }

    /// Record the complete, unbounded stream of audio events for offline WAV mixdown.
    pub fn enable_audio_recording(&mut self) {
        let mut core = self.core.borrow_mut();
        if !core.record_full_audio {
            core.record_full_audio = true;
            core.recorded_audio_events = core.audio_events.clone();
        }
    }

    /// Drain audio events emitted since the previous drain (for live playback sinks).
    pub fn drain_live_audio(&mut self) -> Vec<AudioEvent> {
        std::mem::take(&mut self.core.borrow_mut().pending_live_audio)
    }

    /// Return the full recorded audio event stream (or bounded history if full recording was not enabled).
    pub fn recorded_audio_events(&self) -> Vec<AudioEvent> {
        let core = self.core.borrow();
        if core.record_full_audio {
            core.recorded_audio_events.clone()
        } else {
            core.audio_events.clone()
        }
    }

    /// Configure a bus volume with optional smooth ramp duration.
    pub fn set_audio_bus_volume(&mut self, bus: AudioBus, volume: f32, fade_secs: f32) -> bool {
        let name = match bus {
            AudioBus::Master => "master",
            AudioBus::Sfx => "sfx",
            AudioBus::Music => "music",
            AudioBus::Ambience => "ambience",
            AudioBus::Voice => "voice",
            AudioBus::Ui => "ui",
        };
        self.core
            .borrow_mut()
            .set_audio_bus_volume_ramp(name, volume, fade_secs)
    }

    /// Configure a per-bus filter from Rust host code.
    pub fn set_audio_bus_filter(
        &mut self,
        bus: AudioBus,
        spec: kardyn_core::audio::BusFilterSpec,
    ) -> bool {
        let name = match bus {
            AudioBus::Master => "master",
            AudioBus::Sfx => "sfx",
            AudioBus::Music => "music",
            AudioBus::Ambience => "ambience",
            AudioBus::Voice => "voice",
            AudioBus::Ui => "ui",
        };
        self.core.borrow_mut().set_audio_bus_filter(name, spec)
    }

    /// Configure a sub-bus aux effect send level from Rust host code.
    pub fn set_audio_bus_send(&mut self, bus: AudioBus, level: f32, fade_secs: f32) -> bool {
        let name = match bus {
            AudioBus::Master => "master",
            AudioBus::Sfx => "sfx",
            AudioBus::Music => "music",
            AudioBus::Ambience => "ambience",
            AudioBus::Voice => "voice",
            AudioBus::Ui => "ui",
        };
        self.core
            .borrow_mut()
            .set_audio_bus_send(name, level, fade_secs)
    }

    /// Configure the shared stereo aux effect processor from Rust host code.
    pub fn set_audio_aux_effect(&mut self, spec: kardyn_core::audio::AuxEffectSpec) -> bool {
        self.core.borrow_mut().set_audio_aux_effect(spec)
    }

    /// Trigger a dynamic music transition from Rust host code.
    pub fn transition_music(&mut self, spec: kardyn_core::audio::MusicTransitionSpec) -> bool {
        self.core.borrow_mut().transition_music(spec)
    }

    pub fn camera(&self) -> CameraDesc {
        self.core.borrow().camera.clone()
    }

    pub fn total_collisions(&self) -> usize {
        self.core.borrow().total_collisions
    }

    fn all_script_watch_paths(&self) -> BTreeSet<PathBuf> {
        let mut set: BTreeSet<PathBuf> = self
            .script_paths
            .iter()
            .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
            .collect();
        for dep in self.scripts.loaded_dependencies() {
            set.insert(dep);
        }
        set
    }

    fn refresh_watched_mtimes(&mut self) {
        self.watched_mtimes.clear();
        if let Some(sp) = &self.scene_path {
            self.watched_mtimes.insert(sp.clone(), file_mtime(sp));
        }
        for p in &self.prefab_paths {
            self.watched_mtimes.insert(p.clone(), file_mtime(p));
        }
        for p in self.all_script_watch_paths() {
            self.watched_mtimes.insert(p.clone(), file_mtime(&p));
        }
    }

    /// Transactionally reload all TypeScript scripts in place without resetting physics state.
    pub fn reload_scripts(&mut self) -> Result<()> {
        let t0 = Instant::now();
        self.scripts.reload_files(&self.script_paths)?;
        // A replacement script may no longer handle the previous menu's actions.
        self.core.borrow_mut().set_menu(None);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        // Session replay must reproduce the same log without measuring a second reload.
        let mut core = self.core.borrow_mut();
        if core.scene_history.is_some() {
            core.push_log(format!(
                "hot-reloaded {} script(s)",
                self.script_paths.len()
            ));
        } else {
            core.push_log(format!(
                "hot-reloaded {} script(s) in {:.2}ms",
                self.script_paths.len(),
                elapsed_ms
            ));
        }
        drop(core);
        self.refresh_watched_mtimes();
        Ok(())
    }

    /// Poll scene, prefab, and script (including relative import) modification times and hot-reload on change.
    /// Modification timestamps are only updated after reload succeeds.
    pub fn check_hot_reload(&mut self) -> Result<bool> {
        let scene_or_prefab_changed = {
            let mut changed = false;
            if let Some(sp) = &self.scene_path {
                let cur = file_mtime(sp);
                let prev = self.watched_mtimes.get(sp).copied().flatten();
                if cur != prev {
                    changed = true;
                }
            }
            for p in &self.prefab_paths {
                let cur = file_mtime(p);
                let prev = self.watched_mtimes.get(p).copied().flatten();
                if cur != prev {
                    changed = true;
                }
            }
            changed
        };

        if scene_or_prefab_changed && let Some(scene_path) = self.scene_path.clone() {
            let mut fresh = Self::from_scene_file_with_storage(
                &scene_path,
                SimulationConfig {
                    is_test: self.core.borrow().is_test,
                    replay: self.replay.clone(),
                    record_full_audio: self.core.borrow().record_full_audio,
                    ..Default::default()
                },
                self.core.borrow().storage.clone(),
            )?;
            // A fresh scene starts a new recording timeline. Publish its reset before
            // any initialization events, only after replacement has succeeded.
            {
                let mut core = fresh.core.borrow_mut();
                let reset = AudioEvent::scene_reset(0);
                if core.pending_live_audio.len() >= MAX_AUDIO_EVENT_HISTORY {
                    core.pending_live_audio.remove(0);
                }
                if core.audio_events.len() >= MAX_AUDIO_EVENT_HISTORY {
                    core.audio_events.remove(0);
                }
                core.pending_live_audio.insert(0, reset.clone());
                core.audio_events.insert(0, reset.clone());
                if core.record_full_audio {
                    core.recorded_audio_events.insert(0, reset);
                }
            }
            // Keep recording active on a clean monotonic timeline after scene reload.
            if self.recorder.is_some() {
                fresh.enable_recording();
            }
            *self = fresh;
            return Ok(true);
        }

        let watched_scripts = self.all_script_watch_paths();
        let script_changed = watched_scripts.iter().any(|p| {
            let cur = file_mtime(p);
            let prev = self.watched_mtimes.get(p).copied().flatten();
            cur != prev
        });
        if script_changed {
            self.reload_scripts()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn step_tick_impl(
        &mut self,
        keys_down: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
        text: &str,
        mut prof: Option<&mut ProfileAccum>,
    ) -> Result<Vec<CollisionEvent>> {
        let (tick, dt) = {
            let mut core = self.core.borrow_mut();
            if let Some(log) = &self.replay {
                let tick = core.clock.tick() + 1;
                anyhow::ensure!(
                    log.apply_bindings(tick, &mut core.input),
                    "invalid action bindings at tick {tick}"
                );
            }
            core.network_active = core.network_pending.take().unwrap_or_default();
            core.network_input = None;
            let tick = core.clock.advance_tick();
            core.events.advance();
            let editing = core.menu.as_ref().is_some_and(|menu| menu.accepts_text());
            let text = if editing {
                self.replay
                    .as_ref()
                    .map(|log| log.sample_text(tick))
                    .unwrap_or(text)
            } else {
                ""
            };
            if let Some(rec) = &mut self.recorder {
                rec.record_text(tick, text);
                rec.record_bindings(tick, &core.input);
                rec.record_full_if_changed(tick, &keys_down, &axes, mouse_pos, scroll_delta);
            }
            core.input
                .advance_full(keys_down, axes, mouse_pos, scroll_delta);
            core.input.set_text_input(text);
            core.hud.clear();
            let SimCore {
                menu,
                input,
                menu_action,
                ..
            } = &mut *core;
            *menu_action = menu.as_mut().and_then(|menu| menu.update(input));
            if editing || menu.as_ref().is_some_and(|menu| menu.accepts_text()) {
                input.suppress_gameplay_input();
            }
            input.prepare_gameplay_input();
            core.debug_lines.clear();
            (tick, core.clock.fixed_dt())
        };

        let s0 = prof.is_some().then(Instant::now);
        self.scripts.call_fixed_update(dt)?;
        if let (Some(t0), Some(p)) = (s0, prof.as_deref_mut()) {
            p.script_ns += t0.elapsed().as_nanos();
        }

        let p0 = prof.is_some().then(Instant::now);
        let simulated = !self.core.borrow().is_paused();
        let collisions = 'step: {
            let mut core = self.core.borrow_mut();
            // Keep input, UI scripts and replay ticks alive while the world is paused.
            if !simulated {
                core.last_collisions.clear();
                // The fixed update already saw the last tick's impacts.
                for record in &mut core.entities {
                    if let Some(motion) = record.animation.as_mut().and_then(|a| a.motion.as_mut())
                    {
                        motion.events.clear();
                        motion.delta = [0.; 3];
                    }
                    if let Some(state) = &mut record.combat {
                        state.hits.clear();
                    }
                }
                break 'step Vec::new();
            }
            core.step_npcs();
            core.step_navigation(dt);
            core.step_combat(dt);
            core.advance_abilities();
            core.capture_impact_velocities();
            let events = core.physics.step(dt, tick)?;
            core.react_to_impacts(&events);
            core.total_collisions += events.len();
            core.last_collisions = events.clone();
            core.advance_animations(dt)?;
            let gravity = Vec3::from_array(core.scene.scene.gravity);
            for p in &mut core.particles {
                p.velocity += gravity * (p.gravity_scale * dt);
                if let Some(profile) = &p.profile {
                    p.velocity = profile.apply_forces(p.velocity, dt);
                }
                p.position += p.velocity * dt;
                p.age += dt;
            }
            core.particles.retain(|p| p.age < p.lifetime);
            if core.shake_remaining > 0.0 && core.shake_duration > 0.0 {
                let ratio = (core.shake_remaining / core.shake_duration).clamp(0.0, 1.0);
                let amp = core.shake_intensity * ratio * ratio;
                let ox = (core.rng.next_f32() * 2.0 - 1.0) * amp;
                let oy = (core.rng.next_f32() * 2.0 - 1.0) * amp;
                let oz = if core.scene.scene.mode == PhysicsMode::Mode3D {
                    (core.rng.next_f32() * 2.0 - 1.0) * amp * 0.5
                } else {
                    0.0
                };
                core.shake_offset = [ox, oy, oz];
                core.shake_remaining = (core.shake_remaining - dt).max(0.0);
                if core.shake_remaining <= 0.0 {
                    core.shake_intensity = 0.0;
                    core.shake_offset = [0.0; 3];
                }
            } else {
                core.shake_offset = [0.0; 3];
            }
            core.sample_grounding();
            core.sync_hierarchy_transforms();
            core.advance_effects(dt);
            core.update_camera_follow();
            events
        };
        if let (Some(t0), Some(p)) = (p0, prof.as_deref_mut()) {
            p.physics_ns += t0.elapsed().as_nanos();
        }

        let c0 = prof.is_some().then(Instant::now);
        for ev in &collisions {
            self.scripts.call_collision(ev)?;
        }
        if simulated {
            self.scripts.call_after_fixed_update(dt)?;
        }
        if let (Some(t0), Some(p)) = (c0, prof) {
            p.script_ns += t0.elapsed().as_nanos();
        }

        // Execute queued `world.loadScene(...)` transition cleanly at the tick boundary.
        let pending_rel = self.core.borrow_mut().pending_scene_transition.take();
        if let Some(rel) = pending_rel {
            self.apply_scene_transition(&rel)?;
        }

        Ok(collisions)
    }

    fn apply_scene_transition(&mut self, relative_path: &str) -> Result<()> {
        let history = self.core.borrow().scene_history.clone();
        let recorded = history
            .as_ref()
            .map(SceneHistory::next_visit)
            .transpose()?
            .flatten();
        let restoring = recorded.is_some();
        let prepared = {
            let mut core = self.core.borrow_mut();
            core.preload.take_if(|p| p.matches(relative_path))
        };
        let (canonical, mut next_scene, scripts) = if let Some((path, scene, scripts)) = recorded {
            (path, scene, Some(scripts))
        } else if let Some(job) = prepared.filter(transitions::Preload::has_worker) {
            let (path, scene, scripts) = job.finish()?;
            (path, scene, Some(scripts))
        } else {
            let raw = self.base_dir.join(relative_path);
            let path = std::fs::canonicalize(&raw).unwrap_or(raw);
            let scene = Scene::from_file(&path)
                .with_context(|| format!("failed to load transition scene {}", path.display()))?;
            (path, scene, None)
        };
        let next_base = canonical
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.base_dir.clone());

        let (
            cur_tick,
            is_test,
            has_replay,
            record_full_audio,
            prev_total_collisions,
            prev_recorded_audio,
            prev_audio_events,
            prev_logs,
            prev_state,
            prev_inventories,
            prev_saves,
            settings,
            localization,
        ) = {
            let core = self.core.borrow();
            (
                core.clock.tick(),
                core.is_test,
                core.has_replay,
                core.record_full_audio,
                core.total_collisions,
                core.recorded_audio_events.clone(),
                core.audio_events.clone(),
                core.logs.clone(),
                core.persistent_state.clone(),
                core.inventories.clone(),
                core.save_slots.clone(),
                core.settings.clone(),
                core.localization.clone(),
            )
        };

        // Journal the destination before carrying live actors so rollback can repeat the merge.
        let visit = history
            .as_ref()
            .filter(|_| !restoring)
            .map(|h| (h, next_scene.clone()));
        let carried = self.core.borrow().carry_into(&mut next_scene, &next_base)?;
        let mut next_sim = Self::from_scene_with_carry(
            carried,
            self.core.borrow().input.for_scene_transition(),
            next_scene,
            &next_base,
            is_test,
            has_replay,
            record_full_audio,
            cur_tick,
            prev_total_collisions,
            prev_recorded_audio,
            prev_audio_events,
            prev_logs,
            prev_state,
            prev_inventories,
            prev_saves,
            settings,
            localization,
            self.core.borrow().storage.clone(),
            history.clone(),
            scripts,
        )?;
        if let Some((history, scene)) = visit {
            history.record_visit(&canonical, scene, &next_sim);
        }
        next_sim.scene_path = Some(canonical);
        next_sim.replay = self.replay.take();
        next_sim.recorder = self.recorder.take();
        next_sim.scene_transitioned = true;

        // Preserve audio clip declarations from previously visited scenes for continuous stereo mixdown.
        let mut merged_clips = std::mem::take(&mut self.recorded_audio_clips);
        for clip in next_sim.core.borrow().scene.audio.iter() {
            if !merged_clips.iter().any(|c| c.name == clip.name) {
                let mut resolved = clip.clone();
                if let Some(rel_p) = &resolved.path
                    && !Path::new(rel_p).is_absolute()
                {
                    resolved.path = Some(next_base.join(rel_p).display().to_string());
                }
                merged_clips.push(resolved);
            }
        }
        next_sim.recorded_audio_clips = merged_clips;
        next_sim.refresh_watched_mtimes();
        // Retain outgoing events from this tick before the destination reset/init.
        // Do not consume them until every fallible part of replacement has passed.
        {
            let mut pending = std::mem::take(&mut self.core.borrow_mut().pending_live_audio);
            let mut next = next_sim.core.borrow_mut();
            pending.append(&mut next.pending_live_audio);
            let excess = pending.len().saturating_sub(MAX_AUDIO_EVENT_HISTORY);
            pending.drain(..excess);
            next.pending_live_audio = pending;
        }
        next_sim.core.borrow_mut().network_input = self.core.borrow_mut().network_input.take();
        *self = next_sim;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn from_scene_with_carry(
        carried: transitions::Carried,
        input: InputState,
        scene_owned: Scene,
        base_dir: &Path,
        is_test: bool,
        has_replay: bool,
        record_full_audio: bool,
        start_tick: u64,
        prev_total_collisions: usize,
        prev_recorded_audio: Vec<AudioEvent>,
        prev_audio_events: Vec<AudioEvent>,
        prev_logs: Vec<String>,
        persistent_state: BTreeMap<String, String>,
        inventories: Inventories,
        save_slots: BTreeMap<String, SavedProgress>,
        settings: Settings,
        localization: kardyn_core::localization::Localization,
        storage: SaveStorage,
        scene_history: Option<SceneHistory>,
        script_snapshot: Option<ScriptSnapshot>,
    ) -> Result<Self> {
        if let Some(dir) = storage.directory(base_dir) {
            storage::recover(&dir)?;
        }
        let clock = SimClock::new_at_tick(scene_owned.scene.fixed_dt, start_tick);
        let rng = DeterministicRng::from_seed(scene_owned.scene.seed.wrapping_add(start_tick));
        let mut allocator = EntityAllocator::new();
        let mut physics = PhysicsWorld::new(
            scene_owned.scene.mode,
            Vec3::from_array(scene_owned.scene.gravity),
        )?;

        let mut tile_visuals = Vec::new();
        for tm in &scene_owned.tilemaps {
            for (span_idx, span) in tm.build_collider_spans().into_iter().enumerate() {
                let id = allocator.spawn();
                let name = format!("{}__col_{}", tm.name, span_idx);
                let transform = TransformDesc {
                    position: [span.center[0], span.center[1], 0.0],
                    ..Default::default()
                };
                let body = BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: tm.friction,
                    restitution: tm.restitution,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                    ccd: false,
                };
                let collider = ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [span.half_extents[0], span.half_extents[1], 0.1],
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                };
                physics.add_entity_with_root(
                    id,
                    name,
                    &transform,
                    &body,
                    &collider,
                    Some(base_dir),
                )?;
            }
            for cell in tm.build_render_cells() {
                tile_visuals.push(TileVisualQuad {
                    position: cell.center,
                    half_size: cell.half_size,
                    color: cell.color,
                    texture_path: tm.texture.clone(),
                    uv_rect: cell.uv_rect,
                });
            }
        }

        let mut entities = Vec::with_capacity(scene_owned.entities.len());
        let mut name_to_idx = HashMap::with_capacity(scene_owned.entities.len());
        let mut tag_index: HashMap<String, Vec<usize>> = HashMap::new();
        for ent in &scene_owned.entities {
            let id = allocator.spawn();
            let body_type = if let (Some(body), Some(collider)) = (&ent.body, &ent.collider) {
                physics
                    .add_entity_with_root(
                        id,
                        ent.name.clone(),
                        &ent.transform,
                        body,
                        collider,
                        Some(base_dir),
                    )
                    .with_context(|| format!("failed to add physics entity '{}'", ent.name))?;
                Some(body.body_type)
            } else {
                None
            };
            let props = derive_render_props(ent, scene_owned.scene.mode);
            let tags = dedup_tags(&ent.tags);
            let idx = entities.len();
            name_to_idx.insert(ent.name.clone(), idx);
            for tag in &tags {
                tag_index.entry(tag.clone()).or_default().push(idx);
            }
            entities.push(EntityRecord {
                source_index: Some(idx),
                combat: ent.health.map(|points| {
                    Box::new(CombatState {
                        health: Some(points),
                        ..Default::default()
                    })
                }),
                emitter: ent.emitter.clone(),
                emitter_credit: 0.0,
                trail: ent.trail.clone(),
                trail_points: Vec::new(),
                id,
                name: ent.name.clone(),
                tags,
                parent: ent.parent.clone(),
                parent_bone: ent.parent_bone.clone(),
                local_pos: ent.transform.position_vec(),
                local_rot: ent.transform.rotation_quat(),
                local_scale: ent.transform.scale_vec(),
                static_pos: ent.transform.position_vec(),
                static_rot: ent.transform.rotation_quat(),
                scale: ent.transform.scale_vec(),
                body_type,
                collider: ent.collider.clone(),
                primitive: props.primitive,
                color: props.color,
                terrain: ent.render.as_ref().and_then(|r| r.terrain.clone()),
                render_size: props.render_size,
                mesh_path: props.mesh_path,
                texture_path: props.texture_path,
                normal_texture_path: props.normal_texture_path,
                metallic_roughness_texture_path: props.metallic_roughness_texture_path,
                normal_scale: props.normal_scale,
                emissive: props.emissive,
                uv_rect: props.uv_rect,
                metallic: props.metallic,
                roughness: props.roughness,
                camera_space: props.camera_space,
                cast_shadow: props.cast_shadow,
                alpha_mode: props.alpha_mode,
                alpha_cutoff: props.alpha_cutoff,
                double_sided: props.double_sided,
                machine: None,
                anim_epoch: 1,
                cached_bone_pose: None,
                animation: ent.animation.as_ref().map(|a| AnimationState {
                    clip: a.clip.clone(),
                    playing: a.playing,
                    looping: a.looping,
                    speed: a.speed,
                    time: a.time,
                    ..Default::default()
                }),
            });
        }
        for joint in &scene_owned.joints {
            let idx_a = name_to_idx[&joint.entity_a];
            let idx_b = name_to_idx[&joint.entity_b];
            physics
                .add_joint(entities[idx_a].id, entities[idx_b].id, joint)
                .with_context(|| format!("failed to create joint '{}'", joint.name))?;
        }
        let point_lights = scene_owned.lights.clone();
        let script_paths: Vec<PathBuf> = scene_owned
            .scripts
            .iter()
            .map(|s| base_dir.join(&s.path))
            .collect();
        let prefab_paths = scene_owned.referenced_prefabs(base_dir);
        let camera = scene_owned.camera.clone().unwrap_or_default();
        let raw_3d_offset = Vec3::from_array(camera.position) - Vec3::from_array(camera.target);
        let default_follow_offset_3d = if raw_3d_offset.length_squared() >= 1e-6 {
            raw_3d_offset.to_array()
        } else {
            [0.0, 4.0, 10.0]
        };

        let post_process = scene_owned.post_process.clone().unwrap_or_default();
        let core = Rc::new(RefCell::new(SimCore {
            scene: scene_owned,
            base_dir: base_dir.to_path_buf(),
            camera,
            shake_intensity: 0.0,
            shake_remaining: 0.0,
            shake_duration: 0.0,
            shake_offset: [0.0; 3],
            post_process,
            point_lights,
            particles: Vec::new(),
            debug_lines: Vec::new(),
            hud: Vec::new(),
            menu: None,
            menu_action: None,
            default_follow_offset_3d,
            clock,
            rng,
            allocator,
            id_to_idx: entities
                .iter()
                .enumerate()
                .map(|(i, e)| (e.id, i))
                .collect(),
            entities,
            name_to_idx,
            tag_index,
            parent_idx: Vec::new(),
            has_children: Vec::new(),
            hierarchy_order: Vec::new(),
            tile_visuals,
            navigation: Default::default(),
            controls: Default::default(),
            physics,
            assets: AssetCache::new(),
            motion_meshes: HashMap::new(),
            bone_meshes: HashMap::new(),
            input,
            network_pending: None,
            network_active: Default::default(),
            network_input: None,
            has_replay,
            is_test,
            last_collisions: Vec::new(),
            total_collisions: prev_total_collisions,
            audio_events: prev_audio_events,
            pending_live_audio: Vec::new(),
            audio_buses: AudioBusVolumes::default(),
            audio_mixer: Default::default(),
            record_full_audio,
            recorded_audio_events: prev_recorded_audio,
            persistent_state,
            settings,
            localization,
            pending_rumble: None,
            storage,
            incoming: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            pools: Default::default(),
            inventories,
            save_slots,
            pending_writes: Some(storage::PendingWrites::default()),
            scene_history,
            pending_scene_transition: None,
            preload: None,
            persistent: BTreeSet::new(),
            logs: prev_logs,
            assertion_failure: None,
        }));
        {
            let mut c = core.borrow_mut();
            carried.install(&mut c)?;
            c.bind_animation_machines()?;
            c.rebuild_hierarchy();
            c.sync_hierarchy_transforms();
            c.update_camera_follow();
        }

        // No mixer state exists before the first audio event. A silent scene
        // change should leave the snapshot and replay history silent as well.
        if !core.borrow().audio_events.is_empty() {
            core.borrow_mut()
                .push_audio_event(AudioEvent::scene_reset(start_tick));
        }
        let mut scripts = ScriptRuntime::new(core.clone())?;
        if let Some(snapshot) = script_snapshot {
            scripts.load_snapshot(snapshot)?;
        } else {
            for sp in &script_paths {
                scripts
                    .load_file(sp)
                    .with_context(|| format!("failed to load script {}", sp.display()))?;
            }
        }
        scripts.call_init()?;
        core.borrow_mut().sync_hierarchy_transforms();
        core.borrow_mut().place_orbit();
        core.borrow_mut().commit_initialization()?;

        Ok(Self {
            scene_path: None,
            base_dir: base_dir.to_path_buf(),
            script_paths,
            prefab_paths,
            watched_mtimes: HashMap::new(),
            core,
            scripts,
            replay: None,
            recorder: None,
            scene_transitioned: true,
            recorded_audio_clips: Vec::new(),
        })
    }

    pub fn has_menu(&self) -> bool {
        self.core.borrow().menu.is_some()
    }

    pub fn take_scene_transitioned(&mut self) -> bool {
        std::mem::replace(&mut self.scene_transitioned, false)
    }

    /// Return all audio clip definitions collected across the initial scene and any transitioned scenes.
    pub fn all_recorded_audio_clips(&self) -> Vec<AudioClipDesc> {
        self.recorded_audio_clips.clone()
    }

    /// Stage a validated session snapshot for the next fixed tick.
    pub fn set_network_snapshot(
        &mut self,
        snapshot: kardyn_script::network::SessionSnapshot,
    ) -> bool {
        if !snapshot.valid() {
            return false;
        }
        self.core.borrow_mut().network_pending = Some(snapshot);
        true
    }

    /// Take the last input submitted during the most recent fixed tick.
    pub fn take_network_input(&mut self) -> Option<kardyn_script::network::LocalInput> {
        self.core.borrow_mut().network_input.take()
    }

    pub fn step_once_with_input(
        &mut self,
        keys_down: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
    ) -> Result<Vec<CollisionEvent>> {
        let cur_mouse = self.core.borrow().input.mouse_position();
        self.step_tick_impl(keys_down, axes, cur_mouse, [0.0, 0.0], "", None)
    }

    pub fn step_once_with_full_input(
        &mut self,
        keys_down: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
    ) -> Result<Vec<CollisionEvent>> {
        self.step_tick_impl(keys_down, axes, mouse_pos, scroll_delta, "", None)
    }

    /// Deliver committed text only while a menu text field owns focus.
    pub fn step_once_with_text_input(
        &mut self,
        keys_down: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
        text: &str,
    ) -> Result<Vec<CollisionEvent>> {
        self.step_tick_impl(keys_down, axes, mouse_pos, scroll_delta, text, None)
    }

    pub fn accepts_text(&self) -> bool {
        self.core
            .borrow()
            .menu
            .as_ref()
            .is_some_and(|menu| menu.accepts_text())
    }

    pub fn step_once(&mut self) -> Result<Vec<CollisionEvent>> {
        let next_tick = self.core.borrow().clock.tick() + 1;
        let (keys, axes, mouse_pos, scroll_delta) = self
            .replay
            .as_ref()
            .and_then(|log| log.sample(next_tick))
            .map(|f| {
                (
                    f.keys_down.clone(),
                    f.axes.clone(),
                    f.mouse_pos,
                    f.scroll_delta,
                )
            })
            .unwrap_or_else(|| (BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0.0, 0.0]));
        self.step_tick_impl(keys, axes, mouse_pos, scroll_delta, "", None)
    }

    pub fn step_ticks(&mut self, ticks: u64) -> Result<()> {
        for _ in 0..ticks {
            self.step_once()?;
        }
        Ok(())
    }

    pub fn profile_ticks(&mut self, ticks: u64) -> Result<ProfileStats> {
        self.profile_ticks_with(ticks, |_| Ok(()))
    }

    /// Visit each completed tick. Total wall time includes the observer, while
    /// script and physics clocks measure only their respective simulation phases.
    pub fn profile_ticks_with(
        &mut self,
        ticks: u64,
        mut after_tick: impl FnMut(&Self) -> Result<()>,
    ) -> Result<ProfileStats> {
        let total_t0 = Instant::now();
        let mut accum = ProfileAccum::default();

        for _ in 0..ticks {
            let next_tick = self.core.borrow().clock.tick() + 1;
            let (keys, axes, mouse_pos, scroll_delta) = self
                .replay
                .as_ref()
                .and_then(|log| log.sample(next_tick))
                .map(|f| {
                    (
                        f.keys_down.clone(),
                        f.axes.clone(),
                        f.mouse_pos,
                        f.scroll_delta,
                    )
                })
                .unwrap_or_else(|| (BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0.0, 0.0]));
            self.step_tick_impl(keys, axes, mouse_pos, scroll_delta, "", Some(&mut accum))?;
            after_tick(self)?;
        }

        let total_ms = total_t0.elapsed().as_secs_f64() * 1000.0;
        let core = self.core.borrow();
        Ok(ProfileStats {
            scene_name: core.scene.scene.name.clone(),
            mode: core.scene.scene.mode,
            ticks,
            total_ms,
            script_ms: accum.script_ns as f64 / 1_000_000.0,
            physics_ms: accum.physics_ns as f64 / 1_000_000.0,
            ticks_per_sec: if total_ms > 0.0 {
                (ticks as f64) / (total_ms / 1000.0)
            } else {
                0.0
            },
            entity_count: core.entities.len(),
            tile_visual_count: core.tile_visuals.len(),
            total_collisions: core.total_collisions,
            audio_events: core.audio_events.len(),
        })
    }

    /// Update a paused preview using the same local transforms as script mutations.
    /// Collider dimensions are rebuilt when the saved scene loads for play.
    pub fn preview_transform(&mut self, name: &str, t: &TransformDesc) -> Result<()> {
        anyhow::ensure!(
            t.rotation_deg.iter().all(|a| a.is_finite())
                && t.scale.iter().all(|s| s.is_finite() && *s > 0.0),
            "invalid transform"
        );
        let mut core = self.core.borrow_mut();
        core.set_position_checked(name, t.position)?;
        anyhow::ensure!(
            core.set_rotation_deg(name, t.rotation_deg) && core.set_scale(name, t.scale),
            "cannot preview {name}"
        );
        Ok(())
    }

    pub fn set_position(&mut self, name: &str, pos: [f32; 3]) -> Result<(), RuntimeError> {
        self.core.borrow_mut().set_position_checked(name, pos)
    }

    pub fn set_velocity(&mut self, name: &str, vel: [f32; 3]) -> Result<(), RuntimeError> {
        self.core.borrow_mut().set_velocity_checked(name, vel)
    }

    pub fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) -> Result<(), RuntimeError> {
        self.core.borrow_mut().apply_impulse_checked(name, impulse)
    }

    pub fn spawn_entity(&mut self, spec: SpawnEntitySpec) -> bool {
        self.core.borrow_mut().spawn_dynamic_spec(spec)
    }

    pub fn despawn_entity(&mut self, name: &str) -> bool {
        self.core.borrow_mut().despawn_by_name(name)
    }

    pub fn raycast_all(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_distance: f32,
        exclude: Option<&str>,
    ) -> Vec<RaySpan> {
        self.core
            .borrow()
            .raycast_all(origin, dir, max_distance, exclude)
    }

    pub fn fire_round(&mut self, spec: RoundSpec) -> Vec<RoundImpact> {
        self.core.borrow_mut().fire_round(spec)
    }

    pub fn raycast(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_distance: f32,
    ) -> Option<RaycastHit> {
        self.core.borrow().raycast(origin, dir, max_distance, None)
    }

    pub fn snapshot(&self) -> WorldSnapshot {
        self.core.borrow().snapshot()
    }

    /// Lightweight snapshot for rendering frames (skips cloning audio/log/state history).
    pub fn render_snapshot(&self) -> WorldSnapshot {
        self.core.borrow().render_snapshot()
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Append live inspector HUD fields and a selection box without advancing simulation.
    pub fn inspect_entity(&self, snapshot: &mut WorldSnapshot, index: usize) {
        let core = self.core.borrow();
        let rec = core
            .entities
            .get(index.checked_rem(core.entities.len()).unwrap_or(0));
        let body = rec
            .and_then(|r| r.body_type)
            .map(|b| format!("{b:?}"))
            .unwrap_or_else(|| "none".into());
        kardyn_render::append_entity_inspector(
            snapshot,
            index,
            &body,
            rec.and_then(|r| r.emitter.as_ref())
                .is_some_and(|d| d.enabled),
            rec.and_then(|r| r.trail.as_ref())
                .is_some_and(|d| d.enabled),
        );
    }

    /// Draw colliders, joints, predicted linear displacements and contact normals.
    pub fn collider_debug_lines(&self) -> Vec<DebugLine> {
        let core = self.core.borrow();
        let mode = core.scene.scene.mode;
        let mut lines = Vec::new();
        let push = |lines: &mut Vec<DebugLine>, a: Vec3, b: Vec3, color: [f32; 4]| {
            lines.push(DebugLine {
                start: a.to_array(),
                end: b.to_array(),
                color,
            });
        };

        let push_oriented_box =
            |lines: &mut Vec<DebugLine>, pos: Vec3, rot: Quat, he: Vec3, color: [f32; 4]| {
                let corners = [
                    Vec3::new(-he.x, -he.y, -he.z),
                    Vec3::new(he.x, -he.y, -he.z),
                    Vec3::new(he.x, he.y, -he.z),
                    Vec3::new(-he.x, he.y, -he.z),
                    Vec3::new(-he.x, -he.y, he.z),
                    Vec3::new(he.x, -he.y, he.z),
                    Vec3::new(he.x, he.y, he.z),
                    Vec3::new(-he.x, he.y, he.z),
                ]
                .map(|c| pos + rot * c);
                const EDGES: [(usize, usize); 12] = [
                    (0, 1),
                    (1, 2),
                    (2, 3),
                    (3, 0),
                    (4, 5),
                    (5, 6),
                    (6, 7),
                    (7, 4),
                    (0, 4),
                    (1, 5),
                    (2, 6),
                    (3, 7),
                ];
                for (i, j) in EDGES {
                    push(lines, corners[i], corners[j], color);
                }
            };

        let push_ring = |lines: &mut Vec<DebugLine>,
                         center: Vec3,
                         axis_u: Vec3,
                         axis_v: Vec3,
                         radius: f32,
                         segs: usize,
                         color: [f32; 4]| {
            let mut prev = center + axis_u * radius;
            for i in 1..=segs {
                let theta = std::f32::consts::TAU * (i as f32 / segs as f32);
                let next = center + (axis_u * theta.cos() + axis_v * theta.sin()) * radius;
                push(lines, prev, next, color);
                prev = next;
            }
        };

        for rec in &core.entities {
            let Some(col) = &rec.collider else {
                continue;
            };
            let (pos, rot) = if let Some(state) = core.physics.body_state(rec.id) {
                if state.linear_velocity.length_squared() > 1e-10 {
                    push(
                        &mut lines,
                        state.position,
                        state.position + state.linear_velocity * core.clock.fixed_dt(),
                        [0.45, 0.5, 1.0, 1.0],
                    );
                }
                (state.position, state.rotation)
            } else {
                (rec.static_pos, rec.static_rot)
            };
            let color = if col.is_sensor {
                [1.0, 0.28, 0.92, 1.0]
            } else {
                match rec.body_type {
                    Some(BodyType::Dynamic) => [0.22, 0.96, 0.48, 1.0],
                    Some(BodyType::Kinematic) => [1.0, 0.84, 0.20, 1.0],
                    Some(BodyType::Static) | None => [0.20, 0.86, 0.98, 1.0],
                }
            };
            let ax = rot * Vec3::X;
            let ay = rot * Vec3::Y;
            let az = rot * Vec3::Z;

            match &col.shape {
                ColliderShape::Box { half_extents } => {
                    let he = Vec3::from_array(*half_extents);
                    push_oriented_box(&mut lines, pos, rot, he, color);
                }
                ColliderShape::Circle { radius } => {
                    push_ring(&mut lines, pos, ax, ay, *radius, 20, color);
                }
                ColliderShape::Sphere { radius } => {
                    push_ring(&mut lines, pos, ax, ay, *radius, 18, color);
                    if mode == PhysicsMode::Mode3D {
                        push_ring(&mut lines, pos, ax, az, *radius, 18, color);
                        push_ring(&mut lines, pos, ay, az, *radius, 18, color);
                    }
                }
                ColliderShape::Capsule {
                    half_height,
                    radius,
                } => {
                    let top = pos + ay * *half_height;
                    let bot = pos - ay * *half_height;
                    if mode == PhysicsMode::Mode2D {
                        push_ring(&mut lines, top, ax, ay, *radius, 14, color);
                        push_ring(&mut lines, bot, ax, ay, *radius, 14, color);
                        push(&mut lines, bot + ax * *radius, top + ax * *radius, color);
                        push(&mut lines, bot - ax * *radius, top - ax * *radius, color);
                    } else {
                        push_ring(&mut lines, top, ax, az, *radius, 16, color);
                        push_ring(&mut lines, bot, ax, az, *radius, 16, color);
                        push_ring(&mut lines, top, ax, ay, *radius, 12, color);
                        push_ring(&mut lines, bot, ax, ay, *radius, 12, color);
                        for dir in [ax, -ax, az, -az] {
                            push(&mut lines, bot + dir * *radius, top + dir * *radius, color);
                        }
                    }
                }
                ColliderShape::Plane {
                    normal,
                    half_extent,
                } => {
                    let n = Vec3::from_array(*normal).normalize_or(Vec3::Y);
                    let ref_up = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
                    let u = n.cross(ref_up).normalize_or(Vec3::X);
                    let v = n.cross(u).normalize_or(Vec3::Z);
                    let e = half_extent.clamp(1.0, 24.0);
                    push(&mut lines, pos - u * e - v * e, pos + u * e - v * e, color);
                    push(&mut lines, pos + u * e - v * e, pos + u * e + v * e, color);
                    push(&mut lines, pos + u * e + v * e, pos - u * e + v * e, color);
                    push(&mut lines, pos - u * e + v * e, pos - u * e - v * e, color);
                    push(&mut lines, pos - u * e, pos + u * e, color);
                    push(&mut lines, pos - v * e, pos + v * e, color);
                }
                ColliderShape::Heightfield { rows, cols, .. } => {
                    // Show the true extents even on large grids. Limit the overlay to 40 spans per axis.
                    // Jolt bakes the entity's load-time transform.scale into the static mesh shape;
                    // live set_scale, preview_transform and parent scale updates only affect visuals.
                    let collider_scale = rec
                        .source_index
                        .and_then(|i| core.scene.entities.get(i))
                        .map_or(Vec3::ONE, |e| e.transform.scale_vec());
                    let last_r = rows - 1;
                    let last_c = cols - 1;
                    let dr = last_r.div_ceil(40);
                    let dc = last_c.div_ceil(40);
                    let vertex = |r, c| {
                        col.shape
                            .heightfield_vertex(r, c)
                            .map(|v| pos + rot * (Vec3::from(v) * collider_scale))
                    };
                    for r in (0..last_r).step_by(dr as usize).chain([last_r]) {
                        for c in (0..last_c).step_by(dc as usize).chain([last_c]) {
                            let Some(a) = vertex(r, c) else {
                                continue;
                            };
                            if c < last_c
                                && let Some(b) = vertex(r, (c + dc).min(last_c))
                            {
                                push(&mut lines, a, b, color);
                            }
                            if r < last_r
                                && let Some(b) = vertex((r + dr).min(last_r), c)
                            {
                                push(&mut lines, a, b, color);
                            }
                        }
                    }
                }
                ColliderShape::ConvexHull { .. } | ColliderShape::TriMesh { .. } => {
                    let he = Vec3::new(
                        (rec.render_size[0] * 0.5).max(0.25),
                        (rec.render_size[1] * 0.5).max(0.25),
                        (rec.render_size[2] * 0.5).max(0.25),
                    );
                    push_oriented_box(&mut lines, pos, rot, he, color);
                    let m = 0.35;
                    push(&mut lines, pos - ax * m, pos + ax * m, color);
                    push(&mut lines, pos - ay * m, pos + ay * m, color);
                    push(&mut lines, pos - az * m, pos + az * m, color);
                }
            }
        }

        for contact in core.last_collisions.iter().filter(|c| !c.is_sensor) {
            let point = Vec3::from(contact.point);
            let Some(normal) = Vec3::from(contact.normal).try_normalize() else {
                continue;
            };
            let color = [1.0, 0.10, 0.08, 1.0];
            let tip = point + normal * 0.5;
            let side = if mode == PhysicsMode::Mode2D {
                Vec3::new(-normal.y, normal.x, 0.)
            } else {
                normal.any_orthonormal_vector()
            };
            push(&mut lines, point, tip, color);
            for sign in [-1., 1.] {
                push(
                    &mut lines,
                    tip,
                    tip - normal * 0.1 + side * (sign * 0.05),
                    color,
                );
            }
        }

        // Draw declared physics joint anchor links in warm orange.
        let joint_color = [1.0, 0.52, 0.14, 1.0];
        for joint in &core.scene.joints {
            let Some(&idx_a) = core.name_to_idx.get(&joint.entity_a) else {
                continue;
            };
            let Some(&idx_b) = core.name_to_idx.get(&joint.entity_b) else {
                continue;
            };
            let (pa, ra) = core
                .physics
                .body_state(core.entities[idx_a].id)
                .map(|s| (s.position, s.rotation))
                .unwrap_or((
                    core.entities[idx_a].static_pos,
                    core.entities[idx_a].static_rot,
                ));
            let (pb, rb) = core
                .physics
                .body_state(core.entities[idx_b].id)
                .map(|s| (s.position, s.rotation))
                .unwrap_or((
                    core.entities[idx_b].static_pos,
                    core.entities[idx_b].static_rot,
                ));
            let world_a = pa + ra * Vec3::from_array(joint.anchor_a);
            let world_b = pb + rb * Vec3::from_array(joint.anchor_b.unwrap_or([0.0; 3]));
            push(&mut lines, world_a, world_b, joint_color);
            push(&mut lines, pa, world_a, joint_color);
            push(&mut lines, pb, world_b, joint_color);
        }

        lines
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Adapter exposing [`Simulation`] to the `winit` interactive window loop with live audio output.
pub struct InteractiveHost {
    scene_path: PathBuf,
    sim: Simulation,
    replay: Option<InputLog>,
    record_out: Option<PathBuf>,
    audio: LiveAudioSink,
    reset_assets: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InteractiveHost {
    pub fn new(
        scene_path: PathBuf,
        sim: Simulation,
        replay: Option<InputLog>,
        record_out: Option<PathBuf>,
    ) -> Self {
        Self::new_with_audio(scene_path, sim, replay, record_out, true)
    }

    pub fn new_with_audio(
        scene_path: PathBuf,
        mut sim: Simulation,
        replay: Option<InputLog>,
        record_out: Option<PathBuf>,
        muted: bool,
    ) -> Self {
        let audio = LiveAudioSink::start(&sim.audio_clips(), Some(sim.base_dir()), muted);
        let init_events = sim.drain_live_audio();
        audio.push_events(&init_events);
        Self {
            scene_path,
            sim,
            replay,
            record_out,
            audio,
            reset_assets: false,
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl WindowHost for InteractiveHost {
    fn take_rumble(&mut self) -> Option<(f32, f32)> {
        self.sim.core.borrow_mut().pending_rumble.take()
    }

    fn has_menu(&self) -> bool {
        self.sim.has_menu()
    }

    fn take_asset_reset(&mut self) -> bool {
        std::mem::take(&mut self.reset_assets)
    }

    fn asset_root(&self) -> Option<&Path> {
        Some(self.sim.base_dir())
    }

    fn inspect_entity(&self, snapshot: &mut WorldSnapshot, index: usize) {
        self.sim.inspect_entity(snapshot, index);
    }

    fn fixed_dt(&self) -> f32 {
        self.sim.fixed_dt()
    }

    fn step_tick(&mut self, keys_down: &BTreeSet<String>) -> Result<()> {
        self.step_tick_with_mouse(keys_down, [0.5, 0.5], [0.0, 0.0])
    }

    fn step_tick_with_mouse(
        &mut self,
        keys_down: &BTreeSet<String>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
    ) -> Result<()> {
        self.step_tick_with_input(keys_down, &BTreeMap::new(), mouse_pos, scroll_delta)
    }

    fn step_tick_with_input(
        &mut self,
        keys_down: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
    ) -> Result<()> {
        self.step_tick_with_text_input(keys_down, axes, mouse_pos, scroll_delta, "")
    }

    fn accepts_text(&self) -> bool {
        !self.sim.has_replay() && self.sim.accepts_text()
    }

    fn step_tick_with_text_input(
        &mut self,
        keys_down: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
        text: &str,
    ) -> Result<()> {
        if self.sim.has_replay() {
            self.sim.step_once()?;
        } else {
            self.sim.step_once_with_text_input(
                keys_down.clone(),
                axes.clone(),
                mouse_pos,
                scroll_delta,
                text,
            )?;
        }
        if self.sim.take_scene_transitioned() {
            self.reset_assets = true;
            self.audio
                .reload_clips(&self.sim.audio_clips(), Some(self.sim.base_dir()));
        }
        let events = self.sim.drain_live_audio();
        self.audio.push_events(&events);
        Ok(())
    }

    fn check_hot_reload(&mut self) -> Result<bool> {
        let changed = self.sim.check_hot_reload()?;
        if changed {
            self.audio
                .reload_clips(&self.sim.audio_clips(), Some(self.sim.base_dir()));
            let init_events = self.sim.drain_live_audio();
            self.audio.push_events(&init_events);
            println!("[hot-reload] reloaded {}", self.scene_path.display());
        }
        Ok(changed)
    }

    fn snapshot(&self) -> WorldSnapshot {
        self.sim.render_snapshot()
    }

    fn collider_debug_lines(&self) -> Vec<DebugLine> {
        self.sim.collider_debug_lines()
    }

    fn debug_stats_summary(&self) -> Option<String> {
        Some(format!(
            "audio {:?}  voices {}",
            self.audio.backend(),
            self.audio.active_voice_count()
        ))
    }

    fn on_reset(&mut self) -> Result<()> {
        let mut fresh = Simulation::from_scene_file_with_storage(
            &self.scene_path,
            SimulationConfig {
                replay: self.replay.clone(),
                ..Default::default()
            },
            self.sim.core.borrow().storage.clone(),
        )?;
        if self.record_out.is_some() {
            fresh.enable_recording();
        }
        self.audio
            .reset_and_reload_clips(&fresh.audio_clips(), Some(fresh.base_dir()));
        let init_events = fresh.drain_live_audio();
        self.audio.push_events(&init_events);
        self.sim = fresh;
        self.reset_assets = true;
        println!("[reset] restarted {}", self.scene_path.display());
        Ok(())
    }

    fn on_exit(&mut self) -> Result<()> {
        if let (Some(path), Some(log)) = (&self.record_out, self.sim.take_recorded_log()) {
            log.to_file(path)
                .with_context(|| format!("failed to save input recording to {}", path.display()))?;
            println!(
                "Saved input recording ({} keyframes) to {}",
                log.frames.len(),
                path.display()
            );
        }
        Ok(())
    }
}

fn sanitize_slot_name(slot: &str) -> Option<String> {
    let trimmed = slot.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn dedup_tags(tags: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(tags.len());
    for tag in tags {
        if !out.contains(tag) {
            out.push(tag.clone());
        }
    }
    out
}

fn validate_replay_metadata(scene: &Scene, log: &InputLog) -> Result<(), RuntimeError> {
    if log.scene != scene.scene.name {
        return Err(RuntimeError::ReplayMismatch(format!(
            "replay is for scene '{}', loaded scene is '{}'",
            log.scene, scene.scene.name
        )));
    }
    if log.seed != scene.scene.seed {
        return Err(RuntimeError::ReplayMismatch(format!(
            "replay seed {} does not match scene seed {}",
            log.seed, scene.scene.seed
        )));
    }
    if (log.fixed_dt - scene.scene.fixed_dt).abs() > 1e-7 {
        return Err(RuntimeError::ReplayMismatch(format!(
            "replay fixed_dt {} does not match scene fixed_dt {}",
            log.fixed_dt, scene.scene.fixed_dt
        )));
    }
    Ok(())
}

struct DerivedRenderProps {
    primitive: Option<RenderPrimitive>,
    color: [f32; 4],
    render_size: [f32; 3],
    mesh_path: Option<String>,
    texture_path: Option<String>,
    normal_texture_path: Option<String>,
    metallic_roughness_texture_path: Option<String>,
    normal_scale: f32,
    emissive: [f32; 3],
    uv_rect: [f32; 4],
    metallic: f32,
    roughness: f32,
    camera_space: bool,
    cast_shadow: bool,
    alpha_mode: Option<AlphaMode>,
    alpha_cutoff: f32,
    double_sided: bool,
}

fn derive_render_props(ent: &EntityDesc, mode: PhysicsMode) -> DerivedRenderProps {
    let collider_size = ent.collider.as_ref().map(|c| match &c.shape {
        ColliderShape::Heightfield { .. } => [1.0; 3],
        ColliderShape::Box { half_extents } => *half_extents,
        ColliderShape::Sphere { radius } | ColliderShape::Circle { radius } => {
            [*radius, *radius, *radius]
        }
        ColliderShape::Capsule {
            radius,
            half_height,
        } => [*radius, *half_height, *radius],
        ColliderShape::Plane { half_extent, .. } => [*half_extent, 0.1, *half_extent],
        ColliderShape::ConvexHull { .. } | ColliderShape::TriMesh { .. } => [1.0, 1.0, 1.0],
    });
    let collider_prim = ent.collider.as_ref().map(|c| match &c.shape {
        ColliderShape::Heightfield { .. } => RenderPrimitive::Heightfield,
        ColliderShape::Box { .. } => RenderPrimitive::Box,
        ColliderShape::Sphere { .. } => RenderPrimitive::Sphere,
        ColliderShape::Circle { .. } => RenderPrimitive::Circle,
        ColliderShape::Capsule { .. } => RenderPrimitive::Capsule,
        ColliderShape::Plane { .. } => RenderPrimitive::Plane,
        ColliderShape::ConvexHull { .. } | ColliderShape::TriMesh { .. } => RenderPrimitive::Mesh,
    });

    if let Some(render) = &ent.render {
        let default_size = if render.primitive == RenderPrimitive::Mesh {
            [1.0, 1.0, 1.0]
        } else {
            collider_size.unwrap_or([0.5, 0.5, 0.5])
        };
        let size = render.size.unwrap_or(default_size);
        let uv_rect = render
            .atlas
            .map(|a| a.uv_rect())
            .unwrap_or([0.0, 0.0, 1.0, 1.0]);
        let cast_shadow = render
            .cast_shadow
            .unwrap_or(mode == PhysicsMode::Mode3D && render.primitive != RenderPrimitive::Plane);
        DerivedRenderProps {
            primitive: (!render.hidden).then_some(render.primitive),
            color: render.color,
            render_size: size,
            mesh_path: render.mesh.clone(),
            texture_path: render.texture.clone(),
            normal_texture_path: render.normal_texture.clone(),
            metallic_roughness_texture_path: render.metallic_roughness_texture.clone(),
            normal_scale: render.normal_scale,
            emissive: render.emissive,
            uv_rect,
            metallic: render.metallic,
            roughness: render.roughness,
            camera_space: render.camera_space,
            cast_shadow: cast_shadow && !render.camera_space,
            alpha_mode: render.alpha_mode,
            alpha_cutoff: render.alpha_cutoff,
            double_sided: render.double_sided,
        }
    } else {
        let cast_shadow =
            mode == PhysicsMode::Mode3D && collider_prim != Some(RenderPrimitive::Plane);
        DerivedRenderProps {
            primitive: collider_prim,
            color: [0.82, 0.84, 0.88, 1.0],
            render_size: collider_size.unwrap_or([0.5, 0.5, 0.5]),
            mesh_path: None,
            texture_path: None,
            normal_texture_path: None,
            metallic_roughness_texture_path: None,
            normal_scale: 1.0,
            emissive: [0.0; 3],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            metallic: 0.05,
            roughness: 0.55,
            camera_space: false,
            cast_shadow,
            alpha_mode: None,
            alpha_cutoff: 0.5,
            double_sided: false,
        }
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    mod input_profiles_tests;
    mod localization_tests;
    mod text_input_tests;

    #[test]
    fn script_controls_settings_and_audio_survive_slot_load_but_isolate_replays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scene.toml");
        std::fs::write(
            &path,
            r#"
[scene]
name = "bindings"
mode = "2d"
seed = 41
[[entities]]
name = "hero"
[[scripts]]
path = "game.ts"
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("game.ts"),
            r#"
export function onInit(w) {
  w.assert(w.settings.get("absent") === null, "missing setting");
  w.assert(w.input.bindAction("jump", [w.settings.get("jumpKey") ?? "Space","GamepadSouth"]), "bind");
  if (w.hasReplay || w.isTest) w.assert(w.settings.get("volume") === null, "isolated settings");
}
export function onFixedUpdate(w) {
  if (w.tick === 1) {
    w.assert(w.input.isActionDown("jump") && w.input.wasActionPressed("jump"), "press");
    w.assert(w.saveSlot("settings"), "save");
    w.assert(w.settings.set("volume", "0.4"), "write");
    w.assert(w.loadSlot("settings") && w.settings.get("volume") === "0.4", "independent");
    w.input.rumble(2, 0.2);
    w.playMusic("theme", 1, true, 1, 0.5);
  } else if (w.tick === 2) {
    w.assert(w.input.wasActionReleased("jump"), "release");
    w.stopMusic(0.25);
  }
}"#,
        )
        .unwrap();
        let mut prefs = Settings::load(Some(dir.path().join(".kardyn-saves")));
        assert!(prefs.set("jumpKey".into(), "KeyJ".into(), None));
        let mut sim = Simulation::from_scene_file(&path).unwrap();
        sim.enable_recording();
        sim.step_once_with_input(["KeyJ".to_owned()].into(), BTreeMap::new())
            .unwrap();
        assert_eq!(sim.core.borrow_mut().pending_rumble.take(), Some((1., 0.2)));
        sim.step_once_with_input(BTreeSet::new(), BTreeMap::new())
            .unwrap();
        let audio = sim.recorded_audio_events();
        assert_eq!(audio[0].fade_secs, 0.5);
        assert_eq!(audio[1].fade_secs, 0.25);
        let fresh = Simulation::from_scene_file(&path).unwrap();
        assert_eq!(
            fresh.core.borrow().setting("volume").as_deref(),
            Some("0.4")
        );
        let replay = sim.take_recorded_log().unwrap();
        assert!(!serde_json::to_string(&replay).unwrap().contains("jumpKey"));
        let mut isolated =
            Simulation::from_scene_file_with_options(&path, true, Some(replay)).unwrap();
        assert_eq!(isolated.core.borrow().setting("volume"), None);
        assert_eq!(isolated.core.borrow().setting("jumpKey"), None);
        isolated.step_ticks(2).unwrap();
        assert_eq!(isolated.core.borrow().pending_rumble, None);
    }

    #[test]
    fn relay_fits_phone_views_and_picking_matches_projection() {
        use kardyn_core::touch::{TouchInput, Viewport};
        use kardyn_render::font::{FontAtlas, build_hud_geometry};

        let mut sim =
            Simulation::from_scene_file(Path::new("../../examples/relay-3d/scene.toml")).unwrap();
        let atlas = FontAtlas::embedded_default();
        let mut input = TouchInput::default();
        for (width, height, scale, insets) in [
            (1080, 2400, 2.625, [0., 132., 0., 63.]),
            (2400, 1080, 2.625, [132., 0., 0., 63.]),
            (1600, 2560, 2., [0., 48., 0., 96.]),
            (1280, 800, 2., [0., 0., 72., 32.]),
            (610, 600, 2., [0.; 4]),
        ] {
            let view = Viewport {
                width,
                height,
                scale,
                insets,
            };
            input.resize(view);
            let frame = input.frame(1);
            sim.step_once_with_full_input(
                frame.keys_down,
                frame.axes,
                frame.mouse_pos,
                frame.scroll_delta,
            )
            .unwrap();
            let mut snap = sim.render_snapshot();
            let aspect = width as f32 / height as f32;
            let vp = kardyn_render::build_view_proj(snap.mode, &snap.camera, aspect);
            for x in [-6.3, 6.3] {
                for z in [-3.89, 3.89] {
                    let corner = vp.project_point3(Vec3::new(x, 0., z));
                    assert!(
                        corner.x.abs() < 1. && corner.y.abs() < 1.,
                        "{view:?} {corner:?}"
                    );
                }
            }
            let (eye, dir) = sim.core.borrow().compute_camera_ray(0.17, 0.35, aspect);
            let point = vp.project_point3(Vec3::from(eye) + 5. * Vec3::from(dir));
            assert!((point.x + 0.66).abs() < 1e-5 && (point.y - 0.3).abs() < 1e-5);

            let controls = view.controls().unwrap();
            view.inset_hud(&mut snap.hud);
            let mut last_right = -1.;
            let mut labels = 0;
            for item in &snap.hud {
                let HudItem::Text { text, .. } = item else {
                    continue;
                };
                let (vertices, _) =
                    build_hud_geometry(std::slice::from_ref(item), width, height, &atlas);
                assert!(!vertices.is_empty());
                let mut right = 0.0_f32;
                for v in vertices {
                    let x = (1. + v.pos_ndc[0]) * 0.5 * width as f32;
                    let y = (1. - v.pos_ndc[1]) * 0.5 * height as f32;
                    assert!((insets[0]..width as f32 - insets[2]).contains(&x));
                    assert!((insets[1]..height as f32 - insets[3]).contains(&y));
                    if labels < 3 {
                        assert!(
                            x > last_right
                                && (x < controls.pause.x - 0.5 * controls.radius
                                    || y > controls.pause.y + 0.5 * controls.radius),
                            "{view:?} {text}"
                        );
                    } else {
                        assert!(text.contains("TAP A"));
                        assert!(
                            y < controls.button.y - controls.radius
                                || (x > controls.stick.x + controls.radius
                                    && x < controls.button.x - controls.radius)
                        );
                    }
                    right = right.max(x);
                }
                last_right = right;
                labels += 1;
            }
            assert_eq!(labels, 4);
        }
    }

    #[test]
    fn capsule_stances_respect_clearance_and_filtered_rays_hit_the_wall() {
        let scene = Scene::from_toml_str(
            r#"
[scene]
name="clearance"
mode="3d"
[[entities]]
name="actor"
transform={position=[0,0.8,0]}
body={body_type="kinematic"}
collider={shape="capsule",radius=0.3,half_height=0.5}
render={primitive="box",hidden=true}
[[entities]]
name="wall"
transform={position=[0,1,-3]}
body={body_type="static"}
collider={shape="box",half_extents=[2,1,0.25]}
[[entities]]
name="roof"
transform={position=[2,1.4,0]}
body={body_type="static"}
collider={shape="box",half_extents=[0.8,0.1,1]}
"#,
        )
        .unwrap();
        let mut sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
        sim.step_ticks(1).unwrap();
        assert!(sim.snapshot().entities[0].primitive.is_none());
        let mut core = sim.core.borrow_mut();
        let hit = core
            .raycast([0.0, 0.8, 0.0], [0.0, 0.0, -2.0], 10.0, Some("actor"))
            .unwrap();
        assert_eq!(hit.name, "wall");
        assert!((hit.distance - 2.75).abs() < 0.001 && (hit.point[2] + 2.75).abs() < 0.001);
        assert!(hit.normal[2] > 0.99);
        let mut step = |dx, dz, height| {
            core.move_character(
                "actor",
                [dx, 0.0, dz],
                CharacterMoveOptionsSpec {
                    capsule_half_height: Some(height),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let crouched = step(2.0, 0.0, 0.25);
        assert!((crouched.position[1] - 0.55).abs() < 0.001);
        assert_eq!(step(0.0, 0.0, 0.5).capsule_half_height, Some(0.25));
        step(-2.0, 0.0, 0.25);
        let upright = step(0.0, -4.0, 0.5);
        assert_eq!(upright.capsule_half_height, Some(0.5));
        assert!(upright.hit_wall && upright.position[2] > -2.5);
    }

    #[test]
    fn foreground_retains_depth_order_in_front_of_a_near_wall() {
        let scene = Scene::from_toml_str(
            r#"
[scene]
name="foreground"
mode="3d"
[camera]
position=[4,2,0]
target=[3,2,0]
[[entities]]
name="wall"
transform={position=[3.8,2,0]}
render={primitive="box",size=[0.04,2,2],color=[0,0,0,1],emissive=[1,0,0]}
[[entities]]
name="sight"
transform={position=[0,0,-0.6]}
render={primitive="box",size=[0.07,0.07,0.03],camera_space=true,color=[0,0,0,1],emissive=[0,1,0]}
[[entities]]
name="barrel"
transform={position=[0,0,-1.0]}
render={primitive="box",size=[0.34,0.34,0.03],camera_space=true,color=[0,0,0,1],emissive=[0,0,1]}
"#,
        )
        .unwrap();
        let sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
        let mut snap = sim.snapshot();
        assert!(!snap.entities[1].cast_shadow);
        let mut renderer = kardyn_render::HeadlessRenderer::new().unwrap();
        for hdr in [false, true] {
            snap.post_process.tonemap = hdr;
            let rgba = renderer
                .render_to_rgba(&snap, &snap.camera, 128, 128, None)
                .unwrap();
            let pixel = |x: usize, channel: usize| rgba[(64 * 128 + x) * 4 + channel];
            assert!(pixel(64, 1) > 170 && pixel(64, 0) < 90);
            assert!(pixel(96, 2) > 170 && pixel(96, 1) < 90);
            assert!(pixel(127, 0) > 170 && pixel(127, 2) < 90);
        }
    }

    #[test]
    fn east_dock_headshot_replaces_the_warden_with_spinning_meshes() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/fps-3d");
        let replay = InputLog::from_file(dir.join("replay.json")).unwrap();
        let mut sim =
            Simulation::from_scene_file_with_options(dir.join("scene.toml"), false, Some(replay))
                .unwrap();
        sim.step_ticks(243).unwrap();
        let shot = sim.snapshot();
        assert!(!shot.entities.iter().any(|e| e.name == "unit2"));
        assert!(
            shot.particles
                .iter()
                .any(|p| !p.camera_space && Vec3::from_array(p.tail_offset).length() > 5.0)
        );
        assert!(
            shot.particles
                .iter()
                .any(|p| p.camera_space && p.tail_offset != [0.0; 3])
        );
        let helmet = shot
            .entities
            .iter()
            .find(|e| e.name == "unit2-helmet")
            .unwrap();
        assert_eq!(helmet.mesh_path.as_deref(), Some("assets/helmet.glb"));
        assert_eq!(helmet.render_size, [1.0; 3]);
        assert!(helmet.linear_velocity[1] > 3.0);
        assert!(Vec3::from_array(helmet.angular_velocity).length() > 5.0);
        sim.step_ticks(20).unwrap();
        let later = sim.snapshot();
        let part = |name: &str| later.entities.iter().find(|e| e.name == name).unwrap();
        let helmet_now = part("unit2-helmet");
        assert_ne!(helmet_now.rotation, helmet.rotation);
        assert!(
            Vec3::from_array(helmet_now.position)
                .distance(Vec3::from_array(part("unit2-core").position))
                > 1.0
        );
    }

    #[test]
    fn invalid_mesh_source_does_not_allocate_a_body() {
        let mut sim = Simulation::from_scene(effect_scene(), Path::new(".")).unwrap();
        for source in ["torch", "missing", "../outside.glb"] {
            let spec = serde_json::from_value(serde_json::json!({
                "name":"fragment","bodyType":"dynamic","meshSource":source
            }))
            .unwrap();
            assert!(!sim.spawn_entity(spec));
        }
        assert_eq!(sim.snapshot().entities.len(), 1);
    }

    #[test]
    fn east_dock_replay_finishes_and_moves_the_props() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/fps-3d");
        let replay = InputLog::from_file(dir.join("replay.json")).unwrap();
        let (snap, _, report) =
            Simulation::verify_determinism(dir.join("scene.toml"), 780, Some(replay), true)
                .unwrap();
        assert!(report.deterministic);
        assert!(
            snap.hud
                .iter()
                .any(|h| matches!(h,HudItem::Text{text,..} if text=="SECTOR CLEAR"))
        );
        for (name, start) in [
            ("drum0", [2.13, 0.53, 2.27]),
            ("case0", [-2.49, 0.46, 3.08]),
        ] {
            let item = snap.entities.iter().find(|e| e.name == name).unwrap();
            assert!(Vec3::from_array(item.position).distance(Vec3::from_array(start)) > 0.5);
        }
    }

    #[test]
    fn light_capacity_still_allows_updates_at_the_limit() {
        let sim = Simulation::from_scene(effect_scene(), Path::new(".")).unwrap();
        let mut core = sim.core.borrow_mut();
        for i in 0..64 {
            assert!(core.set_light_control(&format!("light{i}"), Default::default()));
        }
        assert!(!core.set_light_control("extra", Default::default()));
        assert!(core.set_light_control(
            "light63",
            PointLightUpdateSpec {
                intensity: Some(2.5),
                ..Default::default()
            }
        ));
        assert_eq!(core.point_lights[63].intensity, 2.5);
    }

    fn effect_scene() -> Scene {
        Scene::from_toml_str(r#"[scene]
name = "effects"
mode = "3d"
fixed_dt = 0.125
seed = 73
gravity = [0.0, 0.0, 0.0]
[[entities]]
name = "torch"
tags = ["fx"]
emitter = { rate = 4.0, offset = [1.0, 0.0, 0.0], velocity = [0.0, 0.0, 0.0], spread = 0.0, lifetime = 1.0, color_start = [1.0, 0.0, 0.0, 1.0], color_end = [0.0, 0.0, 1.0, 0.0], size_start = 1.0, size_end = 0.0 }
trail = { width = 0.4, lifetime = 0.5, min_distance = 0.1 }
"#).unwrap()
    }

    #[test]
    fn persistent_emitters_accumulate_and_interpolate_deterministically() {
        let mut a = Simulation::from_scene(effect_scene(), Path::new(".")).unwrap();
        let mut b = Simulation::from_scene(effect_scene(), Path::new(".")).unwrap();
        a.step_ticks(1).unwrap();
        b.step_ticks(1).unwrap();
        assert!(a.snapshot().particles.is_empty());
        a.step_ticks(1).unwrap();
        b.step_ticks(1).unwrap();
        assert_eq!(a.snapshot().particles.len(), 1);
        assert_eq!(a.snapshot().particles[0].position, [1.0, 0.0, 0.0]);
        a.step_ticks(2).unwrap();
        b.step_ticks(2).unwrap();
        assert!(a.snapshot().bit_eq(&b.snapshot()));
        let particle = &a.snapshot().particles[0];
        assert_eq!(particle.color, [0.75, 0.0, 0.25, 0.75]);
        assert_eq!(particle.size, 0.75);
        assert!(a.core.borrow_mut().set_emitter("torch", None));
        a.step_ticks(10).unwrap();
        assert!(a.snapshot().particles.is_empty());
        assert!(
            !a.core
                .borrow_mut()
                .set_emitter("missing", Some(ParticleEmitterDesc::default()))
        );
        assert!(!a.core.borrow_mut().set_trail(
            "torch",
            Some(TrailDesc {
                width: -1.0,
                ..Default::default()
            })
        ));
    }

    #[test]
    fn emitter_jitter_uses_scene_seed_and_current_world_transform() {
        let mut scene = effect_scene();
        scene.entities[0].transform.position = [3.0, 4.0, 0.0];
        scene.entities[0].transform.rotation_deg = [0.0, 0.0, 90.0];
        scene.entities[0].transform.scale = [2.0; 3];
        scene.entities[0].emitter.as_mut().unwrap().spread = 0.75;
        let mut a = Simulation::from_scene(scene.clone(), Path::new(".")).unwrap();
        let mut b = Simulation::from_scene(scene.clone(), Path::new(".")).unwrap();
        scene.scene.seed += 1;
        let mut c = Simulation::from_scene(scene, Path::new(".")).unwrap();
        a.step_ticks(2).unwrap();
        b.step_ticks(2).unwrap();
        c.step_ticks(2).unwrap();
        let position = Vec3::from_array(a.snapshot().particles[0].position);
        assert!(position.distance(Vec3::new(3.0, 6.0, 0.0)) < 1e-5);
        a.step_ticks(1).unwrap();
        b.step_ticks(1).unwrap();
        c.step_ticks(1).unwrap();
        assert!(a.snapshot().bit_eq(&b.snapshot()));
        assert_ne!(a.snapshot().particles, c.snapshot().particles);
        assert!(a.core.borrow_mut().set_emitter(
            "torch",
            Some(ParticleEmitterDesc {
                enabled: false,
                ..Default::default()
            })
        ));
        let count = a.snapshot().particles.len();
        a.step_ticks(1).unwrap();
        assert_eq!(a.snapshot().particles.len(), count);
    }

    #[test]
    fn trails_record_world_motion_taper_and_expire() {
        let mut sim = Simulation::from_scene(effect_scene(), Path::new(".")).unwrap();
        sim.step_ticks(1).unwrap();
        sim.step_ticks(1).unwrap();
        assert_eq!(sim.core.borrow().entities[0].trail_points.len(), 1);
        sim.set_position("torch", [0.05, 0.0, 0.0]).unwrap();
        sim.step_ticks(1).unwrap();
        assert!(sim.snapshot().trails.is_empty());
        sim.set_position("torch", [1.0, 0.0, 0.0]).unwrap();
        sim.step_ticks(1).unwrap();
        let snapshot = sim.snapshot();
        assert_eq!(snapshot.trails.len(), 1);
        assert_eq!(snapshot.trails[0].widths, [0.0, 0.4]);
        assert_eq!(snapshot.trails[0].colors[0][3], 0.0);
        sim.core.borrow_mut().entities[0]
            .trail
            .as_mut()
            .unwrap()
            .enabled = false;
        sim.step_ticks(4).unwrap();
        assert!(sim.snapshot().trails.is_empty());
        assert!(sim.core.borrow().entities[0].trail_points.is_empty());
    }

    #[test]
    fn inspector_generates_live_fields_selection_and_empty_state() {
        let sim = Simulation::from_scene(effect_scene(), Path::new(".")).unwrap();
        let mut snapshot = sim.snapshot();
        sim.inspect_entity(&mut snapshot, usize::MAX);
        assert_eq!(snapshot.debug_lines.len(), 12);
        let text = snapshot
            .hud
            .iter()
            .find_map(|h| {
                if let HudItem::Text { text, .. } = h {
                    Some(text)
                } else {
                    None
                }
            })
            .unwrap();
        for expected in [
            "1 / 1",
            "torch",
            "fx",
            "Body: none",
            "Position:",
            "Rotation",
            "Velocity:",
            "Angular:",
            "Emitter: ON",
            "Trail: ON",
        ] {
            assert!(text.contains(expected), "missing {expected}");
        }
        assert_eq!(snapshot.tick, sim.snapshot().tick);
        let mut empty = sim.core.borrow().scene.clone();
        empty.entities.clear();
        let sim = Simulation::from_scene(empty, Path::new(".")).unwrap();
        let mut snapshot = sim.snapshot();
        sim.inspect_entity(&mut snapshot, 10);
        assert!(snapshot.debug_lines.is_empty());
        assert!(matches!(&snapshot.hud[1], HudItem::Text { text, .. } if text.contains("0 / 0")));
    }

    #[test]
    fn scripts_configure_and_remove_continuous_effects() {
        let dir = std::env::temp_dir().join("kardyn_m11_script_effects");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("effects.ts"), r#"
export function onInit(world: any) {
  world.assert(world.setEmitter("torch", {rate: 8, sizeStart: 0.8, colorEnd: [0,0,1,0]}), "emitter");
  world.assert(world.setTrail("torch", {width: 0.6, minDistance: 0.05}), "trail");
  world.assert(!world.setEmitter("missing", {}), "missing");
}
export function onFixedUpdate(world: any) {
  if (world.tick === 2) {
    world.assert(world.setEmitter("torch", null), "remove emitter");
    world.assert(world.setTrail("torch", null), "remove trail");
  }
}
"#).unwrap();
        let mut scene = effect_scene();
        scene.scripts.push(kardyn_core::ScriptDesc {
            path: "effects.ts".into(),
        });
        let mut sim = Simulation::from_scene(scene, &dir).unwrap();
        assert_eq!(
            sim.core.borrow().entities[0]
                .emitter
                .as_ref()
                .unwrap()
                .size_start,
            0.8
        );
        assert_eq!(
            sim.core.borrow().entities[0].trail.as_ref().unwrap().width,
            0.6
        );
        sim.step_ticks(4).unwrap();
        assert!(sim.core.borrow().entities[0].emitter.is_none());
        assert!(sim.core.borrow().entities[0].trail.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn animation_transitions_capture_and_release_outgoing_states() {
        let scene = Scene::from_toml_str(
            r#"
[scene]
name = "crossfade"
mode = "3d"
[[entities]]
name = "actor"
animation = { playing = true, looping = false, speed = 1.0 }
"#,
        )
        .unwrap();
        let mut sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
        sim.step_ticks(12).unwrap();
        let command = |clip: &str| AnimationControlSpec {
            clip: Some(clip.into()),
            blend_duration: Some(0.5),
            reset_time: true,
            ..Default::default()
        };
        let before = sim.snapshot().entities[0].animation.clone().unwrap();
        assert!(
            sim.core
                .borrow_mut()
                .set_animation_control("actor", command("walk"))
        );
        sim.step_ticks(6).unwrap();
        let first = sim.snapshot().entities[0].animation.clone().unwrap();
        assert_eq!(first.previous_state.as_deref(), Some(&before));
        assert!(first.blend_elapsed > 0.0);
        assert!(
            sim.core
                .borrow_mut()
                .set_animation_control("actor", command("idle"))
        );
        let second = sim.snapshot().entities[0].animation.clone().unwrap();
        assert_eq!(second.previous_state.as_deref(), Some(&first));
        sim.step_ticks(40).unwrap();
        let finished = sim.snapshot().entities[0].animation.clone().unwrap();
        assert!(finished.previous_state.is_none() && finished.blend_duration == 0.0);
        assert!(
            sim.core
                .borrow_mut()
                .set_animation_control("actor", command("walk"))
        );
        assert_eq!(
            sim.snapshot().entities[0]
                .animation
                .as_ref()
                .unwrap()
                .previous_state
                .as_deref(),
            Some(&finished)
        );
    }

    #[test]
    fn rejects_mismatched_replay_metadata_and_immovable_mutations() {
        let scene = Scene::from_toml_str(
            r#"
[scene]
name = "meta-test"
mode = "2d"
seed = 12

[[entities]]
name = "coin"
[entities.transform]
position = [0.0, 1.0, 0.0]
"#,
        )
        .unwrap();

        let bad_replay = InputLog::new("other-scene", 12, 1.0 / 60.0);
        let err = Simulation::from_scene_with_options(
            scene.clone(),
            Path::new("."),
            false,
            Some(bad_replay),
        );
        assert!(err.is_err());

        let mut sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
        assert!(sim.set_velocity("coin", [1.0, 0.0, 0.0]).is_err());
        assert!(sim.apply_impulse("coin", [1.0, 0.0, 0.0]).is_err());
        assert!(sim.set_position("missing", [0.0, 0.0, 0.0]).is_err());
        assert!(sim.set_position("coin", [2.0, 3.0, 0.0]).is_ok());
    }

    #[test]
    fn hot_reload_tracks_imported_modules_and_recovers_from_syntax_errors() {
        let dir = std::env::temp_dir().join("kardyn_rt_hot_reload_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let scene_path = dir.join("scene.toml");
        let consts_path = dir.join("consts.ts");
        let script_path = dir.join("script.ts");

        std::fs::write(
            &scene_path,
            r#"
[scene]
name = "hr-test"
mode = "2d"
seed = 1

[[scripts]]
path = "script.ts"

[[entities]]
name = "marker"
[entities.transform]
position = [0.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        std::fs::write(&consts_path, "export const STEP = 1.0;\n").unwrap();
        std::fs::write(
            &script_path,
            r#"
import { STEP } from "./consts";
export function onFixedUpdate(world: any, _dt: number): void {
  const m = world.getEntity("marker");
  if (m !== null) {
    world.setPosition("marker", m.position.x + STEP, 0, 0);
  }
}
"#,
        )
        .unwrap();

        let mut sim = Simulation::from_scene_file(&scene_path).unwrap();
        sim.step_ticks(2).unwrap();
        let x1 = sim
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "marker")
            .unwrap()
            .position[0];
        assert!((x1 - 2.0).abs() < 1e-4);

        // Wait briefly so filesystem mtime advances cleanly, then write broken syntax.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&consts_path, "export const STEP = @@@;\n").unwrap();
        assert!(sim.check_hot_reload().is_err());

        // Previously working hooks must still run intact after a failed reload.
        sim.step_once().unwrap();
        let x2 = sim
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "marker")
            .unwrap()
            .position[0];
        assert!((x2 - 3.0).abs() < 1e-4);

        // Fixing the imported module triggers reload and applies new STEP = 5.0.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&consts_path, "export const STEP = 5.0;\n").unwrap();
        assert!(sim.check_hot_reload().unwrap());
        sim.step_once().unwrap();
        let x3 = sim
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "marker")
            .unwrap()
            .position[0];
        assert!((x3 - 8.0).abs() < 1e-4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn interactive_host_drives_attached_replay_and_ignores_live_keys() {
        let dir = std::env::temp_dir().join("kardyn_rt_interactive_replay_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let scene_path = dir.join("scene.toml");
        let script_path = dir.join("script.ts");
        std::fs::write(
            &scene_path,
            r#"
[scene]
name = "replay-host"
mode = "2d"
seed = 3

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
export function onFixedUpdate(world: any, _dt: number): void {
  const m = world.getEntity("mover");
  if (m === null) return;
  const dx = world.input.axis("horizontal");
  world.setPosition("mover", m.position.x + dx, 0, 0);
}
"#,
        )
        .unwrap();

        let mut replay = InputLog::new("replay-host", 3, 1.0 / 60.0);
        let mut keys = BTreeSet::new();
        keys.insert("KeyD".to_string());
        replay.record_if_changed(1, &keys, &BTreeMap::new());

        let sim =
            Simulation::from_scene_file_with_options(&scene_path, false, Some(replay.clone()))
                .unwrap();
        let mut host = InteractiveHost::new(scene_path.clone(), sim, Some(replay), None);

        // Pass opposite live key (KeyA); attached replay (KeyD) must take precedence.
        let mut live_keys = BTreeSet::new();
        live_keys.insert("KeyA".to_string());
        host.step_tick(&live_keys).unwrap();
        host.step_tick(&live_keys).unwrap();

        let x = host
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "mover")
            .unwrap()
            .position[0];
        assert!(
            (x - 2.0).abs() < 1e-4,
            "expected replay KeyD movement, got x={x}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn camera_follow_3d_default_offset_renders_non_blank_and_dedups_tags() {
        let scene = Scene::from_toml_str(
            r#"
[scene]
name = "follow-3d"
mode = "3d"
seed = 1
fixed_dt = 0.016666668

[camera]
position = [4.0, 3.0, 6.0]
target = [0.0, 0.0, 0.0]
follow = "hero"

[[entities]]
name = "hero"
tags = ["player", "player", "actor"]
[entities.transform]
position = [1.0, 2.0, 0.0]
[entities.render]
primitive = "box"
color = [0.9, 0.3, 0.2, 1.0]
size = [0.8, 0.8, 0.8]
"#,
        )
        .unwrap();

        // Tight fixed_dt check must reject 0.0166675 against 0.016666668.
        let near_dt_replay = InputLog::new("follow-3d", 1, 0.0166675);
        assert!(
            Simulation::from_scene_with_options(
                scene.clone(),
                Path::new("."),
                false,
                Some(near_dt_replay)
            )
            .is_err()
        );

        let sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
        let cam = sim.camera();
        // Position must preserve initial [4,3,6] offset relative to hero at [1,2,0].
        assert_eq!(cam.target, [1.0, 2.0, 0.0]);
        assert_eq!(cam.position, [5.0, 5.0, 6.0]);

        // Duplicate tags must be deduplicated in find_by_tag.
        let found = sim.core.borrow().find_by_tag("player");
        assert_eq!(found.len(), 1);

        // Rendering the 3D follow scene must produce multiple distinct colors (not blank).
        let snap = sim.snapshot();
        let mut renderer = kardyn_render::HeadlessRenderer::new().unwrap();
        let rgba = renderer
            .render_to_rgba(&snap, &cam, 160, 120, None)
            .unwrap();
        let distinct: std::collections::HashSet<[u8; 4]> =
            rgba.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            distinct.len() > 2,
            "3d camera follow render must not be blank, got {} distinct colors",
            distinct.len()
        );
    }

    #[test]
    fn interactive_host_exit_returns_error_on_unwritable_recording_path() {
        let scene = Scene::from_toml_str(
            r#"
[scene]
name = "rec-err"
mode = "2d"
"#,
        )
        .unwrap();
        let mut sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
        sim.enable_recording();
        // Passing a directory path as file output guarantees write failure on Linux.
        let unwritable_dir = std::env::temp_dir().join("kardyn_unwritable_rec_dir");
        std::fs::create_dir_all(&unwritable_dir).unwrap();
        let mut host = InteractiveHost::new(
            PathBuf::from("scene.toml"),
            sim,
            None,
            Some(unwritable_dir.clone()),
        );
        assert!(host.on_exit().is_err());
        let _ = std::fs::remove_dir_all(&unwritable_dir);
    }

    #[test]
    fn full_audio_recording_preserves_all_events_while_snapshot_stays_bounded() {
        let dir = std::env::temp_dir().join("kardyn_rt_audio_full_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let scene_path = dir.join("scene.toml");
        let script_path = dir.join("script.ts");
        std::fs::write(
            &scene_path,
            r#"
[scene]
name = "audio-full"
mode = "2d"

[[scripts]]
path = "script.ts"

[[audio]]
name = "ping"
frequency_hz = 440.0
duration_secs = 0.02
"#,
        )
        .unwrap();
        std::fs::write(
            &script_path,
            r#"
export function onInit(world: any): void {
  for (let i = 0; i < 4200; i++) {
    world.playSound("ping", 0.5, 1.0);
  }
}
export function onFixedUpdate(world: any): void {
  world.playSound("ping", 0.5, 1.0);
}
"#,
        )
        .unwrap();

        let mut sim = Simulation::from_scene_file_with_config(
            &scene_path,
            SimulationConfig {
                record_full_audio: true,
                ..Default::default()
            },
        )
        .unwrap();
        sim.step_ticks(10).unwrap();

        // Snapshot audio history stays capped at MAX_AUDIO_EVENT_HISTORY (4096),
        // while full offline recording preserves all 4,200 onInit events + 10 tick events.
        let snap = sim.snapshot();
        assert_eq!(snap.audio_events.len(), MAX_AUDIO_EVENT_HISTORY);
        let full = sim.recorded_audio_events();
        assert_eq!(full.len(), 4210);
        assert_eq!(full.first().unwrap().tick, 0);
        assert_eq!(full.last().unwrap().tick, 10);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parent_hierarchy_and_bone_socket_follow_parent_transforms() {
        let foundry_dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/foundry-3d");
        let toml = r#"
[scene]
name = "hierarchy-test"
mode = "3d"
gravity = [0.0, 0.0, 0.0]

[[entities]]
name = "hero"
transform = { position = [2.0, 1.0, 0.0], rotation_deg = [0.0, 90.0, 0.0] }
body = { body_type = "kinematic", fixed_rotation = true }
collider = { shape = "capsule", radius = 0.4, half_height = 0.6 }

[[entities]]
name = "visor"
parent = "hero"
transform = { position = [0.0, 0.5, 1.0] }
render = { primitive = "box", size = [0.2, 0.1, 0.2] }

[[entities]]
name = "arm"
transform = { position = [-3.0, 0.0, 0.0] }
render = { primitive = "mesh", mesh = "assets/robot_arm.gltf" }
animation = { clip = "wave", playing = true, looping = true, speed = 1.0 }

[[entities]]
name = "beacon"
parent = "arm"
parent_bone = "ElbowJoint"
transform = { position = [0.0, 0.4, 0.0] }
render = { primitive = "sphere", size = [0.15, 0.15, 0.15] }
"#;
        let scene = Scene::from_toml_str(toml).unwrap();
        let mut sim = Simulation::from_scene(scene, &foundry_dir).unwrap();
        let snap0 = sim.snapshot();
        let visor0 = snap0.entities.iter().find(|e| e.name == "visor").unwrap();
        // Hero is at [2, 1, 0] rotated +90 deg around Y, so local +Z (0, 0.5, 1) maps to world (+1, +0.5, 0) -> [3, 1.5, 0].
        assert!(
            (visor0.position[0] - 3.0).abs() < 0.02
                && (visor0.position[1] - 1.5).abs() < 0.02
                && visor0.position[2].abs() < 0.02,
            "visor should inherit hero world pos+rot, got {:?}",
            visor0.position
        );

        let beacon0 = snap0
            .entities
            .iter()
            .find(|e| e.name == "beacon")
            .unwrap()
            .position;
        sim.step_ticks(30).unwrap();
        let snap30 = sim.snapshot();
        let beacon30 = snap30
            .entities
            .iter()
            .find(|e| e.name == "beacon")
            .unwrap()
            .position;
        let moved = Vec3::from_array(beacon30).distance(Vec3::from_array(beacon0));
        assert!(
            moved > 0.15,
            "bone-socket child beacon should follow animated Tip joint (moved={moved:.3}, p0={beacon0:?}, p30={beacon30:?})"
        );
    }

    #[test]
    fn panels_preserve_legacy_snapshots_and_bound_desktop_styles() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("panels.ts"),
            r#"export function onFixedUpdate(w) {
                w.ui.panel(0, 0, 1, 1);
                const panel = (border, radius) =>
                    w.ui.panel(0, 0, 1, 1, undefined, undefined, border, radius);
                panel(undefined, undefined);
                panel(undefined, -0);
                panel(-10, -1);
                panel(42, 1);
                panel(5, 0.125);
                for (const bad of [NaN, Infinity, -Infinity, "2", null]) {
                    panel(bad, 0.5);
                    panel(2, bad);
                }
            }"#,
        )
        .unwrap();
        let scene = Scene::from_toml_str(
            "[scene]\nname='panels'\nmode='2d'\n[[scripts]]\npath='panels.ts'",
        )
        .unwrap();
        let mut sim = Simulation::from_scene(scene, dir.path()).unwrap();
        sim.step_once().unwrap();
        let hud = sim.snapshot().hud;
        let styles = hud
            .iter()
            .map(|item| {
                let HudItem::Panel {
                    border_px,
                    roundness,
                    ..
                } = item
                else {
                    panic!("unexpected item {item:?}");
                };
                (*border_px, *roundness)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            styles,
            [
                (2., 0.),
                (2., 0.),
                (2., 0.),
                (0., 0.),
                (24., 0.5),
                (5., 0.125)
            ]
        );
        for item in hud {
            let json = serde_json::to_value(&item).unwrap();
            let square = matches!(item, HudItem::Panel { roundness: 0.0, .. });
            assert_eq!(json.get("roundness").is_none(), square);
            assert!(item.bit_eq(&serde_json::from_value(json).unwrap()));
        }
    }

    #[test]
    fn milestone9_collider_wireframes_bus_volumes_and_hud_panels_work() {
        let dir = std::env::temp_dir().join("kardyn_m9_runtime_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("script.ts"),
            r#"
export function onInit(world: any): void {
  world.assert(world.setAudioBusVolume("music", 0.35), "set music bus");
  world.assert(Math.abs(world.getAudioBusVolume("music") - 0.35) < 1e-4, "read music bus");
  world.assert(!world.setAudioBusVolume("unknown", 0.5), "reject invalid bus");
}
export function onFixedUpdate(world: any): void {
  world.ui.panel(0.05, 0.05, 0.35, 0.14, [0.05, 0.08, 0.12, 0.85], [0.3, 0.8, 1.0, 1.0], 2);
  world.ui.text(0.225, 0.08, "Kardyn v0.3", 1.2, [1, 1, 1, 1], "center");
}
"#,
        )
        .unwrap();
        let toml = r#"
[scene]
name = "m9-test"
mode = "3d"
fixed_dt = 0.016666668
gravity = [0.0, -9.81, 0.0]
seed = 1

[[scripts]]
path = "script.ts"

[[entities]]
name = "floor"
transform = { position = [0.0, 0.0, 0.0] }
body = { body_type = "static" }
collider = { shape = "plane", normal = [0.0, 1.0, 0.0], half_extent = 10.0 }

[[entities]]
name = "hero"
transform = { position = [0.0, 2.0, 0.0] }
body = { body_type = "kinematic" }
collider = { shape = "capsule", half_height = 0.6, radius = 0.35 }

[[entities]]
name = "zone"
transform = { position = [3.0, 1.0, 0.0] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [1.0, 1.0, 1.0], is_sensor = true }
"#;
        let scene = Scene::from_toml_str(toml).unwrap();
        let mut sim = Simulation::from_scene(scene, &dir).unwrap();
        sim.step_ticks(2).unwrap();

        let snap = sim.snapshot();
        assert!(
            snap.hud.iter().any(|h| matches!(h, HudItem::Panel { .. })),
            "expected HudItem::Panel in snapshot"
        );
        assert!(
            snap.hud.iter().any(|h| matches!(
                h,
                HudItem::Text {
                    align: TextAlign::Center,
                    ..
                }
            )),
            "expected centered HudItem::Text in snapshot"
        );
        assert!(
            snap.audio_events
                .iter()
                .any(|e| e.bus_change == Some((AudioBus::Music, 0.35))),
            "expected music bus volume event"
        );

        let wireframes = sim.collider_debug_lines();
        // Plane (6) + 3D Capsule (60) + Box sensor (12) = 78 lines.
        assert!(
            wireframes.len() >= 70,
            "expected rich collider wireframes, got {} lines",
            wireframes.len()
        );
        assert!(
            wireframes
                .iter()
                .any(|l| l.color[0] > 0.9 && l.color[2] > 0.8),
            "expected magenta sensor wireframe color"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bone_hierarchy_cache_reuses_within_epoch_and_invalidates_on_animation_changes() {
        let asset_dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
        let toml = r#"
[scene]
name = "bone-cache-test"
mode = "3d"
fixed_dt = 0.016666668
gravity = [0.0, 0.0, 0.0]
seed = 1

[[entities]]
name = "courier"
transform = { position = [1.0, 0.5, -2.0] }
render = { primitive = "mesh", mesh = "assets/courier.glb", size = [1.0, 1.0, 1.0] }
animation = { clip = "run", playing = true, looping = true, speed = 1.0 }

[[entities]]
name = "gauntlet"
parent = "courier"
parent_bone = "fistR"
transform = { position = [0.05, 0.0, 0.0], scale = [0.2, 0.2, 0.2] }
render = { primitive = "box", size = [0.2, 0.2, 0.2] }
"#;
        let scene = Scene::from_toml_str(toml).unwrap();
        let mut sim = Simulation::from_scene(scene, &asset_dir).unwrap();

        let assert_matches_uncached = |sim: &Simulation, label: &str| {
            let core = sim.core.borrow();
            let p_idx = core.name_to_idx["courier"];
            let c_idx = core.name_to_idx["gauntlet"];
            let loaded = core
                .bone_meshes
                .get("assets/courier.glb")
                .expect("bone mesh must be cached");
            let (b_pos, b_rot, b_scale) = loaded
                .evaluate_node_transform("fistR", core.entities[p_idx].animation.as_ref())
                .expect("fistR bone exists");
            let p_rec = &core.entities[p_idx];
            let c_rec = &core.entities[c_idx];
            let eff_p_scale = p_rec.scale * Vec3::from_array(p_rec.render_size);
            let anchor_pos = p_rec.static_pos + p_rec.static_rot * (b_pos * eff_p_scale);
            let anchor_rot = (p_rec.static_rot * b_rot).normalize();
            let anchor_scale = eff_p_scale * b_scale;
            let expected_pos = anchor_pos + anchor_rot * (c_rec.local_pos * anchor_scale);
            assert!(
                c_rec.static_pos.distance(expected_pos) < 1e-5,
                "{label}: cached bone transform diverged from uncached evaluate_node_transform"
            );
        };

        // Initial sync populates bone_meshes and cached_bone_pose at initial anim_epoch.
        assert_matches_uncached(&sim, "init");
        let epoch_0 = {
            let mut core = sim.core.borrow_mut();
            let p_idx = core.name_to_idx["courier"];
            let c_idx = core.name_to_idx["gauntlet"];
            let e0 = core.entities[p_idx].anim_epoch;
            let cached_before = core.entities[c_idx].cached_bone_pose;
            assert!(cached_before.is_some());
            // Repeated sync within the same epoch reuses the cached bone pose.
            core.sync_hierarchy_transforms();
            assert_eq!(core.entities[c_idx].cached_bone_pose, cached_before);
            e0
        };

        // Stepping advances animation, bumps anim_epoch, and invalidates cached_bone_pose.
        sim.step_ticks(12).unwrap();
        let epoch_1 = {
            let core = sim.core.borrow();
            let p_idx = core.name_to_idx["courier"];
            let c_idx = core.name_to_idx["gauntlet"];
            let e1 = core.entities[p_idx].anim_epoch;
            assert!(e1 > epoch_0, "advancing animation must bump anim_epoch");
            assert_eq!(
                core.entities[c_idx].cached_bone_pose.map(|(_, ep, _)| ep),
                Some(e1)
            );
            e1
        };
        assert_matches_uncached(&sim, "after step_ticks");

        // Manual clip change must also bump anim_epoch and update socket transform.
        assert!(sim.core.borrow_mut().set_animation_control(
            "courier",
            kardyn_script::AnimationControlSpec {
                clip: Some("strike".into()),
                reset_time: true,
                ..Default::default()
            }
        ));
        sim.core.borrow_mut().sync_hierarchy_transforms();
        let epoch_2 =
            sim.core.borrow().entities[sim.core.borrow().name_to_idx["courier"]].anim_epoch;
        assert!(
            epoch_2 > epoch_1,
            "set_animation_control must bump anim_epoch"
        );
        assert_matches_uncached(&sim, "after clip switch");
    }
}

#[cfg(test)]
mod ballistics_tests;

#[cfg(test)]
mod network_script;
