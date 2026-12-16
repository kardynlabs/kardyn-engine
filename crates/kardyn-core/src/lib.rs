//! Core simulation primitives for Kardyn.

pub mod audio;
pub mod clock;
pub mod entity;
pub mod input;
pub mod rng;
pub mod scene;
pub mod snapshot;

pub use audio::{mix_events_pcm, write_wav_mono_i16, AudioClipDesc, AudioEvent};
pub use clock::SimClock;
pub use entity::{EntityAllocator, EntityId};
pub use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
pub use input::{InputError, InputFrame, InputLog, InputState};
pub use rng::DeterministicRng;
pub use scene::{
    BodyDesc, BodyType, CameraDesc, ColliderDesc, ColliderShape, EntityDesc, LightingDesc,
    PhysicsMode, PrefabFile, PrefabTemplate, RenderDesc, RenderPrimitive, Scene, SceneError,
    SceneMeta, ScriptDesc, SpriteAtlasDesc, TileColliderSpan, TileRenderCell, TilemapDesc,
    TransformDesc, ValidationIssue,
};
pub use snapshot::{CollisionEvent, EntitySnapshot, RaycastHit, WorldSnapshot};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
