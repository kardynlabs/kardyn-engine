//! Serializable snapshots of simulation state, tilemap visuals, collisions, audio, and bit-exact diffing.

use crate::{
    AlphaMode, AudioEvent, CameraDesc, EntityId, LightingDesc, PhysicsMode, PointLightDesc,
    PostProcessDesc, RenderPrimitive,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollisionEvent {
    pub tick: u64,
    pub entity_a: EntityId,
    pub name_a: String,
    pub entity_b: EntityId,
    pub name_b: String,
    pub point: [f32; 3],
    pub normal: [f32; 3],
    #[serde(default)]
    pub is_sensor: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RaycastHit {
    pub entity: EntityId,
    pub name: String,
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
}

/// A solid intersected by a finite 3D ray. Open surfaces and clipped
/// intervals have no known exit within range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RaySpan {
    pub entry: RaycastHit,
    pub exit: Option<RaycastHit>,
}

/// Single native hitscan request in game units. Unknown materials stop a shot.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundSpec {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub max_distance: f32,
    pub exclude: Option<String>,
    pub energy: f32,
    pub momentum: f32,
    pub resistance_by_tag: BTreeMap<String, f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoundImpact {
    pub span: RaySpan,
    pub energy_in: f32,
    pub energy_out: f32,
    pub impulse: f32,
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

/// Deterministic runtime animation playback state captured in [`EntitySnapshot`],
/// including optional crossfade blending from a previous clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<Box<crate::animation_motion::MotionState>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ik: Vec<crate::ik::Constraint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Box<crate::animation::MachineState>>,
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mix: Option<Box<crate::mixing::AnimationMix>>,
    pub playing: bool,
    pub looping: bool,
    pub speed: f32,
    pub time: f32,
    #[serde(default)]
    pub previous_clip: Option<String>,
    /// Frozen outgoing playback state, preserving interrupted crossfades.
    #[serde(default)]
    pub previous_state: Option<Box<AnimationState>>,
    #[serde(default)]
    pub previous_time: f32,
    #[serde(default)]
    pub previous_looping: bool,
    #[serde(default)]
    pub blend_elapsed: f32,
    #[serde(default)]
    pub blend_duration: f32,
}

impl Default for AnimationState {
    fn default() -> Self {
        Self {
            ik: Vec::new(),
            machine: None,
            clip: None,
            mix: None,
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.0,
            motion: None,
            previous_clip: None,
            previous_state: None,
            previous_time: 0.0,
            previous_looping: true,
            blend_elapsed: 0.0,
            blend_duration: 0.0,
        }
    }
}

impl AnimationState {
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.previous_state
            .as_deref()
            .zip(other.previous_state.as_deref())
            .map_or(
                self.previous_state.is_none() && other.previous_state.is_none(),
                |(a, b)| a.bit_eq(b),
            )
            && self.machine == other.machine
            && self.ik.len() == other.ik.len()
            && self.ik.iter().zip(&other.ik).all(|(a, b)| a.bit_eq(b))
            && self.clip == other.clip
            && self.mix == other.mix
            && self.playing == other.playing
            && self.looping == other.looping
            && self.speed.to_bits() == other.speed.to_bits()
            && self.time.to_bits() == other.time.to_bits()
            && self.motion == other.motion
            && self.previous_clip == other.previous_clip
            && self.previous_time.to_bits() == other.previous_time.to_bits()
            && self.previous_looping == other.previous_looping
            && self.blend_elapsed.to_bits() == other.blend_elapsed.to_bits()
            && self.blend_duration.to_bits() == other.blend_duration.to_bits()
    }
}

/// Deterministic single particle captured in [`WorldSnapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleSnapshot {
    /// Tail relative to the particle head in the same coordinate space.
    #[serde(default)]
    pub tail_offset: [f32; 3],
    #[serde(default)]
    pub camera_space: bool,
    pub position: [f32; 3],
    pub color: [f32; 4],
    pub size: f32,
}

impl ParticleSnapshot {
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.camera_space == other.camera_space
            && f32_slice_bit_eq(&self.tail_offset, &other.tail_offset)
            && f32_slice_bit_eq(&self.position, &other.position)
            && f32_slice_bit_eq(&self.color, &other.color)
            && self.size.to_bits() == other.size.to_bits()
    }
}

/// Camera-facing ribbon segment with independently tapered endpoints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrailSegment {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub widths: [f32; 2],
    pub colors: [[f32; 4]; 2],
}
impl TrailSegment {
    pub fn bit_eq(&self, other: &Self) -> bool {
        f32_slice_bit_eq(&self.start, &other.start)
            && f32_slice_bit_eq(&self.end, &other.end)
            && f32_slice_bit_eq(&self.widths, &other.widths)
            && self
                .colors
                .iter()
                .zip(&other.colors)
                .all(|(a, b)| f32_slice_bit_eq(a, b))
    }
}

/// World-space line segment for immediate-mode debug gizmos (colliders, raycasts, vision cones).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugLine {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub color: [f32; 4],
}

impl DebugLine {
    pub fn bit_eq(&self, other: &Self) -> bool {
        f32_slice_bit_eq(&self.start, &other.start)
            && f32_slice_bit_eq(&self.end, &other.end)
            && f32_slice_bit_eq(&self.color, &other.color)
    }
}

/// Horizontal text alignment for [`HudItem::Text`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "center" | "middle" => Self::Center,
            "right" | "end" => Self::Right,
            _ => Self::Left,
        }
    }
}

/// Screen-space HUD element rendered on top of 2D and 3D scenes in normalized `[0..1, 0..1]` coords.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HudItem {
    Menu {
        state: Box<crate::menu::Menu>,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
    },
    Panel {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill_color: [f32; 4],
        border_color: [f32; 4],
        #[serde(default = "default_border_px")]
        border_px: f32,
        /// Desktop corner radius as a fraction of the shorter side.
        #[serde(default, skip_serializing_if = "square_panel")]
        roundness: f32,
    },
    Bar {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        value: f32,
        bg_color: [f32; 4],
        fill_color: [f32; 4],
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        scale: f32,
        color: [f32; 4],
        #[serde(default)]
        align: TextAlign,
    },
}

fn square_panel(value: &f32) -> bool {
    value.to_bits() == 0
}

fn default_border_px() -> f32 {
    2.0
}

impl HudItem {
    pub fn bit_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Menu { state: a }, Self::Menu { state: b }) => a == b,
            (
                Self::Rect {
                    x: ax,
                    y: ay,
                    w: aw,
                    h: ah,
                    color: ac,
                },
                Self::Rect {
                    x: bx,
                    y: by,
                    w: bw,
                    h: bh,
                    color: bc,
                },
            ) => {
                ax.to_bits() == bx.to_bits()
                    && ay.to_bits() == by.to_bits()
                    && aw.to_bits() == bw.to_bits()
                    && ah.to_bits() == bh.to_bits()
                    && f32_slice_bit_eq(ac, bc)
            }
            (
                Self::Panel {
                    x: ax,
                    y: ay,
                    w: aw,
                    h: ah,
                    fill_color: af,
                    border_color: ab,
                    border_px: ap,
                    roundness: ar,
                },
                Self::Panel {
                    x: bx,
                    y: by,
                    w: bw,
                    h: bh,
                    fill_color: bf,
                    border_color: bb,
                    border_px: bp,
                    roundness: br,
                },
            ) => {
                ax.to_bits() == bx.to_bits()
                    && ay.to_bits() == by.to_bits()
                    && aw.to_bits() == bw.to_bits()
                    && ah.to_bits() == bh.to_bits()
                    && f32_slice_bit_eq(af, bf)
                    && f32_slice_bit_eq(ab, bb)
                    && ap.to_bits() == bp.to_bits()
                    && ar.to_bits() == br.to_bits()
            }
            (
                Self::Bar {
                    x: ax,
                    y: ay,
                    w: aw,
                    h: ah,
                    value: av,
                    bg_color: abg,
                    fill_color: af,
                },
                Self::Bar {
                    x: bx,
                    y: by,
                    w: bw,
                    h: bh,
                    value: bv,
                    bg_color: bbg,
                    fill_color: bf,
                },
            ) => {
                ax.to_bits() == bx.to_bits()
                    && ay.to_bits() == by.to_bits()
                    && aw.to_bits() == bw.to_bits()
                    && ah.to_bits() == bh.to_bits()
                    && av.to_bits() == bv.to_bits()
                    && f32_slice_bit_eq(abg, bbg)
                    && f32_slice_bit_eq(af, bf)
            }
            (
                Self::Text {
                    x: ax,
                    y: ay,
                    text: at,
                    scale: asc,
                    color: ac,
                    align: aa,
                },
                Self::Text {
                    x: bx,
                    y: by,
                    text: bt,
                    scale: bsc,
                    color: bc,
                    align: ba,
                },
            ) => {
                ax.to_bits() == bx.to_bits()
                    && ay.to_bits() == by.to_bits()
                    && at == bt
                    && asc.to_bits() == bsc.to_bits()
                    && f32_slice_bit_eq(ac, bc)
                    && aa == ba
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntitySnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npc: Option<Box<crate::npc::NpcState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combat: Option<Box<crate::combat::CombatState>>,
    pub id: EntityId,
    pub name: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    /// Shared collider grid when the entity renders a heightfield primitive.
    #[serde(default)]
    pub heightfield: Option<crate::ColliderShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain: Option<Box<crate::terrain::TerrainDesc>>,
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
    pub camera_space: bool,
    #[serde(default)]
    pub alpha_mode: Option<AlphaMode>,
    #[serde(default = "default_alpha_cutoff")]
    pub alpha_cutoff: f32,
    #[serde(default)]
    pub double_sided: bool,
    #[serde(default)]
    pub animation: Option<AnimationState>,
}

fn default_alpha_cutoff() -> f32 {
    0.5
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
    /// Native HUD font relative to the current scene's asset root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    pub scene_name: String,
    pub mode: PhysicsMode,
    pub tick: u64,
    pub elapsed_secs: f64,
    pub background: [f32; 4],
    #[serde(default)]
    pub camera: CameraDesc,
    #[serde(default)]
    pub lighting: LightingDesc,
    #[serde(default)]
    pub post_process: PostProcessDesc,
    #[serde(default)]
    pub point_lights: Vec<PointLightDesc>,
    pub entities: Vec<EntitySnapshot>,
    #[serde(default)]
    pub tile_visuals: Vec<TileVisualQuad>,
    #[serde(default)]
    pub particles: Vec<ParticleSnapshot>,
    #[serde(default)]
    pub trails: Vec<TrailSegment>,
    #[serde(default)]
    pub debug_lines: Vec<DebugLine>,
    #[serde(default)]
    pub hud: Vec<HudItem>,
    pub collisions: Vec<CollisionEvent>,
    #[serde(default)]
    pub audio_events: Vec<AudioEvent>,
    #[serde(default)]
    pub state: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inventories: BTreeMap<String, crate::inventory::Contents>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::components::deserialize_components"
    )]
    pub components: BTreeMap<String, crate::components::ComponentMap>,
    #[serde(default, skip_serializing_if = "crate::components::Events::is_empty")]
    pub events: crate::components::Events,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub impacts: BTreeMap<String, crate::impacts::ImpactWatch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub persistent_entities: Vec<String>,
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

fn heightfield_bit_eq(a: &Option<crate::ColliderShape>, b: &Option<crate::ColliderShape>) -> bool {
    use crate::ColliderShape::Heightfield;
    match (a, b) {
        (
            Some(Heightfield {
                rows,
                cols,
                heights,
                scale,
            }),
            Some(Heightfield {
                rows: r,
                cols: c,
                heights: h,
                scale: s,
            }),
        ) => rows == r && cols == c && f32_slice_bit_eq(scale, s) && f32_slice_bit_eq(heights, h),
        _ => a == b,
    }
}

impl EntitySnapshot {
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.name == other.name
            && self.tags == other.tags
            && match (&self.npc, &other.npc) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.mode == b.mode
                        && a.target == b.target
                        && a.waypoint == b.waypoint
                        && a.cooldown_ticks == b.cooldown_ticks
                        && a.memory_ticks == b.memory_ticks
                        && opt_f32_3_bit_eq(a.last_seen, b.last_seen)
                }
                _ => false,
            }
            && match (&self.combat, &other.combat) {
                (None, None) => true,
                (Some(a), Some(b)) => a.bit_eq(b),
                _ => false,
            }
            && f32_slice_bit_eq(&self.position, &other.position)
            && f32_slice_bit_eq(&self.rotation, &other.rotation)
            && f32_slice_bit_eq(&self.scale, &other.scale)
            && f32_slice_bit_eq(&self.linear_velocity, &other.linear_velocity)
            && f32_slice_bit_eq(&self.angular_velocity, &other.angular_velocity)
            && heightfield_bit_eq(&self.heightfield, &other.heightfield)
            && self
                .terrain
                .iter()
                .flat_map(|t| t.bits())
                .eq(other.terrain.iter().flat_map(|t| t.bits()))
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
            && self.camera_space == other.camera_space
            && self.cast_shadow == other.cast_shadow
            && self.alpha_mode == other.alpha_mode
            && self.alpha_cutoff.to_bits() == other.alpha_cutoff.to_bits()
            && self.double_sided == other.double_sided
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
            && self.is_sensor == other.is_sensor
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
        && a.fit_aspect.map(f32::to_bits) == b.fit_aspect.map(f32::to_bits)
        && a.ortho_height.to_bits() == b.ortho_height.to_bits()
        && a.pointer_lock == b.pointer_lock
        && a.follow == b.follow
        && opt_f32_3_bit_eq(a.follow_offset, b.follow_offset)
}

fn lighting_bit_eq(a: &LightingDesc, b: &LightingDesc) -> bool {
    f32_slice_bit_eq(&a.direction, &b.direction)
        && f32_slice_bit_eq(&a.color, &b.color)
        && a.intensity.to_bits() == b.intensity.to_bits()
        && a.shadows == b.shadows
        && opt_f32_3_bit_eq(a.sky_top, b.sky_top)
        && opt_f32_3_bit_eq(a.sky_horizon, b.sky_horizon)
        && a.skybox == b.skybox
        && a.ibl_intensity.to_bits() == b.ibl_intensity.to_bits()
        && a.ibl_diffuse.to_bits() == b.ibl_diffuse.to_bits()
        && a.ibl_specular.to_bits() == b.ibl_specular.to_bits()
        && a.environment_yaw_deg.to_bits() == b.environment_yaw_deg.to_bits()
        && match (a.planar_reflection, b.planar_reflection) {
            (Some(x), Some(y)) => {
                f32_slice_bit_eq(&x.center, &y.center)
                    && f32_slice_bit_eq(&x.half_extents, &y.half_extents)
                    && x.strength.to_bits() == y.strength.to_bits()
                    && x.ripple.to_bits() == y.ripple.to_bits()
                    && x.water == y.water
            }
            (None, None) => true,
            _ => false,
        }
        && match (&a.reflection_probe, &b.reflection_probe) {
            (Some(x), Some(y)) => {
                f32_slice_bit_eq(&x.center, &y.center)
                    && f32_slice_bit_eq(&x.half_extents, &y.half_extents)
                    && x.fade.to_bits() == y.fade.to_bits()
            }
            (None, None) => true,
            _ => false,
        }
}

fn point_light_bit_eq(a: &PointLightDesc, b: &PointLightDesc) -> bool {
    a.name == b.name
        && f32_slice_bit_eq(&a.position, &b.position)
        && f32_slice_bit_eq(&a.color, &b.color)
        && a.intensity.to_bits() == b.intensity.to_bits()
        && a.range.to_bits() == b.range.to_bits()
        && opt_f32_3_bit_eq(a.direction, b.direction)
        && a.cone_deg.map(f32::to_bits) == b.cone_deg.map(f32::to_bits)
        && a.shadow_caster == b.shadow_caster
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
        if self.font != other.font {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "font".into(),
                detail: format!("run_a={:?} run_b={:?}", self.font, other.font),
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
        if self.point_lights.len() != other.point_lights.len()
            || !self
                .point_lights
                .iter()
                .zip(other.point_lights.iter())
                .all(|(a, b)| point_light_bit_eq(a, b))
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "point_lights".into(),
                detail: format!(
                    "run_a_count={} run_b_count={}",
                    self.point_lights.len(),
                    other.point_lights.len()
                ),
            });
        }
        if self.trails.len() != other.trails.len()
            || !self
                .trails
                .iter()
                .zip(&other.trails)
                .all(|(a, b)| a.bit_eq(b))
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "trails".into(),
                detail: "ribbon segments differ".into(),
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
        if self.particles.len() != other.particles.len()
            || !self
                .particles
                .iter()
                .zip(other.particles.iter())
                .all(|(a, b)| a.bit_eq(b))
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "particles".into(),
                detail: format!(
                    "run_a_count={} run_b_count={}",
                    self.particles.len(),
                    other.particles.len()
                ),
            });
        }
        if self.debug_lines.len() != other.debug_lines.len()
            || !self
                .debug_lines
                .iter()
                .zip(other.debug_lines.iter())
                .all(|(a, b)| a.bit_eq(b))
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "debug_lines".into(),
                detail: format!(
                    "run_a_count={} run_b_count={}",
                    self.debug_lines.len(),
                    other.debug_lines.len()
                ),
            });
        }
        if self.hud.len() != other.hud.len()
            || !self
                .hud
                .iter()
                .zip(other.hud.iter())
                .all(|(a, b)| a.bit_eq(b))
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "hud".into(),
                detail: format!(
                    "run_a_count={} run_b_count={}",
                    self.hud.len(),
                    other.hud.len()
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
        if self.post_process.decals.len() != other.post_process.decals.len()
            || self
                .post_process
                .decals
                .iter()
                .zip(&other.post_process.decals)
                .any(|(a, b)| {
                    !f32_slice_bit_eq(&a.position, &b.position)
                        || !f32_slice_bit_eq(&a.normal, &b.normal)
                        || !f32_slice_bit_eq(&a.color, &b.color)
                        || a.depth.to_bits() != b.depth.to_bits()
                        || a.radius.to_bits() != b.radius.to_bits()
                })
            || self.post_process.contact_shadows.to_bits()
                != other.post_process.contact_shadows.to_bits()
            || self.post_process.tonemap != other.post_process.tonemap
            || self.post_process.exposure.to_bits() != other.post_process.exposure.to_bits()
            || self.post_process.bloom_intensity.to_bits()
                != other.post_process.bloom_intensity.to_bits()
            || self.post_process.bloom_threshold.to_bits()
                != other.post_process.bloom_threshold.to_bits()
            || !opt_f32_3_bit_eq(self.post_process.fog_color, other.post_process.fog_color)
            || self.post_process.fog_start.to_bits() != other.post_process.fog_start.to_bits()
            || self.post_process.fog_end.to_bits() != other.post_process.fog_end.to_bits()
            || self.post_process.ssao_intensity.to_bits()
                != other.post_process.ssao_intensity.to_bits()
            || self.post_process.ssao_radius.to_bits() != other.post_process.ssao_radius.to_bits()
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "post_process".into(),
                detail: "post_process settings differ".into(),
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
                        && a.pan.to_bits() == b.pan.to_bits()
                        && opt_f32_3_bit_eq(a.position, b.position)
                        && a.looping == b.looping
                        && a.is_music == b.is_music
                        && a.fade_secs.to_bits() == b.fade_secs.to_bits()
                        && a.bus_change.map(|(bus, v)| (bus, v.to_bits()))
                            == b.bus_change.map(|(bus, v)| (bus, v.to_bits()))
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
        if self.impacts != other.impacts {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "impacts".into(),
                detail: "impact configuration or response differs".into(),
            });
        }
        if let Some(owner) =
            crate::components::first_component_diff(&self.components, &other.components)
        {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: format!("components.{owner}"),
                detail: "component keys or values differ".into(),
            });
        }
        if !self.events.bit_eq(&other.events) {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "events".into(),
                detail: "current or pending events differ".into(),
            });
        }
        if self.persistent_entities != other.persistent_entities {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "persistent_entities".into(),
                detail: "persistent entity names differ".into(),
            });
        }
        if self.inventories != other.inventories {
            let owner = self
                .inventories
                .keys()
                .chain(other.inventories.keys())
                .find(|id| self.inventories.get(*id) != other.inventories.get(*id))
                .unwrap();
            return Some(SnapshotDiff {
                tick: self.tick,
                field: format!("inventories.{owner}"),
                detail: "item counts or equipment differ".into(),
            });
        }
        if self.state != other.state {
            return Some(SnapshotDiff {
                tick: self.tick,
                field: "state".into(),
                detail: format!(
                    "run_a_keys={} run_b_keys={}",
                    self.state.len(),
                    other.state.len()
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
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 5,
            elapsed_secs: 5.0 / 60.0,
            background: [0.1, 0.2, 0.3, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            post_process: PostProcessDesc::default(),
            point_lights: Vec::new(),
            entities: Vec::new(),
            tile_visuals: vec![TileVisualQuad {
                position: [1.0, 2.0],
                half_size: 0.5,
                color: [1.0; 4],
                texture_path: None,
                uv_rect: [0.0, 0.0, 1.0, 1.0],
            }],
            particles: Vec::new(),
            trails: Vec::new(),
            debug_lines: Vec::new(),
            hud: Vec::new(),
            collisions: Vec::new(),
            audio_events: Vec::new(),
            state: BTreeMap::new(),
            inventories: BTreeMap::new(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: Vec::new(),
        }
    }

    #[test]
    fn nested_entity_floats_distinguish_signed_zero() {
        use serde_json::json;
        let arc = json!({"range": 0.0, "halfAngleDeg": 0.0, "direction": [0.0, 0.0, 1.0]});
        let entity = json!({
            "id": {"index": 0, "generation": 1}, "name": "player",
            "position": [0,0,0], "rotation": [0,0,0,1], "scale": [1,1,1],
            "linear_velocity": [0,0,0], "angular_velocity": [0,0,0],
            "color": [1,1,1,1], "render_size": [1,1,1],
            "heightfield": {"shape":"heightfield", "rows":2, "cols":2,
                "heights":[0.0, 1.0, 2.0, 3.0], "scale":[1.0, 1.0, 0.0]},
            "npc": crate::npc::NpcState { last_seen: Some([0.;3]), ..Default::default() },
            "combat": {
                "hits": [], "recoil": [0.0, 0.0, 0.0],
                "swing": {"elapsed":0, "struck":[],
                    "spec":{"damage":1,"hitbox":arc,"knockback":0.0}},
                "abilities": {"effects":{}, "learned":{"zap":{"cooldown":0,
                    "spec":{"cooldownTicks":5,"damage":1,"target":arc}}}}
            }
        });
        let mut a = base_snapshot();
        a.entities
            .push(serde_json::from_value(entity.clone()).unwrap());
        assert!(a.bit_eq(&a.clone()));
        for path in [
            "/heightfield/heights/0",
            "/heightfield/scale/2",
            "/npc/lastSeen/1",
            "/combat/recoil/2",
            "/combat/swing/spec/knockback",
            "/combat/swing/spec/hitbox/direction/0",
            "/combat/swing/spec/hitbox/halfAngleDeg",
            "/combat/abilities/learned/zap/spec/target/range",
            "/combat/abilities/learned/zap/spec/target/direction/1",
        ] {
            let mut changed = entity.clone();
            *changed.pointer_mut(path).unwrap() = json!(-0.0);
            let mut b = base_snapshot();
            b.entities.push(serde_json::from_value(changed).unwrap());
            assert_eq!(
                a.first_bit_diff(&b).map(|d| d.field).as_deref(),
                Some("entity.player"),
                "{path}"
            );
            assert!(!b.bit_eq(&a), "{path}");
        }
    }

    #[test]
    fn components_and_both_event_queues_compare_nested_numbers_exactly() {
        use serde_json::json;
        let mut a = base_snapshot();
        let mut b = base_snapshot();
        for (snapshot, zero) in [(&mut a, 0.0), (&mut b, -0.0)] {
            let payload = json!({"samples":[{"x":zero}],"id":u64::MAX});
            snapshot
                .components
                .entry("pilot".into())
                .or_default()
                .insert("data".into(), payload.clone());
            assert!(snapshot.events.emit(4, "sample".into(), payload));
            assert!(snapshot.bit_eq(&snapshot.clone()));
        }
        assert_eq!(a.first_bit_diff(&b).unwrap().field, "components.pilot");
        b.components
            .get_mut("pilot")
            .unwrap()
            .get_mut("data")
            .unwrap()["samples"][0]["x"] = json!(0.0);
        b.components
            .get_mut("pilot")
            .unwrap()
            .get_mut("data")
            .unwrap()["id"] = json!(u64::MAX - 1);
        assert_eq!(a.first_bit_diff(&b).unwrap().field, "components.pilot");
        b.components.clear();
        assert_eq!(b.first_bit_diff(&a).unwrap().field, "components.pilot");
        assert_eq!(a.first_bit_diff(&b).unwrap().field, "components.pilot");
        a.components.clear();
        assert_eq!(a.first_bit_diff(&b).unwrap().field, "events");
        a.events.advance();
        b.events.advance();
        assert_eq!(a.first_bit_diff(&b).unwrap().field, "events");
    }

    #[test]
    fn environment_snapshot_defaults_are_sparse_and_compare_every_control_by_bits() {
        let mut base = base_snapshot();
        let original = serde_json::to_value(&base).unwrap();
        for key in [
            "ibl_diffuse",
            "ibl_specular",
            "environment_yaw_deg",
            "reflection_probe",
            "planar_reflection",
        ] {
            assert!(original["lighting"].get(key).is_none());
        }
        let legacy: WorldSnapshot = serde_json::from_value(original).unwrap();
        assert_eq!(base.first_bit_diff(&legacy), None);
        base.lighting.skybox = Some("room.png".into());
        base.lighting.reflection_probe = Some(crate::ReflectionProbe {
            center: [0.; 3],
            half_extents: [1.; 3],
            fade: 0.,
        });
        for i in 0..7 {
            let mut changed = base.clone();
            let light = &mut changed.lighting;
            let probe = light.reflection_probe.as_mut().unwrap();
            match i {
                0 => light.ibl_diffuse = 0.5,
                1 => light.ibl_specular = 0.,
                2 => light.environment_yaw_deg = -0.,
                3 => probe.center[0] = -0.,
                4 => probe.half_extents[1] = 3.,
                5 => probe.fade = -0.,
                _ => light.reflection_probe = None,
            }
            let copy: WorldSnapshot =
                serde_json::from_slice(&serde_json::to_vec(&changed).unwrap()).unwrap();
            assert_eq!(changed.first_bit_diff(&copy), None);
            assert_eq!(base.first_bit_diff(&copy).unwrap().field, "lighting");
        }
    }

    #[test]
    fn planar_reflection_snapshots_preserve_every_field_by_bits() {
        let mut base = base_snapshot();
        base.lighting.planar_reflection = Some(crate::PlanarReflection {
            center: [0.; 3],
            half_extents: [1.; 3],
            strength: 0.,
            ripple: 0.,
            water: false,
        });
        for i in 0..6 {
            let mut changed = base.clone();
            let plane = changed.lighting.planar_reflection.as_mut().unwrap();
            match i {
                0 => plane.center[1] = -0.,
                1 => plane.half_extents[2] = 3.,
                2 => plane.strength = -0.,
                3 => plane.ripple = -0.,
                4 => plane.water = true,
                _ => changed.lighting.planar_reflection = None,
            }
            let copy: WorldSnapshot =
                serde_json::from_slice(&serde_json::to_vec(&changed).unwrap()).unwrap();
            assert_eq!(changed.first_bit_diff(&copy), None);
            assert_eq!(base.first_bit_diff(&copy).unwrap().field, "lighting");
        }
    }

    #[test]
    fn legacy_hud_panels_stay_square_and_roundness_is_bit_exact() {
        let mut base = base_snapshot();
        let legacy = serde_json::json!({
            "kind": "panel", "x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0,
            "fill_color": [0.0,0.0,0.0,1.0], "border_color": [1.0,1.0,1.0,1.0],
            "border_px": 2.0
        });
        base.hud
            .push(serde_json::from_value(legacy.clone()).unwrap());
        assert_eq!(serde_json::to_value(&base.hud[0]).unwrap(), legacy);
        for radius in [0.25, -0.0] {
            let mut changed = base.clone();
            let HudItem::Panel { roundness, .. } = &mut changed.hud[0] else {
                unreachable!()
            };
            *roundness = radius;
            let copy: WorldSnapshot =
                serde_json::from_slice(&serde_json::to_vec(&changed).unwrap()).unwrap();
            assert_eq!(changed.first_bit_diff(&copy), None);
            assert_eq!(base.first_bit_diff(&copy).unwrap().field, "hud");
        }
    }

    #[test]
    fn inventory_snapshots_read_legacy_data_and_pinpoint_divergence() {
        let empty = base_snapshot();
        let legacy = serde_json::to_value(&empty).unwrap();
        assert!(legacy.get("inventories").is_none());
        let mut equipped: WorldSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(empty.bit_eq(&equipped));
        let pack = equipped.inventories.entry("pilot".into()).or_default();
        pack.counts.insert("cell".into(), 4);
        pack.equipped.insert("hand".into(), "tool".into());
        let bytes = serde_json::to_vec(&equipped).unwrap();
        let mut other: WorldSnapshot = serde_json::from_slice(&bytes).unwrap();
        assert!(equipped.bit_eq(&other));
        other.inventories.get_mut("pilot").unwrap().equipped.clear();
        for (a, b) in [
            (&empty, &equipped),
            (&equipped, &empty),
            (&equipped, &other),
        ] {
            assert_eq!(a.first_bit_diff(b).unwrap().field, "inventories.pilot");
        }
    }

    #[test]
    fn first_bit_diff_checks_metadata_lighting_camera_and_tile_visuals() {
        let a = base_snapshot();
        assert!(a.bit_eq(&a));

        let mut b = a.clone();
        b.scene_name = "other".into();
        assert_eq!(a.first_bit_diff(&b).unwrap().field, "scene_name");

        let mut font = a.clone();
        font.font = Some("font.ttf".into());
        assert_eq!(a.first_bit_diff(&font).unwrap().field, "font");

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
