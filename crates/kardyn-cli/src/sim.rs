//! Simulation runner wiring core, physics, scripting, tilemaps, camera follow, input replay, and hot reload.

use anyhow::{Context, Result};
use glam::{Quat, Vec3};
use kardyn_core::{
    AudioClipDesc, AudioEvent, BodyDesc, BodyType, CameraDesc, ColliderDesc, ColliderShape,
    CollisionEvent, DeterministicRng, EntityAllocator, EntityDesc, EntityId, EntitySnapshot,
    InputLog, InputState, PhysicsMode, RaycastHit, RenderPrimitive, Scene, SimClock, TransformDesc,
    WorldSnapshot,
};
use kardyn_physics::PhysicsWorld;
use kardyn_render::WindowHost;
use kardyn_script::{ScriptEntityView, ScriptHost, ScriptRuntime, SpawnEntitySpec};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime};

struct EntityRecord {
    id: EntityId,
    name: String,
    tags: Vec<String>,
    static_pos: Vec3,
    static_rot: Quat,
    scale: Vec3,
    has_physics: bool,
    primitive: Option<RenderPrimitive>,
    color: [f32; 4],
    render_size: [f32; 3],
    mesh_path: Option<String>,
    texture_path: Option<String>,
    uv_rect: [f32; 4],
    metallic: f32,
    roughness: f32,
    cast_shadow: bool,
}

struct SimCore {
    scene: Scene,
    camera: CameraDesc,
    clock: SimClock,
    rng: DeterministicRng,
    allocator: EntityAllocator,
    entities: Vec<EntityRecord>,
    name_to_idx: HashMap<String, usize>,
    physics: PhysicsWorld,
    input: InputState,
    last_collisions: Vec<CollisionEvent>,
    total_collisions: usize,
    audio_events: Vec<AudioEvent>,
    logs: Vec<String>,
    assertion_failure: Option<String>,
}

impl SimCore {
    fn entity_view(&self, rec: &EntityRecord) -> ScriptEntityView {
        if rec.has_physics
            && let Some(state) = self.physics.body_state(rec.id)
        {
            return ScriptEntityView {
                name: rec.name.clone(),
                tags: rec.tags.clone(),
                position: state.position.to_array(),
                rotation: state.rotation.to_array(),
                linear_velocity: state.linear_velocity.to_array(),
                angular_velocity: state.angular_velocity.to_array(),
            };
        }
        ScriptEntityView {
            name: rec.name.clone(),
            tags: rec.tags.clone(),
            position: rec.static_pos.to_array(),
            rotation: rec.static_rot.to_array(),
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        }
    }

    fn update_camera_follow(&mut self) {
        let Some(target_name) = self.camera.follow.clone() else {
            return;
        };
        let Some(&idx) = self.name_to_idx.get(&target_name) else {
            return;
        };
        let pos = {
            let rec = &self.entities[idx];
            if rec.has_physics
                && let Some(state) = self.physics.body_state(rec.id)
            {
                state.position
            } else {
                rec.static_pos
            }
        };
        let off = Vec3::from_array(self.camera.follow_offset);
        match self.scene.scene.mode {
            PhysicsMode::Mode2D => {
                self.camera.target = [pos.x + off.x, pos.y + off.y, 0.0];
                self.camera.position = [pos.x + off.x, pos.y + off.y, self.camera.position[2]];
            }
            PhysicsMode::Mode3D => {
                self.camera.target = [pos.x, pos.y, pos.z];
                self.camera.position = [pos.x + off.x, pos.y + off.y, pos.z + off.z];
            }
        }
    }

    fn rebuild_name_index(&mut self) {
        self.name_to_idx.clear();
        for (i, rec) in self.entities.iter().enumerate() {
            self.name_to_idx.insert(rec.name.clone(), i);
        }
    }

    fn spawn_dynamic_spec(&mut self, spec: SpawnEntitySpec) -> bool {
        if spec.name.trim().is_empty() || self.name_to_idx.contains_key(&spec.name) {
            return false;
        }
        let mode = self.scene.scene.mode;
        let shape_kind = spec.shape.as_deref().unwrap_or(match mode {
            PhysicsMode::Mode2D => "circle",
            PhysicsMode::Mode3D => "box",
        });

        let (collider_shape, render_prim, render_size) = match shape_kind {
            "box" => {
                let he = spec.half_extents.unwrap_or([0.5, 0.5, 0.5]);
                (
                    ColliderShape::Box { half_extents: he },
                    RenderPrimitive::Box,
                    he,
                )
            }
            "circle" if mode == PhysicsMode::Mode2D => {
                let r = spec.radius.unwrap_or(0.4).max(0.05);
                (
                    ColliderShape::Circle { radius: r },
                    RenderPrimitive::Circle,
                    [r, r, r],
                )
            }
            "sphere" if mode == PhysicsMode::Mode3D => {
                let r = spec.radius.unwrap_or(0.4).max(0.05);
                (
                    ColliderShape::Sphere { radius: r },
                    RenderPrimitive::Sphere,
                    [r, r, r],
                )
            }
            _ => return false,
        };

        let transform = TransformDesc {
            position: spec.position,
            rotation_deg: spec.rotation_deg,
            scale: [1.0, 1.0, 1.0],
        };

        let id = self.allocator.spawn();
        let has_physics = if let Some(bt_str) = &spec.body_type {
            let body_type = match bt_str.as_str() {
                "static" => BodyType::Static,
                "kinematic" => BodyType::Kinematic,
                _ => BodyType::Dynamic,
            };
            let body = BodyDesc {
                body_type,
                mass: spec.mass.max(0.01),
                friction: spec.friction.max(0.0),
                restitution: spec.restitution.clamp(0.0, 2.0),
                linear_velocity: spec.linear_velocity,
                angular_velocity: [0.0; 3],
                linear_damping: 0.02,
                angular_damping: 0.02,
                gravity_scale: 1.0,
                fixed_rotation: spec.fixed_rotation,
            };
            let collider = ColliderDesc {
                shape: collider_shape,
            };
            if self
                .physics
                .add_entity(id, spec.name.clone(), &transform, &body, &collider)
                .is_err()
            {
                self.allocator.despawn(id);
                return false;
            }
            true
        } else {
            false
        };

        let idx = self.entities.len();
        self.name_to_idx.insert(spec.name.clone(), idx);
        self.entities.push(EntityRecord {
            id,
            name: spec.name,
            tags: spec.tags,
            static_pos: transform.position_vec(),
            static_rot: transform.rotation_quat(),
            scale: Vec3::ONE,
            has_physics,
            primitive: Some(render_prim),
            color: spec.color,
            render_size,
            mesh_path: None,
            texture_path: None,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            metallic: 0.05,
            roughness: 0.55,
            cast_shadow: mode == PhysicsMode::Mode3D,
        });
        true
    }

    fn despawn_by_name(&mut self, name: &str) -> bool {
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let rec = self.entities.remove(idx);
        if rec.has_physics {
            let _ = self.physics.remove_entity(rec.id);
        }
        self.allocator.despawn(rec.id);
        self.rebuild_name_index();
        true
    }

    fn snapshot(&self) -> WorldSnapshot {
        let entities = self
            .entities
            .iter()
            .map(|rec| {
                let (pos, rot, lin, ang) = if rec.has_physics
                    && let Some(state) = self.physics.body_state(rec.id)
                {
                    (
                        state.position.to_array(),
                        state.rotation.to_array(),
                        state.linear_velocity.to_array(),
                        state.angular_velocity.to_array(),
                    )
                } else {
                    (
                        rec.static_pos.to_array(),
                        rec.static_rot.to_array(),
                        [0.0; 3],
                        [0.0; 3],
                    )
                };
                EntitySnapshot {
                    id: rec.id,
                    name: rec.name.clone(),
                    tags: rec.tags.clone(),
                    position: pos,
                    rotation: rot,
                    scale: rec.scale.to_array(),
                    linear_velocity: lin,
                    angular_velocity: ang,
                    primitive: rec.primitive,
                    color: rec.color,
                    render_size: rec.render_size,
                    mesh_path: rec.mesh_path.clone(),
                    texture_path: rec.texture_path.clone(),
                    uv_rect: rec.uv_rect,
                    metallic: rec.metallic,
                    roughness: rec.roughness,
                    cast_shadow: rec.cast_shadow,
                }
            })
            .collect();

        WorldSnapshot {
            scene_name: self.scene.scene.name.clone(),
            mode: self.scene.scene.mode,
            tick: self.clock.tick(),
            elapsed_secs: self.clock.elapsed_secs(),
            background: self.scene.scene.background,
            camera: self.camera.clone(),
            lighting: self.scene.lighting.clone().unwrap_or_default(),
            entities,
            collisions: self.last_collisions.clone(),
            audio_events: self.audio_events.clone(),
            logs: self.logs.clone(),
        }
    }
}

impl ScriptHost for SimCore {
    fn tick(&self) -> u64 {
        self.clock.tick()
    }

    fn dt(&self) -> f32 {
        self.clock.fixed_dt()
    }

    fn elapsed_secs(&self) -> f64 {
        self.clock.elapsed_secs()
    }

    fn get_entity(&self, name: &str) -> Option<ScriptEntityView> {
        let &idx = self.name_to_idx.get(name)?;
        Some(self.entity_view(&self.entities[idx]))
    }

    fn list_entities(&self) -> Vec<ScriptEntityView> {
        self.entities.iter().map(|r| self.entity_view(r)).collect()
    }

    fn set_position(&mut self, name: &str, pos: [f32; 3]) {
        if let Some(&idx) = self.name_to_idx.get(name) {
            let rec = &mut self.entities[idx];
            if rec.has_physics {
                let _ = self.physics.set_position(rec.id, Vec3::from_array(pos));
            } else {
                rec.static_pos = Vec3::from_array(pos);
            }
        }
    }

    fn set_velocity(&mut self, name: &str, vel: [f32; 3]) {
        if let Some(&idx) = self.name_to_idx.get(name) {
            let rec = &self.entities[idx];
            if rec.has_physics {
                let _ = self
                    .physics
                    .set_linear_velocity(rec.id, Vec3::from_array(vel));
            }
        }
    }

    fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) {
        if let Some(&idx) = self.name_to_idx.get(name) {
            let rec = &self.entities[idx];
            if rec.has_physics {
                let _ = self
                    .physics
                    .apply_impulse(rec.id, Vec3::from_array(impulse));
            }
        }
    }

    fn spawn_entity(&mut self, spec: SpawnEntitySpec) -> bool {
        self.spawn_dynamic_spec(spec)
    }

    fn despawn_entity(&mut self, name: &str) -> bool {
        self.despawn_by_name(name)
    }

    fn set_camera(&mut self, pos: [f32; 3], target: [f32; 3], ortho_height: Option<f32>) {
        self.camera.position = pos;
        self.camera.target = target;
        if let Some(h) = ortho_height
            && h.is_finite()
            && h > 0.0
        {
            self.camera.ortho_height = h;
        }
    }

    fn play_sound(&mut self, clip: String, volume: f32, pitch: f32) {
        self.audio_events.push(AudioEvent {
            tick: self.clock.tick(),
            clip,
            volume,
            pitch,
        });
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

    fn input_axis(&self, name: &str) -> f32 {
        self.input.axis(name)
    }

    fn raycast(&self, origin: [f32; 3], dir: [f32; 3], max_distance: f32) -> Option<RaycastHit> {
        self.physics
            .raycast(
                Vec3::from_array(origin),
                Vec3::from_array(dir),
                max_distance,
            )
            .ok()
            .flatten()
    }

    fn next_rand(&mut self) -> f32 {
        self.rng.next_f32()
    }

    fn log(&mut self, message: String) {
        self.logs.push(message);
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
    pub total_collisions: usize,
    pub audio_events: usize,
}

/// Complete deterministic simulation session with optional replay, recording, and hot reload.
pub struct Simulation {
    scene_path: Option<PathBuf>,
    base_dir: PathBuf,
    script_paths: Vec<PathBuf>,
    watched_mtimes: HashMap<PathBuf, Option<SystemTime>>,
    core: Rc<RefCell<SimCore>>,
    scripts: ScriptRuntime,
    replay: Option<InputLog>,
    recorder: Option<InputLog>,
}

impl Simulation {
    pub fn from_scene_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let scene = Scene::from_file(path)
            .with_context(|| format!("failed to load scene {}", path.display()))?;
        let base_dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut sim = Self::from_scene(scene, &base_dir)?;
        sim.scene_path = Some(path.to_path_buf());
        sim.record_initial_mtimes();
        Ok(sim)
    }

    pub fn from_scene(scene: Scene, base_dir: &Path) -> Result<Self> {
        let clock = SimClock::new(scene.scene.fixed_dt);
        let rng = DeterministicRng::from_seed(scene.scene.seed);
        let mut allocator = EntityAllocator::new();
        let mut physics =
            PhysicsWorld::new(scene.scene.mode, Vec3::from_array(scene.scene.gravity))?;

        let mut entities = Vec::with_capacity(scene.entities.len());
        let mut name_to_idx = HashMap::with_capacity(scene.entities.len());

        // Expand tilemaps into static merged colliders and visual tile cells.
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
                };
                let collider = ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [span.half_extents[0], span.half_extents[1], 0.1],
                    },
                };
                physics.add_entity(id, name.clone(), &transform, &body, &collider)?;
                let idx = entities.len();
                name_to_idx.insert(name.clone(), idx);
                entities.push(EntityRecord {
                    id,
                    name,
                    tags: vec!["tilemap".into(), tm.name.clone()],
                    static_pos: transform.position_vec(),
                    static_rot: Quat::IDENTITY,
                    scale: Vec3::ONE,
                    has_physics: true,
                    primitive: None,
                    color: [1.0; 4],
                    render_size: [span.half_extents[0], span.half_extents[1], 0.1],
                    mesh_path: None,
                    texture_path: None,
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    metallic: 0.0,
                    roughness: 1.0,
                    cast_shadow: false,
                });
            }

            for (cell_idx, cell) in tm.build_render_cells().into_iter().enumerate() {
                let id = allocator.spawn();
                let name = format!("{}__tile_{}", tm.name, cell_idx);
                let idx = entities.len();
                name_to_idx.insert(name.clone(), idx);
                entities.push(EntityRecord {
                    id,
                    name,
                    tags: vec!["tilemap_visual".into(), tm.name.clone()],
                    static_pos: Vec3::new(cell.center[0], cell.center[1], 0.0),
                    static_rot: Quat::IDENTITY,
                    scale: Vec3::ONE,
                    has_physics: false,
                    primitive: Some(if tm.texture.is_some() {
                        RenderPrimitive::Sprite
                    } else {
                        RenderPrimitive::Box
                    }),
                    color: cell.color,
                    render_size: [cell.half_size, cell.half_size, 0.1],
                    mesh_path: None,
                    texture_path: tm.texture.clone(),
                    uv_rect: cell.uv_rect,
                    metallic: 0.0,
                    roughness: 0.9,
                    cast_shadow: false,
                });
            }
        }

        // Spawn explicit scene entities.
        for ent in &scene.entities {
            let id = allocator.spawn();
            let has_physics = if let (Some(body), Some(collider)) = (&ent.body, &ent.collider) {
                physics.add_entity(id, ent.name.clone(), &ent.transform, body, collider)?;
                true
            } else {
                false
            };

            let props = derive_render_props(ent, scene.scene.mode);
            let idx = entities.len();
            name_to_idx.insert(ent.name.clone(), idx);
            entities.push(EntityRecord {
                id,
                name: ent.name.clone(),
                tags: ent.tags.clone(),
                static_pos: ent.transform.position_vec(),
                static_rot: ent.transform.rotation_quat(),
                scale: ent.transform.scale_vec(),
                has_physics,
                primitive: props.primitive,
                color: props.color,
                render_size: props.render_size,
                mesh_path: props.mesh_path,
                texture_path: props.texture_path,
                uv_rect: props.uv_rect,
                metallic: props.metallic,
                roughness: props.roughness,
                cast_shadow: props.cast_shadow,
            });
        }

        let script_paths: Vec<PathBuf> = scene
            .scripts
            .iter()
            .map(|s| base_dir.join(&s.path))
            .collect();
        let camera = scene.camera.clone().unwrap_or_default();

        let core = Rc::new(RefCell::new(SimCore {
            scene,
            camera,
            clock,
            rng,
            allocator,
            entities,
            name_to_idx,
            physics,
            input: InputState::new(),
            last_collisions: Vec::new(),
            total_collisions: 0,
            audio_events: Vec::new(),
            logs: Vec::new(),
            assertion_failure: None,
        }));
        core.borrow_mut().update_camera_follow();

        let mut scripts = ScriptRuntime::new(core.clone())?;
        for sp in &script_paths {
            scripts
                .load_file(sp)
                .with_context(|| format!("failed to load script {}", sp.display()))?;
        }
        scripts.call_init()?;

        Ok(Self {
            scene_path: None,
            base_dir: base_dir.to_path_buf(),
            script_paths,
            watched_mtimes: HashMap::new(),
            core,
            scripts,
            replay: None,
            recorder: None,
        })
    }

    pub fn with_replay(mut self, log: InputLog) -> Self {
        self.replay = Some(log);
        self
    }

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

    pub fn fixed_dt(&self) -> f32 {
        self.core.borrow().clock.fixed_dt()
    }

    pub fn default_ticks(&self) -> u64 {
        self.core.borrow().scene.scene.default_ticks
    }

    pub fn audio_clips(&self) -> Vec<AudioClipDesc> {
        self.core.borrow().scene.audio.clone()
    }

    pub fn camera(&self) -> CameraDesc {
        self.core.borrow().camera.clone()
    }

    pub fn total_collisions(&self) -> usize {
        self.core.borrow().total_collisions
    }

    fn record_initial_mtimes(&mut self) {
        self.watched_mtimes.clear();
        if let Some(sp) = &self.scene_path {
            self.watched_mtimes.insert(sp.clone(), file_mtime(sp));
        }
        for p in &self.script_paths {
            self.watched_mtimes.insert(p.clone(), file_mtime(p));
        }
    }

    /// Reload all TypeScript scripts in place without resetting physics state.
    pub fn reload_scripts(&mut self) -> Result<()> {
        let t0 = Instant::now();
        self.scripts.reload_files(&self.script_paths)?;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.core
            .borrow_mut()
            .logs
            .push(format!("hot-reloaded {} script(s) in {:.2}ms", self.script_paths.len(), elapsed_ms));
        Ok(())
    }

    /// Poll scene and script file modification times and hot-reload on change.
    pub fn check_hot_reload(&mut self) -> Result<bool> {
        if let Some(scene_path) = self.scene_path.clone() {
            let cur = file_mtime(&scene_path);
            let prev = self.watched_mtimes.get(&scene_path).copied().flatten();
            if cur != prev {
                let mut fresh = Self::from_scene_file(&scene_path)?;
                fresh.replay = self.replay.clone();
                if self.recorder.is_some() {
                    fresh.enable_recording();
                }
                *self = fresh;
                return Ok(true);
            }
        }

        let mut script_changed = false;
        for p in &self.script_paths {
            let cur = file_mtime(p);
            let prev = self.watched_mtimes.get(p).copied().flatten();
            if cur != prev {
                self.watched_mtimes.insert(p.clone(), cur);
                script_changed = true;
            }
        }
        if script_changed {
            self.reload_scripts()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Advance one tick using either explicit live inputs or the attached replay log.
    pub fn step_once_with_input(
        &mut self,
        keys_down: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
    ) -> Result<Vec<CollisionEvent>> {
        let (tick, dt) = {
            let mut core = self.core.borrow_mut();
            let tick = core.clock.advance_tick();
            core.input.advance(keys_down.clone(), axes.clone());
            (tick, core.clock.fixed_dt())
        };

        if let Some(rec) = &mut self.recorder {
            rec.record_if_changed(tick, &keys_down, &axes);
        }

        self.scripts.call_fixed_update(dt)?;

        let collisions = {
            let mut core = self.core.borrow_mut();
            let events = core.physics.step(dt, tick)?;
            core.total_collisions += events.len();
            core.last_collisions = events.clone();
            core.update_camera_follow();
            events
        };

        for ev in &collisions {
            self.scripts.call_collision(ev)?;
        }

        Ok(collisions)
    }

    pub fn step_once(&mut self) -> Result<Vec<CollisionEvent>> {
        let next_tick = self.core.borrow().clock.tick() + 1;
        let (keys, axes) = self
            .replay
            .as_ref()
            .and_then(|log| log.sample(next_tick))
            .map(|f| (f.keys_down.clone(), f.axes.clone()))
            .unwrap_or_default();
        self.step_once_with_input(keys, axes)
    }

    pub fn step_ticks(&mut self, ticks: u64) -> Result<()> {
        for _ in 0..ticks {
            self.step_once()?;
        }
        Ok(())
    }

    pub fn profile_ticks(&mut self, ticks: u64) -> Result<ProfileStats> {
        let total_t0 = Instant::now();
        let mut script_ns = 0u128;
        let mut physics_ns = 0u128;

        for _ in 0..ticks {
            let next_tick = self.core.borrow().clock.tick() + 1;
            let (keys, axes) = self
                .replay
                .as_ref()
                .and_then(|log| log.sample(next_tick))
                .map(|f| (f.keys_down.clone(), f.axes.clone()))
                .unwrap_or_default();

            let (tick, dt) = {
                let mut core = self.core.borrow_mut();
                let tick = core.clock.advance_tick();
                core.input.advance(keys, axes);
                (tick, core.clock.fixed_dt())
            };

            let s0 = Instant::now();
            self.scripts.call_fixed_update(dt)?;
            script_ns += s0.elapsed().as_nanos();

            let p0 = Instant::now();
            let collisions = {
                let mut core = self.core.borrow_mut();
                let events = core.physics.step(dt, tick)?;
                core.total_collisions += events.len();
                core.last_collisions = events.clone();
                core.update_camera_follow();
                events
            };
            physics_ns += p0.elapsed().as_nanos();

            let c0 = Instant::now();
            for ev in &collisions {
                self.scripts.call_collision(ev)?;
            }
            script_ns += c0.elapsed().as_nanos();
        }

        let total_ms = total_t0.elapsed().as_secs_f64() * 1000.0;
        let core = self.core.borrow();
        Ok(ProfileStats {
            scene_name: core.scene.scene.name.clone(),
            mode: core.scene.scene.mode,
            ticks,
            total_ms,
            script_ms: script_ns as f64 / 1_000_000.0,
            physics_ms: physics_ns as f64 / 1_000_000.0,
            ticks_per_sec: if total_ms > 0.0 {
                (ticks as f64) / (total_ms / 1000.0)
            } else {
                0.0
            },
            entity_count: core.entities.len(),
            total_collisions: core.total_collisions,
            audio_events: core.audio_events.len(),
        })
    }

    pub fn set_position(&mut self, name: &str, pos: [f32; 3]) -> bool {
        let exists = self.core.borrow().name_to_idx.contains_key(name);
        if exists {
            self.core.borrow_mut().set_position(name, pos);
        }
        exists
    }

    pub fn set_velocity(&mut self, name: &str, vel: [f32; 3]) -> bool {
        let exists = self.core.borrow().name_to_idx.contains_key(name);
        if exists {
            self.core.borrow_mut().set_velocity(name, vel);
        }
        exists
    }

    pub fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) -> bool {
        let exists = self.core.borrow().name_to_idx.contains_key(name);
        if exists {
            self.core.borrow_mut().apply_impulse(name, impulse);
        }
        exists
    }

    pub fn spawn_entity(&mut self, spec: SpawnEntitySpec) -> bool {
        self.core.borrow_mut().spawn_dynamic_spec(spec)
    }

    pub fn despawn_entity(&mut self, name: &str) -> bool {
        self.core.borrow_mut().despawn_by_name(name)
    }

    pub fn raycast(&self, origin: [f32; 3], dir: [f32; 3], max_distance: f32) -> Option<RaycastHit> {
        self.core.borrow().raycast(origin, dir, max_distance)
    }

    pub fn snapshot(&self) -> WorldSnapshot {
        self.core.borrow().snapshot()
    }
}

/// Adapter exposing [`Simulation`] to the `winit` interactive window loop.
pub struct InteractiveHost {
    scene_path: PathBuf,
    sim: Simulation,
    record_out: Option<PathBuf>,
}

impl InteractiveHost {
    pub fn new(scene_path: PathBuf, sim: Simulation, record_out: Option<PathBuf>) -> Self {
        Self {
            scene_path,
            sim,
            record_out,
        }
    }
}

impl WindowHost for InteractiveHost {
    fn fixed_dt(&self) -> f32 {
        self.sim.fixed_dt()
    }

    fn step_tick(&mut self, keys_down: &BTreeSet<String>) -> Result<()> {
        self.sim
            .step_once_with_input(keys_down.clone(), BTreeMap::new())?;
        Ok(())
    }

    fn check_hot_reload(&mut self) -> Result<bool> {
        let changed = self.sim.check_hot_reload()?;
        if changed {
            println!("[hot-reload] reloaded {}", self.scene_path.display());
        }
        Ok(changed)
    }

    fn snapshot(&self) -> WorldSnapshot {
        self.sim.snapshot()
    }

    fn on_reset(&mut self) -> Result<()> {
        let mut fresh = Simulation::from_scene_file(&self.scene_path)?;
        if self.record_out.is_some() {
            fresh.enable_recording();
        }
        self.sim = fresh;
        println!("[reset] restarted {}", self.scene_path.display());
        Ok(())
    }

    fn on_exit(&mut self) {
        if let (Some(path), Some(log)) = (&self.record_out, self.sim.take_recorded_log()) {
            match log.to_file(path) {
                Ok(()) => println!(
                    "Saved input recording ({} keyframes) to {}",
                    log.frames.len(),
                    path.display()
                ),
                Err(e) => eprintln!("Failed to save input recording: {e}"),
            }
        }
    }
}

struct DerivedRenderProps {
    primitive: Option<RenderPrimitive>,
    color: [f32; 4],
    render_size: [f32; 3],
    mesh_path: Option<String>,
    texture_path: Option<String>,
    uv_rect: [f32; 4],
    metallic: f32,
    roughness: f32,
    cast_shadow: bool,
}

fn derive_render_props(ent: &EntityDesc, mode: PhysicsMode) -> DerivedRenderProps {
    let collider_size = ent.collider.as_ref().map(|c| match &c.shape {
        ColliderShape::Box { half_extents } => *half_extents,
        ColliderShape::Sphere { radius } | ColliderShape::Circle { radius } => {
            [*radius, *radius, *radius]
        }
        ColliderShape::Plane { half_extent, .. } => [*half_extent, 0.1, *half_extent],
    });
    let collider_prim = ent.collider.as_ref().map(|c| match &c.shape {
        ColliderShape::Box { .. } => RenderPrimitive::Box,
        ColliderShape::Sphere { .. } => RenderPrimitive::Sphere,
        ColliderShape::Circle { .. } => RenderPrimitive::Circle,
        ColliderShape::Plane { .. } => RenderPrimitive::Plane,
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
        let cast_shadow = render.cast_shadow.unwrap_or(
            mode == PhysicsMode::Mode3D && render.primitive != RenderPrimitive::Plane,
        );
        DerivedRenderProps {
            primitive: Some(render.primitive),
            color: render.color,
            render_size: size,
            mesh_path: render.mesh.clone(),
            texture_path: render.texture.clone(),
            uv_rect,
            metallic: render.metallic,
            roughness: render.roughness,
            cast_shadow,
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
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            metallic: 0.05,
            roughness: 0.55,
            cast_shadow,
        }
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}
