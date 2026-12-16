//! Serializable snapshots of simulation state, collisions, audio events, and raycasts.

use crate::{AudioEvent, CameraDesc, EntityId, LightingDesc, PhysicsMode, RenderPrimitive};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollisionEvent {
    pub tick: u64,
    pub entity_a: EntityId,
    pub name_a: String,
    pub entity_b: EntityId,
    pub name_b: String,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RaycastHit {
    pub entity: EntityId,
    pub name: String,
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntitySnapshot {
    pub id: EntityId,
    pub name: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub primitive: Option<RenderPrimitive>,
    pub color: [f32; 4],
    pub render_size: [f32; 3],
    #[serde(default)]
    pub mesh_path: Option<String>,
    #[serde(default)]
    pub texture_path: Option<String>,
    #[serde(default = "default_uv_rect")]
    pub uv_rect: [f32; 4],
    #[serde(default = "default_metallic")]
    pub metallic: f32,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default = "default_cast_shadow")]
    pub cast_shadow: bool,
}

fn default_uv_rect() -> [f32; 4] {
    [0.0, 0.0, 1.0, 1.0]
}

fn default_metallic() -> f32 {
    0.05
}

fn default_roughness() -> f32 {
    0.55
}

fn default_cast_shadow() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub scene_name: String,
    pub mode: PhysicsMode,
    pub tick: u64,
    pub elapsed_secs: f64,
    pub background: [f32; 4],
    #[serde(default)]
    pub camera: CameraDesc,
    #[serde(default)]
    pub lighting: LightingDesc,
    pub entities: Vec<EntitySnapshot>,
    pub collisions: Vec<CollisionEvent>,
    #[serde(default)]
    pub audio_events: Vec<AudioEvent>,
    pub logs: Vec<String>,
}
