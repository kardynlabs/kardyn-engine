//! Unified deterministic 2D (Box2D) and 3D (Jolt Physics) physics layer.

mod backend2d;
mod backend3d;

use glam::{Quat, Vec3};
use kardyn_core::{
    BodyDesc, ColliderDesc, CollisionEvent, EntityId, PhysicsMode, RaycastHit, TransformDesc,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PhysicsError {
    #[error("2D physics (Box2D) error: {0}")]
    Box2D(String),
    #[error("3D physics (Jolt) error: {0}")]
    Jolt3D(String),
    #[error("unsupported collider for physics mode: {0}")]
    UnsupportedCollider(String),
    #[error("unknown physics entity: {0}")]
    UnknownEntity(EntityId),
}

/// Snapshot of a rigid body's kinematic state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyState {
    pub position: Vec3,
    pub rotation: Quat,
    pub linear_velocity: Vec3,
    pub angular_velocity: Vec3,
}

enum Backend {
    Mode2D(backend2d::Physics2D),
    Mode3D(Box<backend3d::Physics3D>),
}

/// Unified physics world backed by Box2D (2D) or Jolt Physics (3D).
pub struct PhysicsWorld {
    mode: PhysicsMode,
    backend: Backend,
}

impl PhysicsWorld {
    pub fn new(mode: PhysicsMode, gravity: Vec3) -> Result<Self, PhysicsError> {
        let backend = match mode {
            PhysicsMode::Mode2D => Backend::Mode2D(backend2d::Physics2D::new(gravity)?),
            PhysicsMode::Mode3D => Backend::Mode3D(Box::new(backend3d::Physics3D::new(gravity)?)),
        };
        Ok(Self { mode, backend })
    }

    pub fn mode(&self) -> PhysicsMode {
        self.mode
    }

    pub fn add_entity(
        &mut self,
        id: EntityId,
        name: String,
        transform: &TransformDesc,
        body: &BodyDesc,
        collider: &ColliderDesc,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.add_entity(id, name, transform, body, collider),
            Backend::Mode3D(w) => w.add_entity(id, name, transform, body, collider),
        }
    }

    pub fn step(&mut self, dt: f32, tick: u64) -> Result<Vec<CollisionEvent>, PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => Ok(w.step(dt, tick)),
            Backend::Mode3D(w) => w.step(dt, tick),
        }
    }

    pub fn body_state(&self, id: EntityId) -> Option<BodyState> {
        match &self.backend {
            Backend::Mode2D(w) => w.body_state(id),
            Backend::Mode3D(w) => w.body_state(id),
        }
    }

    pub fn remove_entity(&mut self, id: EntityId) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.remove_entity(id),
            Backend::Mode3D(w) => w.remove_entity(id),
        }
    }

    pub fn body_count(&self) -> usize {
        match &self.backend {
            Backend::Mode2D(w) => w.body_count(),
            Backend::Mode3D(w) => w.body_count(),
        }
    }

    pub fn set_position(&mut self, id: EntityId, position: Vec3) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.set_position(id, position),
            Backend::Mode3D(w) => w.set_position(id, position),
        }
    }

    pub fn set_rotation(&mut self, id: EntityId, rotation: Quat) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.set_rotation(id, rotation),
            Backend::Mode3D(w) => w.set_rotation(id, rotation),
        }
    }

    pub fn set_linear_velocity(
        &mut self,
        id: EntityId,
        velocity: Vec3,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.set_linear_velocity(id, velocity),
            Backend::Mode3D(w) => w.set_linear_velocity(id, velocity),
        }
    }

    pub fn apply_impulse(&mut self, id: EntityId, impulse: Vec3) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.apply_impulse(id, impulse),
            Backend::Mode3D(w) => w.apply_impulse(id, impulse),
        }
    }

    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
    ) -> Result<Option<RaycastHit>, PhysicsError> {
        match &self.backend {
            Backend::Mode2D(w) => Ok(w.raycast(origin, direction, max_distance)),
            Backend::Mode3D(w) => w.raycast(origin, direction, max_distance),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::{BodyType, ColliderShape, EntityAllocator};

    fn run_2d_sim() -> (BodyState, Vec<CollisionEvent>, Option<RaycastHit>) {
        let mut alloc = EntityAllocator::new();
        let floor_id = alloc.spawn();
        let ball_id = alloc.spawn();

        let mut world = PhysicsWorld::new(PhysicsMode::Mode2D, Vec3::new(0.0, -9.81, 0.0)).unwrap();
        world
            .add_entity(
                floor_id,
                "floor".into(),
                &TransformDesc {
                    position: [0.0, 0.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: 0.4,
                    restitution: 0.8,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Plane {
                        normal: [0.0, 1.0, 0.0],
                        half_extent: 20.0,
                    },
                },
            )
            .unwrap();

        world
            .add_entity(
                ball_id,
                "ball".into(),
                &TransformDesc {
                    position: [0.0, 4.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 1.0,
                    friction: 0.2,
                    restitution: 0.8,
                    linear_velocity: [1.5, 0.0, 0.0],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Circle { radius: 0.5 },
                },
            )
            .unwrap();

        let mut all_events = Vec::new();
        for tick in 1..=120 {
            let events = world.step(1.0 / 60.0, tick).unwrap();
            all_events.extend(events);
        }

        let state = world.body_state(ball_id).unwrap();
        let hit = world
            .raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 10.0)
            .unwrap();
        (state, all_events, hit)
    }

    fn run_3d_sim() -> (
        BodyState,
        BodyState,
        Vec<CollisionEvent>,
        Option<RaycastHit>,
    ) {
        let mut alloc = EntityAllocator::new();
        let floor_id = alloc.spawn();
        let box_a = alloc.spawn();
        let sphere_b = alloc.spawn();

        let mut world = PhysicsWorld::new(PhysicsMode::Mode3D, Vec3::new(0.0, -9.81, 0.0)).unwrap();
        world
            .add_entity(
                floor_id,
                "floor".into(),
                &TransformDesc::default(),
                &BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: 0.6,
                    restitution: 0.2,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Plane {
                        normal: [0.0, 1.0, 0.0],
                        half_extent: 50.0,
                    },
                },
            )
            .unwrap();

        world
            .add_entity(
                box_a,
                "crate".into(),
                &TransformDesc {
                    position: [0.0, 2.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 2.0,
                    friction: 0.6,
                    restitution: 0.1,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.05,
                    angular_damping: 0.05,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [0.5, 0.5, 0.5],
                    },
                },
            )
            .unwrap();

        world
            .add_entity(
                sphere_b,
                "sphere".into(),
                &TransformDesc {
                    position: [0.1, 4.5, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 1.0,
                    friction: 0.4,
                    restitution: 0.4,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.02,
                    angular_damping: 0.02,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Sphere { radius: 0.4 },
                },
            )
            .unwrap();

        let mut all_events = Vec::new();
        for tick in 1..=120 {
            let events = world.step(1.0 / 60.0, tick).unwrap();
            all_events.extend(events);
        }

        let s_box = world.body_state(box_a).unwrap();
        let s_sphere = world.body_state(sphere_b).unwrap();
        let hit = world
            .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 20.0)
            .unwrap();
        (s_box, s_sphere, all_events, hit)
    }

    #[test]
    fn box2d_is_deterministic_and_reports_collisions_and_raycasts() {
        let (state1, events1, hit1) = run_2d_sim();
        let (state2, events2, hit2) = run_2d_sim();

        assert_eq!(
            state1.position.to_array().map(f32::to_bits),
            state2.position.to_array().map(f32::to_bits)
        );
        assert_eq!(
            state1.linear_velocity.to_array().map(f32::to_bits),
            state2.linear_velocity.to_array().map(f32::to_bits)
        );
        assert_eq!(events1, events2);
        assert_eq!(hit1, hit2);

        assert!(!events1.is_empty(), "expected 2D ball-floor collisions");
        assert!(
            state1.position.y >= 0.4,
            "ball should stay above floor, got {}",
            state1.position.y
        );
        assert!(state1.position.x > 1.0, "ball should travel right");
        let hit = hit1.expect("raycast should hit floor");
        assert_eq!(hit.name, "floor");
        assert!((hit.distance - 5.0).abs() < 0.05);
    }

    #[test]
    fn jolt3d_is_deterministic_and_reports_collisions_and_raycasts() {
        let (box1, sph1, events1, hit1) = run_3d_sim();
        let (box2, sph2, events2, hit2) = run_3d_sim();

        assert_eq!(
            box1.position.to_array().map(f32::to_bits),
            box2.position.to_array().map(f32::to_bits)
        );
        assert_eq!(
            sph1.position.to_array().map(f32::to_bits),
            sph2.position.to_array().map(f32::to_bits)
        );
        assert_eq!(events1, events2);
        assert_eq!(hit1, hit2);

        assert!(!events1.is_empty(), "expected 3D collision events");
        assert!(
            box1.position.y >= 0.45 && box1.position.y <= 0.65,
            "crate should rest on floor, got {}",
            box1.position.y
        );
        assert!(hit1.is_some(), "expected 3D downward raycast hit");
    }

    #[test]
    fn runtime_spawn_and_despawn_work_in_both_2d_and_3d() {
        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let mut alloc = EntityAllocator::new();
            let id = alloc.spawn();
            let mut world = PhysicsWorld::new(mode, Vec3::new(0.0, -9.81, 0.0)).unwrap();
            let shape = match mode {
                PhysicsMode::Mode2D => ColliderShape::Circle { radius: 0.5 },
                PhysicsMode::Mode3D => ColliderShape::Sphere { radius: 0.5 },
            };
            world
                .add_entity(
                    id,
                    "temp".into(),
                    &TransformDesc {
                        position: [0.0, 2.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Dynamic,
                        mass: 1.0,
                        friction: 0.3,
                        restitution: 0.2,
                        linear_velocity: [0.0; 3],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 1.0,
                        fixed_rotation: true,
                    },
                    &ColliderDesc { shape },
                )
                .unwrap();
            assert_eq!(world.body_count(), 1);
            world.step(1.0 / 60.0, 1).unwrap();
            assert!(world.body_state(id).is_some());
            world.remove_entity(id).unwrap();
            assert_eq!(world.body_count(), 0);
            assert!(world.body_state(id).is_none());
        }
    }

    #[test]
    fn box2d_wall_begin_contact_reports_real_horizontal_normal() {
        let mut alloc = EntityAllocator::new();
        let wall = alloc.spawn();
        let mover = alloc.spawn();
        let mut world = PhysicsWorld::new(PhysicsMode::Mode2D, Vec3::ZERO).unwrap();

        world
            .add_entity(
                wall,
                "wall".into(),
                &TransformDesc {
                    position: [1.0, 0.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: 0.3,
                    restitution: 0.0,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 0.0,
                    fixed_rotation: true,
                },
                &ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [0.2, 2.0, 0.1],
                    },
                },
            )
            .unwrap();

        // Slow velocity below hit_event_threshold (0.1) so it triggers begin-touch rather than hit-event.
        world
            .add_entity(
                mover,
                "mover".into(),
                &TransformDesc {
                    position: [0.28, 0.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 1.0,
                    friction: 0.3,
                    restitution: 0.0,
                    linear_velocity: [0.08, 0.0, 0.0],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 0.0,
                    fixed_rotation: true,
                },
                &ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [0.5, 0.5, 0.1],
                    },
                },
            )
            .unwrap();

        let mut found = None;
        for tick in 1..=90 {
            for ev in world.step(1.0 / 60.0, tick).unwrap() {
                found = Some(ev);
            }
            if found.is_some() {
                break;
            }
        }
        let ev = found.expect("expected wall begin contact");
        assert!(
            ev.normal[0].abs() > 0.9 && ev.normal[1].abs() < 0.1,
            "expected horizontal wall normal, got {:?}",
            ev.normal
        );
        assert!(
            (ev.point[0] - 0.8).abs() < 0.15,
            "expected contact point near x=0.8, got {:?}",
            ev.point
        );
    }

    #[test]
    fn kinematic_initial_velocity_moves_in_both_2d_and_3d() {
        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let mut alloc = EntityAllocator::new();
            let id = alloc.spawn();
            let mut world = PhysicsWorld::new(mode, Vec3::ZERO).unwrap();
            let shape = match mode {
                PhysicsMode::Mode2D => ColliderShape::Box {
                    half_extents: [0.5, 0.5, 0.1],
                },
                PhysicsMode::Mode3D => ColliderShape::Box {
                    half_extents: [0.5, 0.5, 0.5],
                },
            };
            world
                .add_entity(
                    id,
                    "plat".into(),
                    &TransformDesc {
                        position: [10.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Kinematic,
                        mass: 1.0,
                        friction: 0.5,
                        restitution: 0.0,
                        linear_velocity: [1.0, 0.0, 0.0],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 0.0,
                        fixed_rotation: true,
                    },
                    &ColliderDesc { shape },
                )
                .unwrap();
            for tick in 1..=5 {
                world.step(1.0 / 60.0, tick).unwrap();
            }
            let pos = world.body_state(id).unwrap().position;
            let expected_x = 10.0 + 5.0 / 60.0;
            assert!(
                (pos.x - expected_x).abs() < 1e-3,
                "mode={mode:?} expected x~{expected_x}, got {}",
                pos.x
            );
        }
    }
}
