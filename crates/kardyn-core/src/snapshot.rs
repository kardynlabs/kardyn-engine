//! Serializable snapshots of simulation state, tilemap visuals, collisions, audio, and bit-exact diffing.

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

/// Static visual cell from a 2D tilemap, kept separate from gameplay entities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileVisualQuad {
    pub position: [f32; 2],
    pub half_size: f32,
    pub color: [f32; 4],
    pub texture_path: Option<String>,
    pub uv_rect: [f32; 4],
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
    #[serde(default)]
    pub tile_visuals: Vec<TileVisualQuad>,
    pub collisions: Vec<CollisionEvent>,
    #[serde(default)]
    pub audio_events: Vec<AudioEvent>,
    pub logs: Vec<String>,
}

/// First bit-level divergence found between two snapshots at the same tick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotDiff {
    pub tick: u64,
    pub field: String,
    pub detail: String,
}

fn f32_slice_bit_eq(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| x.to_bits() == y.to_bits())
}

impl EntitySnapshot {
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.name == other.name
            && self.tags == other.tags
            && f32_slice_bit_eq(&self.position, &other.position)
            && f32_slice_bit_eq(&self.rotation, &other.rotation)
            && f32_slice_bit_eq(&self.scale, &other.scale)
            && f32_slice_bit_eq(&self.linear_velocity, &other.linear_velocity)
            && f32_slice_bit_eq(&self.angular_velocity, &other.angular_velocity)
            && self.primitive == other.primitive
            && f32_slice_bit_eq(&self.color, &other.color)
            && f32_slice_bit_eq(&self.render_size, &other.render_size)
            && self.mesh_path == other.mesh_path
            && self.texture_path == other.texture_path
            && f32_slice_bit_eq(&self.uv_rect, &other.uv_rect)
            && self.metallic.to_bits() == other.metallic.to_bits()
            && self.roughness.to_bits() == other.roughness.to_bits()
            && self.cast_shadow == other.cast_shadow
    }
}

impl CollisionEvent {
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.tick == other.tick
            && self.entity_a == other.entity_a
            && self.name_a == other.name_a
            && self.entity_b == other.entity_b
            && self.name_b == other.name_b
            && f32_slice_bit_eq(&self.point, &other.point)
            && f32_slice_bit_eq(&self.normal, &other.normal)
    }
}

impl WorldSnapshot {
    /// Bit-exact comparison across all simulation state fields (including `-0.0` vs `+0.0`).
    pub fn first_bit_diff(&self, other: &Self) -> Option<SnapshotDiff> {
        if self.tick != other.tick {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "tick".into(),
                detail: format!("run_a={} run_b={}", self.tick, other.tick),
            });
        }
        if self.elapsed_secs.to_bits() != other.elapsed_secs.to_bits() {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "elapsed_secs".into(),
                detail: format!("run_a={} run_b={}", self.elapsed_secs, other.elapsed_secs),
            });
        }
        if !f32_slice_bit_eq(&self.camera.position, &other.camera.position)
            || !f32_slice_bit_eq(&self.camera.target, &other.camera.target)
            || self.camera.ortho_height.to_bits() != other.camera.ortho_height.to_bits()
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "camera".into(),
                detail: format!("run_a={:?} run_b={:?}", self.camera, other.camera),
            });
        }
        if self.entities.len() != other.entities.len() {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "entities.len".into(),
                detail: format!(
                    "run_a={} run_b={}",
                    self.entities.len(),
                    other.entities.len()
                ),
            });
        }
        for (a, b) in self.entities.iter().zip(other.entities.iter()) {
            if !a.bit_eq(b) {
                return Some(SnapshotDiff {
                    tick: self.tick,
                    field: format!("entity.{}", a.name),
                    detail: format!(
                        "pos_a={:?} pos_b={:?} vel_a={:?} vel_b={:?}",
                        a.position, b.position, a.linear_velocity, b.linear_velocity
                    ),
                });
            }
        }
        if self.collisions.len() != other.collisions.len()
            || !self
                .collisions
                .iter()
                .zip(other.collisions.iter())
                .all(|(a, b)| a.bit_eq(b))
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "collisions".into(),
                detail: format!(
                    "run_a_count={} run_b_count={}",
                    self.collisions.len(),
                    other.collisions.len()
                ),
            });
        }
        if self.audio_events.len() != other.audio_events.len()
            || !self
                .audio_events
                .iter()
                .zip(other.audio_events.iter())
                .all(|(a, b)| {
                    a.tick == b.tick
                        && a.clip == b.clip
                        && a.volume.to_bits() == b.volume.to_bits()
                        && a.pitch.to_bits() == b.pitch.to_bits()
                })
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "audio_events".into(),
                detail: format!(
                    "run_a_count={} run_b_count={}",
                    self.audio_events.len(),
                    other.audio_events.len()
                ),
            });
        }
        if self.logs != other.logs {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "logs".into(),
                detail: format!(
                    "run_a_len={} run_b_len={}",
                    self.logs.len(),
                    other.logs.len()
                ),
            });
        }
        None
    }

    pub fn bit_eq(&self, other: &Self) -> bool {
        self.first_bit_diff(other).is_none()
    }
}
