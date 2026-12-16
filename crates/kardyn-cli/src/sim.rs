//! Simulation runner wiring core, physics, and scripting together.

use anyhow::{Context, Result};
use glam::{Quat, Vec3};
use kardyn_core::{
    CameraDesc, ColliderShape, CollisionEvent, DeterministicRng, EntityAllocator, EntityDesc,
    EntityId, EntitySnapshot, RaycastHit, RenderPrimitive, Scene, SimClock, WorldSnapshot,
};
use kardyn_physics::PhysicsWorld;
use kardyn_script::{ScriptEntityView, ScriptHost, ScriptRuntime};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

struct EntityRecord {
    id: EntityId,
    name: String,
    static_pos: Vec3,
    static_rot: Quat,
    scale: Vec3,
    has_physics: bool,
    primitive: Option<RenderPrimitive>,
    color: [f32; 4],
    render_size: [f32; 3],
}

struct SimCore {
    scene: Scene,
    clock: SimClock,
    rng: DeterministicRng,
    _allocator: EntityAllocator,
    entities: Vec<EntityRecord>,
    name_to_idx: HashMap<String, usize>,
    physics: PhysicsWorld,
    last_collisions: Vec<CollisionEvent>,
    total_collisions: usize,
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
                position: state.position.to_array(),
                rotation: state.rotation.to_array(),
                linear_velocity: state.linear_velocity.to_array(),
                angular_velocity: state.angular_velocity.to_array(),
            };
        }
        ScriptEntityView {
            name: rec.name.clone(),
            position: rec.static_pos.to_array(),
            rotation: rec.static_rot.to_array(),
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        }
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
                    position: pos,
                    rotation: rot,
                    scale: rec.scale.to_array(),
                    linear_velocity: lin,
                    angular_velocity: ang,
                    primitive: rec.primitive,
                    color: rec.color,
                    render_size: rec.render_size,
                }
            })
            .collect();

        WorldSnapshot {
            scene_name: self.scene.scene.name.clone(),
            mode: self.scene.scene.mode,
            tick: self.clock.tick(),
            elapsed_secs: self.clock.elapsed_secs(),
            background: self.scene.scene.background,
            entities,
            collisions: self.last_collisions.clone(),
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

/// Complete deterministic simulation session.
pub struct Simulation {
    core: Rc<RefCell<SimCore>>,
    scripts: ScriptRuntime,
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
        Self::from_scene(scene, &base_dir)
    }

    pub fn from_scene(scene: Scene, base_dir: &Path) -> Result<Self> {
        let clock = SimClock::new(scene.scene.fixed_dt);
        let rng = DeterministicRng::from_seed(scene.scene.seed);
        let mut allocator = EntityAllocator::new();
        let mut physics =
            PhysicsWorld::new(scene.scene.mode, Vec3::from_array(scene.scene.gravity))?;

        let mut entities = Vec::with_capacity(scene.entities.len());
        let mut name_to_idx = HashMap::with_capacity(scene.entities.len());

        for ent in &scene.entities {
            let id = allocator.spawn();
            let has_physics = if let (Some(body), Some(collider)) = (&ent.body, &ent.collider) {
                physics.add_entity(id, ent.name.clone(), &ent.transform, body, collider)?;
                true
            } else {
                false
            };

            let (primitive, color, render_size) = derive_render_props(ent);
            let idx = entities.len();
            name_to_idx.insert(ent.name.clone(), idx);
            entities.push(EntityRecord {
                id,
                name: ent.name.clone(),
                static_pos: ent.transform.position_vec(),
                static_rot: ent.transform.rotation_quat(),
                scale: ent.transform.scale_vec(),
                has_physics,
                primitive,
                color,
                render_size,
            });
        }

        let script_paths: Vec<PathBuf> = scene
            .scripts
            .iter()
            .map(|s| base_dir.join(&s.path))
            .collect();

        let core = Rc::new(RefCell::new(SimCore {
            scene,
            clock,
            rng,
            _allocator: allocator,
            entities,
            name_to_idx,
            physics,
            last_collisions: Vec::new(),
            total_collisions: 0,
            logs: Vec::new(),
            assertion_failure: None,
        }));

        let mut scripts = ScriptRuntime::new(core.clone())?;
        for sp in script_paths {
            scripts
                .load_file(&sp)
                .with_context(|| format!("failed to load script {}", sp.display()))?;
        }
        scripts.call_init()?;

        Ok(Self { core, scripts })
    }

    pub fn default_ticks(&self) -> u64 {
        self.core.borrow().scene.scene.default_ticks
    }

    pub fn camera(&self) -> CameraDesc {
        self.core
            .borrow()
            .scene
            .camera
            .clone()
            .unwrap_or_default()
    }

    pub fn total_collisions(&self) -> usize {
        self.core.borrow().total_collisions
    }

    pub fn step_once(&mut self) -> Result<Vec<CollisionEvent>> {
        let (tick, dt) = {
            let mut core = self.core.borrow_mut();
            let tick = core.clock.advance_tick();
            (tick, core.clock.fixed_dt())
        };

        self.scripts.call_fixed_update(dt)?;

        let collisions = {
            let mut core = self.core.borrow_mut();
            let events = core.physics.step(dt, tick)?;
            core.total_collisions += events.len();
            core.last_collisions = events.clone();
            events
        };

        for ev in &collisions {
            self.scripts.call_collision(ev)?;
        }

        Ok(collisions)
    }

    pub fn step_ticks(&mut self, ticks: u64) -> Result<()> {
        for _ in 0..ticks {
            self.step_once()?;
        }
        Ok(())
    }

    pub fn snapshot(&self) -> WorldSnapshot {
        self.core.borrow().snapshot()
    }
}

fn derive_render_props(ent: &EntityDesc) -> (Option<RenderPrimitive>, [f32; 4], [f32; 3]) {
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
        let size = render
            .size
            .or(collider_size)
            .unwrap_or([0.5, 0.5, 0.5]);
        (Some(render.primitive), render.color, size)
    } else {
        (
            collider_prim,
            [0.82, 0.84, 0.88, 1.0],
            collider_size.unwrap_or([0.5, 0.5, 0.5]),
        )
    }
}
