//! Core simulation primitives for Kardyn.

pub mod abilities;
pub mod animation;
pub mod animation_motion;
pub mod audio;
pub mod clock;
pub mod combat;
pub mod components;
pub mod entity;
pub mod ik;
pub mod impacts;
pub mod input;
pub mod inventory;
pub mod localization;
pub mod menu;
pub mod mixing;
pub mod npc;
pub mod particles;
pub mod pool;
pub mod rng;
pub mod scene;
pub mod snapshot;
pub mod terrain;
pub mod touch;

pub use audio::{
    AudioBus, AudioBusVolumes, AudioClipDesc, AudioError, AudioEvent, DecodedAudio,
    compute_spatial_pan_and_gain, decode_audio_bytes, decode_audio_file, decode_ogg_bytes,
    decode_wav_bytes, decode_wav_file, mix_events_pcm, mix_events_stereo_pcm, stereo_pan_gains,
    write_wav_mono_i16, write_wav_stereo_i16,
};
pub use clock::SimClock;
pub use entity::{EntityAllocator, EntityId};
pub use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
pub use input::{InputError, InputFrame, InputLog, InputState, normalize_mouse_button};
pub use rng::DeterministicRng;
pub use scene::{
    AlphaMode, AnimationDesc, BodyDesc, BodyType, CameraDesc, ColliderDesc, ColliderShape,
    EntityDesc, JointDesc, JointKind, LightingDesc, ParticleEmitterDesc, PhysicsMode,
    PlanarReflection, PointLightDesc, PostProcessDesc, PrefabFile, PrefabTemplate, ReflectionProbe,
    RenderDesc, RenderPrimitive, Scene, SceneError, SceneMeta, ScriptDesc, SpriteAtlasDesc,
    TileColliderSpan, TileRenderCell, TilemapDesc, TrailDesc, TransformDesc, ValidationIssue,
};
pub use snapshot::{
    AnimationState, CollisionEvent, DebugLine, EntitySnapshot, HudItem, ParticleSnapshot, RaySpan,
    RaycastHit, RoundImpact, RoundSpec, SnapshotDiff, TextAlign, TileVisualQuad, TrailSegment,
    WorldSnapshot,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Load, resolve prefabs, and validate a scene descriptor from disk.
pub fn load_scene_from_path(path: impl AsRef<std::path::Path>) -> Result<Scene, SceneError> {
    Scene::from_file(path)
}
