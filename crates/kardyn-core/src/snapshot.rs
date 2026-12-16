//! Serializable snapshots of simulation state, collisions, and raycasts.

use crate::{EntityId, PhysicsMode, RenderPrimitive};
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
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub primitive: Option<RenderPrimitive>,
    pub color: [f32; 4],
    pub render_size: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub scene_name: String,
    pub mode: PhysicsMode,
    pub tick: u64,
    pub elapsed_secs: f64,
    pub background: [f32; 4],
    pub entities: Vec<EntitySnapshot>,
    pub collisions: Vec<CollisionEvent>,
    pub logs: Vec<String>,
}
