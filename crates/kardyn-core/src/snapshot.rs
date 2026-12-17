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

/// Deterministic runtime animation playback state captured in [`EntitySnapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationState {
    #[serde(default)]
    pub clip: Option<String>,
    pub playing: bool,
    pub looping: bool,
    pub speed: f32,
    pub time: f32,
}

impl Default for AnimationState {
    fn default() -> Self {
        Self {
            clip: None,
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.0,
        }
    }
}

impl AnimationState {
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.clip == other.clip
            && self.playing == other.playing
            && self.looping == other.looping
            && self.speed.to_bits() == other.speed.to_bits()
            && self.time.to_bits() == other.time.to_bits()
    }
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
    #[serde(default)]
    pub normal_texture_path: Option<String>,
    #[serde(default)]
    pub metallic_roughness_texture_path: Option<String>,
    #[serde(default = "default_normal_scale")]
    pub normal_scale: f32,
    #[serde(default)]
    pub emissive: [f32; 3],
    #[serde(default = "default_uv_rect")]
    pub uv_rect: [f32; 4],
    #[serde(default = "default_metallic")]
    pub metallic: f32,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default = "default_cast_shadow")]
    pub cast_shadow: bool,
    #[serde(default)]
    pub animation: Option<AnimationState>,
}

fn default_normal_scale() -> f32 {
    1.0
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
            && self.normal_texture_path == other.normal_texture_path
            && self.metallic_roughness_texture_path == other.metallic_roughness_texture_path
            && self.normal_scale.to_bits() == other.normal_scale.to_bits()
            && f32_slice_bit_eq(&self.emissive, &other.emissive)
            && f32_slice_bit_eq(&self.uv_rect, &other.uv_rect)
            && self.metallic.to_bits() == other.metallic.to_bits()
            && self.roughness.to_bits() == other.roughness.to_bits()
            && self.cast_shadow == other.cast_shadow
            && match (&self.animation, &other.animation) {
                (None, None) => true,
                (Some(a), Some(b)) => a.bit_eq(b),
                _ => false,
            }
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

impl TileVisualQuad {
    pub fn bit_eq(&self, other: &Self) -> bool {
        f32_slice_bit_eq(&self.position, &other.position)
            && self.half_size.to_bits() == other.half_size.to_bits()
            && f32_slice_bit_eq(&self.color, &other.color)
            && self.texture_path == other.texture_path
            && f32_slice_bit_eq(&self.uv_rect, &other.uv_rect)
    }
}

fn opt_f32_3_bit_eq(a: Option<[f32; 3]>, b: Option<[f32; 3]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => f32_slice_bit_eq(&x, &y),
        _ => false,
    }
}

fn camera_bit_eq(a: &CameraDesc, b: &CameraDesc) -> bool {
    f32_slice_bit_eq(&a.position, &b.position)
        && f32_slice_bit_eq(&a.target, &b.target)
        && f32_slice_bit_eq(&a.up, &b.up)
        && a.fov_deg.to_bits() == b.fov_deg.to_bits()
        && a.ortho_height.to_bits() == b.ortho_height.to_bits()
        && a.follow == b.follow
        && opt_f32_3_bit_eq(a.follow_offset, b.follow_offset)
}

fn lighting_bit_eq(a: &LightingDesc, b: &LightingDesc) -> bool {
    f32_slice_bit_eq(&a.direction, &b.direction)
        && f32_slice_bit_eq(&a.color, &b.color)
        && a.intensity.to_bits() == b.intensity.to_bits()
        && a.shadows == b.shadows
}

impl WorldSnapshot {
    /// Bit-exact comparison across all snapshot fields (including `-0.0` vs `+0.0`).
    pub fn first_bit_diff(&self, other: &Self) -> Option<SnapshotDiff> {
        if self.scene_name != other.scene_name {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "scene_name".into(),
                detail: format!("run_a={} run_b={}", self.scene_name, other.scene_name),
            });
        }
        if self.mode != other.mode {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "mode".into(),
                detail: format!("run_a={:?} run_b={:?}", self.mode, other.mode),
            });
        }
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
        if !f32_slice_bit_eq(&self.background, &other.background) {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "background".into(),
                detail: format!("run_a={:?} run_b={:?}", self.background, other.background),
            });
        }
        if !camera_bit_eq(&self.camera, &other.camera) {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "camera".into(),
                detail: format!("run_a={:?} run_b={:?}", self.camera, other.camera),
            });
        }
        if !lighting_bit_eq(&self.lighting, &other.lighting) {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "lighting".into(),
                detail: format!("run_a={:?} run_b={:?}", self.lighting, other.lighting),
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
        if self.tile_visuals.len() != other.tile_visuals.len()
            || !self
                .tile_visuals
                .iter()
                .zip(other.tile_visuals.iter())
                .all(|(a, b)| a.bit_eq(b))
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "tile_visuals".into(),
                detail: format!(
                    "run_a_count={} run_b_count={}",
                    self.tile_visuals.len(),
                    other.tile_visuals.len()
                ),
            });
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

#[cfg(test)]
mod tests {
    use super::*;

    fn base_snapshot() -> WorldSnapshot {
        WorldSnapshot {
            scene_name: "demo".into(),
            mode: PhysicsMode::Mode3D,
            tick: 5,
            elapsed_secs: 5.0 / 60.0,
            background: [0.1, 0.2, 0.3, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            entities: Vec::new(),
            tile_visuals: vec![TileVisualQuad {
                position: [1.0, 2.0],
                half_size: 0.5,
                color: [1.0; 4],
                texture_path: None,
                uv_rect: [0.0, 0.0, 1.0, 1.0],
            }],
            collisions: Vec::new(),
            audio_events: Vec::new(),
            logs: Vec::new(),
        }
    }

    #[test]
    fn first_bit_diff_checks_metadata_lighting_camera_and_tile_visuals() {
        let a = base_snapshot();
        assert!(a.bit_eq(&a));

        let mut b = a.clone();
        b.scene_name = "other".into();
        assert_eq!(a.first_bit_diff(&b).unwrap().field, "scene_name");

        let mut c = a.clone();
        c.mode = PhysicsMode::Mode2D;
        assert_eq!(a.first_bit_diff(&c).unwrap().field, "mode");

        let mut d = a.clone();
        d.background[0] = 0.2;
        assert_eq!(a.first_bit_diff(&d).unwrap().field, "background");

        let mut e = a.clone();
        e.lighting.intensity = 2.0;
        assert_eq!(a.first_bit_diff(&e).unwrap().field, "lighting");

        let mut f = a.clone();
        f.camera.fov_deg = 60.0;
        assert_eq!(a.first_bit_diff(&f).unwrap().field, "camera");

        let mut g = a.clone();
        g.tile_visuals[0].position[0] = 2.0;
        assert_eq!(a.first_bit_diff(&g).unwrap().field, "tile_visuals");
    }
}
