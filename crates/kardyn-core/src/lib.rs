//! Core simulation primitives for Kardyn.

pub mod clock;
pub mod entity;
pub mod rng;
pub mod scene;
pub mod snapshot;

pub use clock::SimClock;
pub use entity::{EntityAllocator, EntityId};
pub use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
pub use rng::DeterministicRng;
pub use scene::{
    BodyDesc, BodyType, CameraDesc, ColliderDesc, ColliderShape, EntityDesc, PhysicsMode,
    RenderDesc, RenderPrimitive, Scene, SceneError, SceneMeta, ScriptDesc, TransformDesc,
    ValidationIssue,
};
pub use snapshot::{CollisionEvent, EntitySnapshot, RaycastHit, WorldSnapshot};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
