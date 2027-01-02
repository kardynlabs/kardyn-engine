//! Plain-text TOML and JSON scene representation with prefabs, tilemaps, and schema validation.

use crate::audio::AudioClipDesc;
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SceneError {
    #[error("failed to read scene file {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse TOML scene: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("failed to parse JSON scene: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported scene extension: {0}")]
    UnsupportedFormat(String),
    #[error("failed to load prefab {path}: {message}")]
    Prefab { path: String, message: String },
    #[error("scene validation failed with {0} issue(s):\n{1}")]
    Validation(usize, ValidationReport),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ValidationReport(pub Vec<ValidationIssue>);

impl fmt::Display for ValidationReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (idx, issue) in self.0.iter().enumerate() {
            if idx > 0 {
                writeln!(f)?;
            }
            write!(f, "  - {}: {}", issue.path, issue.message)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhysicsMode {
    #[serde(rename = "2d")]
    Mode2D,
    #[serde(rename = "3d")]
    Mode3D,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub scene: SceneMeta,
    #[serde(default)]
    pub camera: Option<CameraDesc>,
    #[serde(default)]
    pub lighting: Option<LightingDesc>,
    #[serde(default)]
    pub post_process: Option<PostProcessDesc>,
    #[serde(default)]
    pub lights: Vec<PointLightDesc>,
    #[serde(default)]
    pub scripts: Vec<ScriptDesc>,
    #[serde(default)]
    pub audio: Vec<AudioClipDesc>,
    #[serde(default)]
    pub tilemaps: Vec<TilemapDesc>,
    #[serde(default)]
    pub entities: Vec<EntityDesc>,
    #[serde(default)]
    pub joints: Vec<JointDesc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneMeta {
    /// An omitted version denotes the original scene format.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "scene_schema"
    )]
    pub schema_version: Option<u32>,
    pub name: String,
    pub mode: PhysicsMode,
    #[serde(default = "default_fixed_dt")]
    pub fixed_dt: f32,
    #[serde(default = "default_gravity")]
    pub gravity: [f32; 3],
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default = "default_background")]
    pub background: [f32; 4],
    #[serde(default = "default_test_ticks")]
    pub default_ticks: u64,
    /// Scene-relative TrueType file for the native HUD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Optional list of relative scene paths reachable via `world.loadScene(...)` (used by `kardyn package`).
    #[serde(default)]
    pub scenes: Vec<String>,
}

fn scene_schema<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u32>, D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version != 1 {
        return Err(serde::de::Error::custom(format!(
            "unsupported scene schema_version {version} (expected 1)"
        )));
    }
    Ok(Some(version))
}

fn default_fixed_dt() -> f32 {
    1.0 / 60.0
}

fn default_gravity() -> [f32; 3] {
    [0.0, -9.81, 0.0]
}

fn default_seed() -> u64 {
    1
}

fn default_background() -> [f32; 4] {
    [0.08, 0.10, 0.14, 1.0]
}

fn default_test_ticks() -> u64 {
    120
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraDesc {
    /// Capture relative mouse motion on click in native windows.
    #[serde(default)]
    pub pointer_lock: bool,
    #[serde(default = "default_cam_pos")]
    pub position: [f32; 3],
    #[serde(default)]
    pub target: [f32; 3],
    #[serde(default = "default_cam_up")]
    pub up: [f32; 3],
    #[serde(default = "default_fov_deg")]
    pub fov_deg: f32,
    /// For 3D, preserve the horizontal framing at this aspect on narrower views.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_aspect: Option<f32>,
    #[serde(default = "default_ortho_height")]
    pub ortho_height: f32,
    #[serde(default)]
    pub follow: Option<String>,
    #[serde(default)]
    pub follow_offset: Option<[f32; 3]>,
}

fn default_cam_pos() -> [f32; 3] {
    [0.0, 4.0, 10.0]
}

fn default_cam_up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

fn default_fov_deg() -> f32 {
    50.0
}

fn default_ortho_height() -> f32 {
    12.0
}

impl CameraDesc {
    /// Vertical half-extent at unit depth, shared by projection, picking and mesh LOD.
    pub fn tan_half_fov(&self, aspect: f32) -> f32 {
        let tangent = (self.fov_deg.to_radians() * 0.5).tan();
        match self.fit_aspect {
            Some(reference) if aspect > 0.0 && aspect < reference => tangent * (reference / aspect),
            _ => tangent,
        }
    }
}

impl Default for CameraDesc {
    fn default() -> Self {
        Self {
            pointer_lock: false,
            position: default_cam_pos(),
            target: [0.0, 0.0, 0.0],
            up: default_cam_up(),
            fov_deg: default_fov_deg(),
            fit_aspect: None,
            ortho_height: default_ortho_height(),
            follow: None,
            follow_offset: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightingDesc {
    #[serde(default = "default_light_dir")]
    pub direction: [f32; 3],
    #[serde(default = "default_light_color")]
    pub color: [f32; 3],
    #[serde(default = "default_light_intensity")]
    pub intensity: f32,
    #[serde(default = "default_shadows")]
    pub shadows: bool,
    /// Optional 3D sky zenith RGB color for procedural sky gradient.
    #[serde(default)]
    pub sky_top: Option<[f32; 3]>,
    /// Optional 3D sky horizon RGB color for procedural sky gradient.
    #[serde(default)]
    pub sky_horizon: Option<[f32; 3]>,
    /// Optional equirectangular PNG skybox asset path used for sky dome + prefiltered IBL.
    #[serde(default)]
    pub skybox: Option<String>,
    /// Environment IBL intensity multiplier (defaults to `1.0`).
    #[serde(default = "default_ibl_intensity")]
    pub ibl_intensity: f32,
    /// Indirect diffuse multiplier, independent of surface reflections.
    #[serde(default = "default_ibl_intensity", skip_serializing_if = "neutral_ibl")]
    pub ibl_diffuse: f32,
    /// Reflected radiance multiplier, independent of diffuse light.
    #[serde(default = "default_ibl_intensity", skip_serializing_if = "neutral_ibl")]
    pub ibl_specular: f32,
    /// Rotate the sky and both environment lighting lookups around world Y.
    #[serde(default, skip_serializing_if = "zero_yaw")]
    pub environment_yaw_deg: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reflection_probe: Option<ReflectionProbe>,
    /// Opt-in desktop reflection of opaque geometry across a horizontal surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planar_reflection: Option<PlanarReflection>,
}

/// One bounded horizontal mirror. Thickness is the allowed displacement above and below center.y.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanarReflection {
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    pub strength: f32,
    /// UV displacement for animated water. Zero gives a still surface.
    #[serde(default)]
    pub ripple: f32,
    /// Attenuate reflected radiance with the Fresnel response of water.
    #[serde(default)]
    pub water: bool,
}

fn neutral_ibl(value: &f32) -> bool {
    *value == 1.0
}

fn zero_yaw(value: &f32) -> bool {
    value.to_bits() == 0
}

/// Box projection for an environment captured at the box center, in world units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReflectionProbe {
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    /// Fraction of each half extent over which to fade back to distant reflections.
    #[serde(default = "default_probe_fade")]
    pub fade: f32,
}

fn default_probe_fade() -> f32 {
    0.15
}

fn default_ibl_intensity() -> f32 {
    1.0
}

/// Circular world-space projection onto surfaces facing the decal normal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decal {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub radius: f32,
    pub depth: f32,
    pub color: [f32; 4],
}

impl Decal {
    pub const LIMIT: usize = 16;
    pub fn valid(&self) -> bool {
        all_finite(&self.position)
            && glam::Vec3::from_array(self.normal)
                .try_normalize()
                .is_some()
            && self.radius.is_finite()
            && self.radius > 0.0
            && self.depth.is_finite()
            && self.depth > 0.0
            && self.color.iter().all(|v| (0.0..=1.0).contains(v))
    }
}

/// Post-processing and atmospheric distance fog settings for 3D rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostProcessDesc {
    /// Enable ACES filmic tone-mapping on the HDR color buffer.
    #[serde(default)]
    pub tonemap: bool,
    /// Exposure multiplier applied before tone-mapping.
    #[serde(default = "default_exposure")]
    pub exposure: f32,
    /// Additive HDR bloom strength (0.0 disables bloom).
    #[serde(default)]
    pub bloom_intensity: f32,
    /// Luminance threshold above which bright pixels feed the bloom pass.
    #[serde(default = "default_bloom_threshold")]
    pub bloom_threshold: f32,
    /// Optional 3D atmospheric distance fog RGB color.
    #[serde(default)]
    pub fog_color: Option<[f32; 3]>,
    /// Camera distance where linear fog starts.
    #[serde(default = "default_fog_start")]
    pub fog_start: f32,
    /// Camera distance where linear fog reaches full opacity.
    #[serde(default = "default_fog_end")]
    pub fog_end: f32,
    /// Screen-Space Ambient Occlusion strength (0.0 disables SSAO; typical range 0.3..1.2).
    #[serde(default)]
    pub ssao_intensity: f32,
    /// World-space hemisphere sampling radius for SSAO (defaults to `0.6`).
    #[serde(default = "default_ssao_radius")]
    pub ssao_radius: f32,
    #[serde(default)]
    pub contact_shadows: f32,
    #[serde(default)]
    pub decals: Vec<Decal>,
}

fn default_ssao_radius() -> f32 {
    0.6
}

fn default_exposure() -> f32 {
    1.0
}

fn default_bloom_threshold() -> f32 {
    0.95
}

fn default_fog_start() -> f32 {
    12.0
}

fn default_fog_end() -> f32 {
    45.0
}

impl Default for PostProcessDesc {
    fn default() -> Self {
        Self {
            tonemap: false,
            exposure: default_exposure(),
            bloom_intensity: 0.0,
            bloom_threshold: default_bloom_threshold(),
            fog_color: None,
            fog_start: default_fog_start(),
            fog_end: default_fog_end(),
            ssao_intensity: 0.0,
            ssao_radius: default_ssao_radius(),
            contact_shadows: 0.0,
            decals: Vec::new(),
        }
    }
}

/// Dynamic point light or spotlight source for multi-light 3D PBR shading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointLightDesc {
    pub name: String,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default = "default_point_light_color")]
    pub color: [f32; 3],
    #[serde(default = "default_point_light_intensity")]
    pub intensity: f32,
    #[serde(default = "default_point_light_range")]
    pub range: f32,
    /// Optional spotlight aim direction in world space. When set, the light acts as a cone spotlight.
    #[serde(default)]
    pub direction: Option<[f32; 3]>,
    /// Spotlight outer half-cone angle in degrees (defaults to `35.0` when `direction` is set).
    #[serde(default)]
    pub cone_deg: Option<f32>,
    /// When true on a spotlight (`direction` set), renders a dedicated perspective shadow map.
    #[serde(default)]
    pub shadow_caster: bool,
}

impl PointLightDesc {
    /// Shared capacity of the runtime and the native forward renderer.
    pub const LIMIT: usize = 64;
}

fn default_point_light_color() -> [f32; 3] {
    [1.0, 0.92, 0.80]
}

fn default_point_light_intensity() -> f32 {
    4.0
}

fn default_point_light_range() -> f32 {
    10.0
}

/// Cone and swing-twist constraints are specific to Jolt (3D).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JointKind {
    Distance,
    Revolute,
    Fixed,
    Cone,
    #[serde(rename = "swing_twist")]
    SwingTwist,
}

/// Physics joint connecting two rigid-body entities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointDesc {
    pub name: String,
    pub kind: JointKind,
    pub entity_a: String,
    pub entity_b: String,
    #[serde(default)]
    pub anchor_a: [f32; 3],
    #[serde(default)]
    pub anchor_b: Option<[f32; 3]>,
    #[serde(default = "default_joint_axis")]
    pub axis: [f32; 3],
    #[serde(default)]
    pub length: Option<f32>,
    #[serde(default)]
    pub min_length: Option<f32>,
    #[serde(default)]
    pub max_length: Option<f32>,
    #[serde(default)]
    pub limits_deg: Option<[f32; 2]>,
    /// Normal and plane swing half angles. Cone joints require equal values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swing_deg: Option<[f32; 2]>,
    #[serde(default)]
    pub motor_speed: Option<f32>,
    #[serde(default)]
    pub max_motor_torque: Option<f32>,
    #[serde(default)]
    pub collide_connected: bool,
}

fn default_joint_axis() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}

fn default_light_dir() -> [f32; 3] {
    [0.45, 0.85, 0.55]
}

fn default_light_color() -> [f32; 3] {
    [1.0, 0.96, 0.90]
}

fn default_light_intensity() -> f32 {
    1.25
}

fn default_shadows() -> bool {
    true
}

impl Default for LightingDesc {
    fn default() -> Self {
        Self {
            direction: default_light_dir(),
            color: default_light_color(),
            intensity: default_light_intensity(),
            shadows: default_shadows(),
            sky_top: None,
            sky_horizon: None,
            skybox: None,
            ibl_intensity: default_ibl_intensity(),
            ibl_diffuse: default_ibl_intensity(),
            ibl_specular: default_ibl_intensity(),
            environment_yaw_deg: 0.0,
            reflection_probe: None,
            planar_reflection: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptDesc {
    pub path: String,
}

/// Reusable entity template stored in a plain-text `.toml` or `.json` prefab file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefabFile {
    pub entity: PrefabTemplate,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefabTemplate {
    #[serde(default)]
    pub transform: Option<TransformDesc>,
    #[serde(default)]
    pub body: Option<BodyDesc>,
    #[serde(default)]
    pub collider: Option<ColliderDesc>,
    #[serde(default)]
    pub render: Option<RenderDesc>,
    #[serde(default)]
    pub animation: Option<AnimationDesc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<u32>,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// 2D grid tilemap with optional automatic solid Box2D collider merging.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TilemapDesc {
    pub name: String,
    #[serde(default)]
    pub origin: [f32; 2],
    #[serde(default = "default_tile_size")]
    pub tile_size: f32,
    pub width: u32,
    pub height: u32,
    /// Row-major tile IDs from top row (`row = 0`) to bottom row (`row = height - 1`). 0 means empty.
    pub tiles: Vec<u32>,
    #[serde(default)]
    pub solid_tiles: Vec<u32>,
    #[serde(default)]
    pub palette: HashMap<String, [f32; 4]>,
    #[serde(default)]
    pub texture: Option<String>,
    #[serde(default)]
    pub atlas_cols: Option<u32>,
    #[serde(default)]
    pub atlas_rows: Option<u32>,
    #[serde(default = "default_friction")]
    pub friction: f32,
    #[serde(default)]
    pub restitution: f32,
}

fn default_tile_size() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityDesc {
    pub name: String,
    #[serde(default)]
    pub prefab: Option<String>,
    /// Optional parent entity name. When set, `transform` is in parent local space.
    #[serde(default)]
    pub parent: Option<String>,
    /// Optional glTF node/bone name on the parent entity's mesh to attach as a skeletal socket.
    #[serde(default)]
    pub parent_bone: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub transform: TransformDesc,
    #[serde(default)]
    pub body: Option<BodyDesc>,
    #[serde(default)]
    pub collider: Option<ColliderDesc>,
    #[serde(default)]
    pub render: Option<RenderDesc>,
    #[serde(default)]
    pub animation: Option<AnimationDesc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<u32>,
    #[serde(default)]
    pub emitter: Option<ParticleEmitterDesc>,
    #[serde(default)]
    pub trail: Option<TrailDesc>,
}

/// Continuous particles attached to an entity's world transform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleEmitterDesc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<crate::particles::ParticleProfile>,
    pub rate: f32,
    pub offset: [f32; 3],
    pub velocity: [f32; 3],
    pub spread: f32,
    #[serde(alias = "colorStart")]
    pub color_start: [f32; 4],
    #[serde(alias = "colorEnd")]
    pub color_end: [f32; 4],
    #[serde(alias = "sizeStart")]
    pub size_start: f32,
    #[serde(alias = "sizeEnd")]
    pub size_end: f32,
    pub lifetime: f32,
    #[serde(alias = "gravityScale")]
    pub gravity_scale: f32,
    pub enabled: bool,
}
impl Default for ParticleEmitterDesc {
    fn default() -> Self {
        Self {
            profile: None,
            rate: 30.0,
            offset: [0.0; 3],
            velocity: [0.0, 1.0, 0.0],
            spread: 0.5,
            color_start: [1.0, 0.7, 0.2, 1.0],
            color_end: [1.0, 0.2, 0.0, 0.0],
            size_start: 0.16,
            size_end: 0.0,
            lifetime: 1.0,
            gravity_scale: 0.0,
            enabled: true,
        }
    }
}
impl ParticleEmitterDesc {
    pub fn is_valid(&self) -> bool {
        self.is_valid_for(PhysicsMode::Mode3D)
    }

    pub fn is_valid_for(&self, mode: PhysicsMode) -> bool {
        self.profile
            .as_ref()
            .is_none_or(|p| p.is_valid_for(self.velocity, self.spread, mode))
            && all_finite(&self.offset)
            && all_finite(&self.velocity)
            && all_finite(&self.color_start)
            && all_finite(&self.color_end)
            && self.rate.is_finite()
            && self.rate >= 0.0
            && self.spread.is_finite()
            && self.spread >= 0.0
            && self.size_start.is_finite()
            && self.size_start >= 0.0
            && self.size_end.is_finite()
            && self.size_end >= 0.0
            && self.lifetime.is_finite()
            && self.lifetime > 0.0
            && self.gravity_scale.is_finite()
    }
}
/// A world-space motion ribbon retained for a fixed lifetime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrailDesc {
    pub width: f32,
    pub lifetime: f32,
    #[serde(alias = "colorStart")]
    pub color_start: [f32; 4],
    #[serde(alias = "colorEnd")]
    pub color_end: [f32; 4],
    #[serde(alias = "minDistance")]
    pub min_distance: f32,
    pub enabled: bool,
}
impl Default for TrailDesc {
    fn default() -> Self {
        Self {
            width: 0.2,
            lifetime: 1.0,
            color_start: [0.3, 0.8, 1.0, 1.0],
            color_end: [0.1, 0.2, 1.0, 0.0],
            min_distance: 0.02,
            enabled: true,
        }
    }
}
impl TrailDesc {
    pub fn is_valid(&self) -> bool {
        self.width.is_finite()
            && self.width >= 0.0
            && self.lifetime.is_finite()
            && self.lifetime > 0.0
            && self.min_distance.is_finite()
            && self.min_distance >= 0.0
            && all_finite(&self.color_start)
            && all_finite(&self.color_end)
    }
}

/// Skeletal or node animation playback descriptor for glTF/GLB entities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationDesc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Box<crate::animation::MachineDesc>>,
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default = "default_anim_true")]
    pub playing: bool,
    #[serde(default = "default_anim_true")]
    pub looping: bool,
    #[serde(default = "default_anim_speed")]
    pub speed: f32,
    #[serde(default)]
    pub time: f32,
}

fn default_anim_true() -> bool {
    true
}

fn default_anim_speed() -> f32 {
    1.0
}

impl Default for AnimationDesc {
    fn default() -> Self {
        Self {
            machine: None,
            clip: None,
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformDesc {
    #[serde(default)]
    pub position: [f32; 3],
    /// Euler rotation in degrees (XYZ). For 2D scenes, Z is the in-plane angle.
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_scale")]
    pub scale: [f32; 3],
}

fn default_scale() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

impl Default for TransformDesc {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            rotation_deg: [0.0, 0.0, 0.0],
            scale: default_scale(),
        }
    }
}

impl TransformDesc {
    pub fn position_vec(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    pub fn rotation_quat(&self) -> Quat {
        let [rx, ry, rz] = self.rotation_deg;
        Quat::from_euler(
            glam::EulerRot::XYZ,
            rx.to_radians(),
            ry.to_radians(),
            rz.to_radians(),
        )
    }

    pub fn scale_vec(&self) -> Vec3 {
        Vec3::from_array(self.scale)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyType {
    Static,
    Dynamic,
    Kinematic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyDesc {
    pub body_type: BodyType,
    #[serde(default = "default_mass")]
    pub mass: f32,
    #[serde(default = "default_friction")]
    pub friction: f32,
    #[serde(default = "default_restitution")]
    pub restitution: f32,
    #[serde(default)]
    pub linear_velocity: [f32; 3],
    #[serde(default)]
    pub angular_velocity: [f32; 3],
    #[serde(default)]
    pub linear_damping: f32,
    #[serde(default)]
    pub angular_damping: f32,
    #[serde(default = "default_gravity_scale")]
    pub gravity_scale: f32,
    #[serde(default)]
    pub fixed_rotation: bool,
    /// Enable Continuous Collision Detection (`LinearCast` in Jolt 3D, `is_bullet` in Box2D 2D).
    #[serde(default)]
    pub ccd: bool,
}

fn default_mass() -> f32 {
    1.0
}

fn default_friction() -> f32 {
    0.5
}

fn default_restitution() -> f32 {
    0.2
}

fn default_gravity_scale() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase", deny_unknown_fields)]
pub enum ColliderShape {
    /// Row-major samples, with columns along X and rows along Z. Scale is sample spacing.
    Heightfield {
        heights: Vec<f32>,
        rows: u32,
        cols: u32,
        scale: [f32; 3],
    },
    Box {
        half_extents: [f32; 3],
    },
    Sphere {
        radius: f32,
    },
    Circle {
        radius: f32,
    },
    /// Upright capsule aligned along local Y (`total height = 2 * (half_height + radius)`).
    Capsule {
        radius: f32,
        half_height: f32,
    },
    Plane {
        #[serde(default = "default_plane_normal")]
        normal: [f32; 3],
        #[serde(default = "default_plane_half_extent")]
        half_extent: f32,
    },
    /// 3D convex hull (or compound of `UCX_*` convex hulls) built from a `.gltf`/`.glb` asset.
    #[serde(rename = "convex_hull")]
    ConvexHull {
        mesh: String,
    },
    /// 3D static triangle-mesh collider built directly from a `.gltf`/`.glb` level mesh.
    #[serde(rename = "trimesh")]
    TriMesh {
        mesh: String,
    },
}

pub type HeightfieldGeometry = (Vec<[f32; 3]>, Vec<[u32; 3]>);

impl ColliderShape {
    pub fn valid_heightfield(&self) -> bool {
        matches!(self, Self::Heightfield { heights, rows, cols, scale }
            if *rows >= 2 && *cols >= 2
                && rows.checked_mul(*cols).is_some_and(|n| n as usize == heights.len())
                && heights.iter().all(|h| h.is_finite())
                && scale.iter().all(|s| s.is_finite() && *s > 0.0))
    }

    /// Local position at a particular collider sample, without building the mesh.
    pub fn heightfield_vertex(&self, r: u32, c: u32) -> Option<[f32; 3]> {
        let Self::Heightfield {
            heights,
            rows,
            cols,
            scale,
        } = self
        else {
            return None;
        };
        if r >= *rows || c >= *cols {
            return None;
        }
        let height = heights.get(r.checked_mul(*cols)?.checked_add(c)? as usize)?;
        Some([
            (c as f32 - (*cols - 1) as f32 * 0.5) * scale[0],
            height * scale[1],
            (r as f32 - (*rows - 1) as f32 * 0.5) * scale[2],
        ])
    }

    /// Exact centered terrain vertices and upward-facing triangles shared by physics and rendering.
    pub fn heightfield_geometry(&self) -> Option<HeightfieldGeometry> {
        if !self.valid_heightfield() {
            return None;
        }
        let Self::Heightfield {
            heights,
            rows,
            cols,
            ..
        } = self
        else {
            return None;
        };
        let mut vertices = Vec::with_capacity(heights.len());
        for r in 0..*rows {
            for c in 0..*cols {
                vertices.push(self.heightfield_vertex(r, c)?);
            }
        }
        let mut triangles = Vec::new();
        for r in 0..rows - 1 {
            for c in 0..cols - 1 {
                let a = r * cols + c;
                triangles.push([a, a + cols, a + 1]);
                triangles.push([a + 1, a + cols, a + cols + 1]);
            }
        }
        Some((vertices, triangles))
    }
}

fn default_plane_normal() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

fn default_plane_half_extent() -> f32 {
    25.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColliderDesc {
    #[serde(flatten)]
    pub shape: ColliderShape,
    /// When true, detects overlap events (`onCollision` with `isSensor = true`) without physical impulse response.
    #[serde(default)]
    pub is_sensor: bool,
    /// Collision category bitmask (default `1` = layer 0).
    #[serde(default = "default_collision_layer")]
    pub layer: u32,
    /// Collision filter mask specifying which category bits this collider interacts with (default all bits).
    #[serde(default = "default_collision_mask")]
    pub mask: u32,
}

fn default_collision_layer() -> u32 {
    1
}

fn default_collision_mask() -> u32 {
    u32::MAX
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderPrimitive {
    Heightfield,
    Box,
    Sphere,
    Circle,
    Capsule,
    Plane,
    Sprite,
    Mesh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpriteAtlasDesc {
    pub cols: u32,
    pub rows: u32,
    pub index: u32,
}

impl SpriteAtlasDesc {
    /// Compute normalized `[u0, v0, u1, v1]` UV rect for the selected atlas cell,
    /// with a small sub-texel inset to prevent neighboring atlas tile bleed.
    pub fn uv_rect(self) -> [f32; 4] {
        let cols = self.cols.max(1);
        let rows = self.rows.max(1);
        let col = self.index % cols;
        let row = (self.index / cols).min(rows - 1);
        let eps_u = 0.004 / cols as f32;
        let eps_v = 0.004 / rows as f32;
        let u0 = col as f32 / cols as f32 + eps_u;
        let v0 = row as f32 / rows as f32 + eps_v;
        let u1 = (col + 1) as f32 / cols as f32 - eps_u;
        let v1 = (row + 1) as f32 / rows as f32 - eps_v;
        [u0, v0, u1, v1]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlphaMode {
    #[default]
    Opaque,
    Mask,
    Blend,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderDesc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain: Option<Box<crate::terrain::TerrainDesc>>,
    /// Suppress the visual for a collision-only entity.
    #[serde(default)]
    pub hidden: bool,
    /// Draw a rigid glTF mesh in camera coordinates with independent depth.
    #[serde(default)]
    pub camera_space: bool,
    pub primitive: RenderPrimitive,
    #[serde(default = "default_color")]
    pub color: [f32; 4],
    /// Optional explicit visual size override: [half_x, half_y, half_z] for box/plane/sprite, [radius, ..] for sphere/circle, or [scale_x, scale_y, scale_z] for mesh.
    #[serde(default)]
    pub size: Option<[f32; 3]>,
    #[serde(default)]
    pub mesh: Option<String>,
    #[serde(default)]
    pub texture: Option<String>,
    #[serde(default)]
    pub normal_texture: Option<String>,
    #[serde(default)]
    pub metallic_roughness_texture: Option<String>,
    #[serde(default = "default_normal_scale")]
    pub normal_scale: f32,
    #[serde(default)]
    pub emissive: [f32; 3],
    #[serde(default)]
    pub atlas: Option<SpriteAtlasDesc>,
    #[serde(default = "default_metallic")]
    pub metallic: f32,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default)]
    pub cast_shadow: Option<bool>,
    /// Optional alpha rendering mode (`opaque`, `mask`, `blend`). For glTF meshes, `None` inherits the glTF material's alpha mode.
    #[serde(default)]
    pub alpha_mode: Option<AlphaMode>,
    /// Alpha discard threshold when `alpha_mode = "mask"` (defaults to `0.5`).
    #[serde(default = "default_alpha_cutoff")]
    pub alpha_cutoff: f32,
    /// Disable backface culling when true (useful for foliage cards, glass panes, or open thin shells).
    #[serde(default)]
    pub double_sided: bool,
}

fn default_alpha_cutoff() -> f32 {
    0.5
}

fn default_normal_scale() -> f32 {
    1.0
}

fn default_color() -> [f32; 4] {
    [0.85, 0.85, 0.88, 1.0]
}

fn default_metallic() -> f32 {
    0.05
}

fn default_roughness() -> f32 {
    0.55
}

impl Scene {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, SceneError> {
        Self::from_file_observing_prefabs(path, |_, _| {})
    }

    /// Inspect each prefab instance by index before merging its scene overrides.
    pub fn from_file_observing_prefabs(
        path: impl AsRef<Path>,
        observe: impl FnMut(usize, &serde_json::Value),
    ) -> Result<Self, SceneError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let mut root_val: serde_json::Value = match path.extension().and_then(|e| e.to_str()) {
            Some("toml") => {
                let tv: toml::Value = toml::from_str(&raw)?;
                serde_json::to_value(tv)?
            }
            Some("json") => serde_json::from_str(&raw)?,
            other => {
                return Err(SceneError::UnsupportedFormat(
                    other.unwrap_or("<none>").to_string(),
                ));
            }
        };
        let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
        merge_prefab_values(&mut root_val, base_dir, observe)?;
        let scene: Self = serde_json::from_value(root_val)?;
        scene.validate()?;
        Ok(scene)
    }

    /// Return resolved paths of all prefab files referenced by entities in this scene.
    pub fn referenced_prefabs(&self, base_dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for ent in &self.entities {
            if let Some(rel) = &ent.prefab
                && seen.insert(rel.as_str())
            {
                out.push(base_dir.join(rel));
            }
        }
        out
    }

    pub fn from_toml_str(raw: &str) -> Result<Self, SceneError> {
        let scene: Self = toml::from_str(raw)?;
        scene.validate()?;
        Ok(scene)
    }

    pub fn from_json_str(raw: &str) -> Result<Self, SceneError> {
        let scene: Self = serde_json::from_str(raw)?;
        scene.validate()?;
        Ok(scene)
    }

    pub fn validate(&self) -> Result<(), SceneError> {
        let mut issues = Vec::new();

        if self.scene.name.trim().is_empty() {
            issues.push(ValidationIssue {
                path: "scene.name".into(),
                message: "must not be empty".into(),
            });
        }
        if let Some(font) = &self.scene.font
            && (font.trim().is_empty() || Path::new(font).is_absolute())
        {
            issues.push(ValidationIssue {
                path: "scene.font".into(),
                message: "expected a nonempty scene-relative font path".into(),
            });
        }
        if !self.scene.fixed_dt.is_finite()
            || self.scene.fixed_dt <= 0.0
            || self.scene.fixed_dt > 0.5
        {
            issues.push(ValidationIssue {
                path: "scene.fixed_dt".into(),
                message: "must be finite and in (0.0, 0.5]".into(),
            });
        }
        if !all_finite(&self.scene.gravity) {
            issues.push(ValidationIssue {
                path: "scene.gravity".into(),
                message: "components must be finite".into(),
            });
        }
        if !all_finite(&self.scene.background) {
            issues.push(ValidationIssue {
                path: "scene.background".into(),
                message: "RGBA components must be finite".into(),
            });
        }

        if let Some(cam) = &self.camera {
            let offset_finite = cam.follow_offset.is_none_or(|off| all_finite(&off));
            if !all_finite(&cam.position)
                || !all_finite(&cam.target)
                || !all_finite(&cam.up)
                || !offset_finite
            {
                issues.push(ValidationIssue {
                    path: "camera".into(),
                    message: "position, target, up, and follow_offset must be finite".into(),
                });
            }
            let up = Vec3::from_array(cam.up);
            if up.length_squared() < 1e-6 {
                issues.push(ValidationIssue {
                    path: "camera.up".into(),
                    message: "up vector must be non-zero".into(),
                });
            }
            if self.scene.mode == PhysicsMode::Mode3D {
                let offset = Vec3::from_array(cam.position) - Vec3::from_array(cam.target);
                if offset.length_squared() < 1e-6 {
                    issues.push(ValidationIssue {
                        path: "camera.position".into(),
                        message: "position and target must not coincide in 3d mode".into(),
                    });
                } else if up.length_squared() >= 1e-6
                    && offset.normalize().cross(up.normalize()).length_squared() < 1e-6
                {
                    issues.push(ValidationIssue {
                        path: "camera.up".into(),
                        message: "camera up vector must not be parallel to view direction".into(),
                    });
                }

                if cam.follow.is_some() {
                    let eff_off = cam.follow_offset.map(Vec3::from_array).unwrap_or(offset);
                    if eff_off.length_squared() < 1e-6 {
                        issues.push(ValidationIssue {
                            path: "camera.follow_offset".into(),
                            message: "3d camera follow_offset must be non-zero".into(),
                        });
                    } else if up.length_squared() >= 1e-6
                        && eff_off.normalize().cross(up.normalize()).length_squared() < 1e-6
                    {
                        issues.push(ValidationIssue {
                            path: "camera.follow_offset".into(),
                            message: "3d camera follow_offset must not be parallel to camera.up"
                                .into(),
                        });
                    }
                }
            }
            if !cam.fov_deg.is_finite() || cam.fov_deg <= 1.0 || cam.fov_deg >= 179.0 {
                issues.push(ValidationIssue {
                    path: "camera.fov_deg".into(),
                    message: "must be in (1.0, 179.0)".into(),
                });
            }
            if cam
                .fit_aspect
                .is_some_and(|a| !a.is_finite() || a <= 0.0 || a > 32.0)
            {
                issues.push(ValidationIssue {
                    path: "camera.fit_aspect".into(),
                    message: "must be in (0, 32]".into(),
                });
            }
            if !cam.ortho_height.is_finite() || cam.ortho_height <= 0.0 {
                issues.push(ValidationIssue {
                    path: "camera.ortho_height".into(),
                    message: "must be > 0.0".into(),
                });
            }
        }

        if let Some(light) = &self.lighting {
            let dir = Vec3::from_array(light.direction);
            if !all_finite(&light.direction) || dir.length_squared() < 1e-6 {
                issues.push(ValidationIssue {
                    path: "lighting.direction".into(),
                    message: "must be finite and non-zero".into(),
                });
            }
            if !all_finite(&light.color) || light.color.iter().any(|&c| c < 0.0) {
                issues.push(ValidationIssue {
                    path: "lighting.color".into(),
                    message: "components must be finite and >= 0.0".into(),
                });
            }
            if !light.intensity.is_finite() || light.intensity < 0.0 {
                issues.push(ValidationIssue {
                    path: "lighting.intensity".into(),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if let Some(top) = light.sky_top
                && (!all_finite(&top) || top.iter().any(|&c| c < 0.0))
            {
                issues.push(ValidationIssue {
                    path: "lighting.sky_top".into(),
                    message: "RGB components must be finite and >= 0.0".into(),
                });
            }
            if let Some(hor) = light.sky_horizon
                && (!all_finite(&hor) || hor.iter().any(|&c| c < 0.0))
            {
                issues.push(ValidationIssue {
                    path: "lighting.sky_horizon".into(),
                    message: "RGB components must be finite and >= 0.0".into(),
                });
            }
            if let Some(skybox) = &light.skybox
                && skybox.trim().is_empty()
            {
                issues.push(ValidationIssue {
                    path: "lighting.skybox".into(),
                    message: "skybox asset path must not be empty".into(),
                });
            }
            for (field, strength) in [
                ("ibl_intensity", light.ibl_intensity),
                ("ibl_diffuse", light.ibl_diffuse),
                ("ibl_specular", light.ibl_specular),
            ] {
                if !strength.is_finite() || strength < 0.0 {
                    issues.push(ValidationIssue {
                        path: format!("lighting.{field}"),
                        message: "must be finite and >= 0.0".into(),
                    });
                }
            }
            if !light.environment_yaw_deg.is_finite() {
                issues.push(ValidationIssue {
                    path: "lighting.environment_yaw_deg".into(),
                    message: "must be finite".into(),
                });
            }
            if let Some(plane) = light.planar_reflection {
                if self.scene.mode != PhysicsMode::Mode3D {
                    issues.push(ValidationIssue {
                        path: "lighting.planar_reflection".into(),
                        message: "requires a 3D scene".into(),
                    });
                }
                if !all_finite(&plane.center) {
                    issues.push(ValidationIssue {
                        path: "lighting.planar_reflection.center".into(),
                        message: "coordinates must be finite".into(),
                    });
                }
                if !all_finite(&plane.half_extents) || plane.half_extents.iter().any(|&v| v <= 0.0)
                {
                    issues.push(ValidationIssue {
                        path: "lighting.planar_reflection.half_extents".into(),
                        message: "each half extent must be finite and positive".into(),
                    });
                }
                for (name, value, maximum) in [
                    ("strength", plane.strength, 1.0),
                    ("ripple", plane.ripple, 0.1),
                ] {
                    if !(0.0..=maximum).contains(&value) {
                        issues.push(ValidationIssue {
                            path: format!("lighting.planar_reflection.{name}"),
                            message: format!("must be finite and in [0, {maximum}]"),
                        });
                    }
                }
            }
            if let Some(probe) = &light.reflection_probe {
                if self.scene.mode != PhysicsMode::Mode3D
                    || (light.skybox.is_none()
                        && light.sky_top.is_none()
                        && light.sky_horizon.is_none())
                {
                    issues.push(ValidationIssue {
                        path: "lighting.reflection_probe".into(),
                        message: "requires a 3D scene with a skybox or procedural sky".into(),
                    });
                }
                if !all_finite(&probe.center) {
                    issues.push(ValidationIssue {
                        path: "lighting.reflection_probe.center".into(),
                        message: "coordinates must be finite".into(),
                    });
                }
                if !all_finite(&probe.half_extents) || probe.half_extents.iter().any(|&v| v <= 0.0)
                {
                    issues.push(ValidationIssue {
                        path: "lighting.reflection_probe.half_extents".into(),
                        message: "each half extent must be finite and positive".into(),
                    });
                }
                if !(0.0..=1.0).contains(&probe.fade) {
                    issues.push(ValidationIssue {
                        path: "lighting.reflection_probe.fade".into(),
                        message: "must be in [0, 1]".into(),
                    });
                }
            }
        }

        if let Some(pp) = &self.post_process {
            if !pp.exposure.is_finite() || pp.exposure <= 0.0 {
                issues.push(ValidationIssue {
                    path: "post_process.exposure".into(),
                    message: "must be finite and > 0.0".into(),
                });
            }
            if !pp.bloom_intensity.is_finite() || pp.bloom_intensity < 0.0 {
                issues.push(ValidationIssue {
                    path: "post_process.bloom_intensity".into(),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if !pp.bloom_threshold.is_finite() || pp.bloom_threshold < 0.0 {
                issues.push(ValidationIssue {
                    path: "post_process.bloom_threshold".into(),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if !(0.0..=1.0).contains(&pp.contact_shadows) {
                issues.push(ValidationIssue {
                    path: "post_process.contact_shadows".into(),
                    message: "must be in [0, 1]".into(),
                });
            }
            if pp.decals.len() > Decal::LIMIT || !pp.decals.iter().all(Decal::valid) {
                issues.push(ValidationIssue {path:"post_process.decals".into(),message:"expected up to 16 finite decals with nonzero normals, positive radius and depth and RGBA in [0, 1]".into()});
            }
            if !pp.ssao_intensity.is_finite() || !(0.0..=3.0).contains(&pp.ssao_intensity) {
                issues.push(ValidationIssue {
                    path: "post_process.ssao_intensity".into(),
                    message: "must be finite and in [0.0, 3.0]".into(),
                });
            }
            if !pp.ssao_radius.is_finite() || pp.ssao_radius <= 0.0 {
                issues.push(ValidationIssue {
                    path: "post_process.ssao_radius".into(),
                    message: "must be finite and > 0.0".into(),
                });
            }
            if let Some(fc) = pp.fog_color {
                if !all_finite(&fc) || fc.iter().any(|&c| c < 0.0) {
                    issues.push(ValidationIssue {
                        path: "post_process.fog_color".into(),
                        message: "RGB components must be finite and >= 0.0".into(),
                    });
                }
                if !pp.fog_start.is_finite() || pp.fog_start < 0.0 {
                    issues.push(ValidationIssue {
                        path: "post_process.fog_start".into(),
                        message: "must be finite and >= 0.0".into(),
                    });
                }
                if !pp.fog_end.is_finite() || pp.fog_end <= pp.fog_start {
                    issues.push(ValidationIssue {
                        path: "post_process.fog_end".into(),
                        message: "must be finite and > fog_start".into(),
                    });
                }
            }
        }
        for (idx, sp) in self.scene.scenes.iter().enumerate() {
            if sp.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("scene.scenes[{idx}]"),
                    message: "must not be empty".into(),
                });
            }
        }

        if self.lights.len() > PointLightDesc::LIMIT {
            issues.push(ValidationIssue {
                path: "lights".into(),
                message: format!("at most {} named lights per scene", PointLightDesc::LIMIT),
            });
        }
        let mut seen_light_names = HashSet::new();
        for (idx, pl) in self.lights.iter().enumerate() {
            let prefix = format!("lights[{idx}]");
            if pl.name.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: "must not be empty".into(),
                });
            } else if !seen_light_names.insert(pl.name.as_str()) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: format!("duplicate point light name '{}'", pl.name),
                });
            }
            if !all_finite(&pl.position) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.position"),
                    message: "must be finite".into(),
                });
            }
            if !all_finite(&pl.color) || pl.color.iter().any(|&c| c < 0.0) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.color"),
                    message: "RGB components must be finite and >= 0.0".into(),
                });
            }
            if !pl.intensity.is_finite() || pl.intensity < 0.0 {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.intensity"),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if !pl.range.is_finite() || pl.range <= 0.0 {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.range"),
                    message: "must be finite and > 0.0".into(),
                });
            }
            if let Some(dir) = pl.direction
                && (!all_finite(&dir) || Vec3::from_array(dir).length_squared() < 1e-6)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.direction"),
                    message: "must be finite and non-zero".into(),
                });
            }
            if let Some(cone) = pl.cone_deg
                && (!cone.is_finite() || cone <= 0.5 || cone >= 179.0)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.cone_deg"),
                    message: "must be in (0.5, 179.0)".into(),
                });
            }
            if pl.shadow_caster && pl.direction.is_none() {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.shadow_caster"),
                    message: "shadow_caster requires a spotlight direction".into(),
                });
            }
        }

        let mut seen_audio_names = HashSet::new();
        for (idx, clip) in self.audio.iter().enumerate() {
            if clip.name.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("audio[{idx}].name"),
                    message: "must not be empty".into(),
                });
            } else if !seen_audio_names.insert(clip.name.as_str()) {
                issues.push(ValidationIssue {
                    path: format!("audio[{idx}].name"),
                    message: format!("duplicate audio clip name '{}'", clip.name),
                });
            }
            if !clip.frequency_hz.is_finite() || clip.frequency_hz <= 0.0 {
                issues.push(ValidationIssue {
                    path: format!("audio[{idx}].frequency_hz"),
                    message: "must be finite and > 0.0".into(),
                });
            }
            if !clip.duration_secs.is_finite() || clip.duration_secs <= 0.0 {
                issues.push(ValidationIssue {
                    path: format!("audio[{idx}].duration_secs"),
                    message: "must be finite and > 0.0".into(),
                });
            }
            if !clip.gain.is_finite() || clip.gain < 0.0 {
                issues.push(ValidationIssue {
                    path: format!("audio[{idx}].gain"),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if clip.stream {
                match clip.path.as_deref().map(str::trim) {
                    None | Some("") => {
                        issues.push(ValidationIssue {
                            path: format!("audio[{idx}].stream"),
                            message: "streaming clips require a non-empty .wav file path".into(),
                        });
                    }
                    Some(path) => {
                        let is_wav = Path::new(path)
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"));
                        if !is_wav {
                            issues.push(ValidationIssue {
                                path: format!("audio[{idx}].path"),
                                message: "streaming audio currently supports .wav files only"
                                    .into(),
                            });
                        }
                    }
                }
            }
        }

        for (idx, script) in self.scripts.iter().enumerate() {
            if script.path.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("scripts[{idx}].path"),
                    message: "must not be empty".into(),
                });
            }
        }

        for (idx, tm) in self.tilemaps.iter().enumerate() {
            let prefix = format!("tilemaps[{idx}]");
            if tm.name.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: "must not be empty".into(),
                });
            }
            if !all_finite(&tm.origin) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.origin"),
                    message: "origin must be finite".into(),
                });
            }
            if !tm.friction.is_finite() || tm.friction < 0.0 {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.friction"),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if !tm.restitution.is_finite() || tm.restitution < 0.0 || tm.restitution > 2.0 {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.restitution"),
                    message: "must be finite and in [0.0, 2.0]".into(),
                });
            }
            if tm.width == 0 || tm.height == 0 {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.dimensions"),
                    message: "width and height must be > 0".into(),
                });
            }
            if tm.tiles.len() != (tm.width as usize) * (tm.height as usize) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.tiles"),
                    message: format!(
                        "expected {} tiles ({}x{}), found {}",
                        tm.width as usize * tm.height as usize,
                        tm.width,
                        tm.height,
                        tm.tiles.len()
                    ),
                });
            }
            if !tm.tile_size.is_finite() || tm.tile_size <= 0.0 {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.tile_size"),
                    message: "must be finite and > 0.0".into(),
                });
            }
            if tm.atlas_cols == Some(0)
                || tm.atlas_rows == Some(0)
                || tm.atlas_cols.is_some() != tm.atlas_rows.is_some()
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.atlas"),
                    message: "atlas_cols and atlas_rows must both be set and > 0".into(),
                });
            } else if let (Some(cols), Some(rows)) = (tm.atlas_cols, tm.atlas_rows) {
                let capacity = cols.saturating_mul(rows);
                if let Some(&bad_tile) = tm
                    .tiles
                    .iter()
                    .find(|&&tid| tid > 0 && tid.saturating_sub(1) >= capacity)
                {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.tiles"),
                        message: format!(
                            "tile id {bad_tile} exceeds {}x{} atlas capacity ({capacity})",
                            cols, rows
                        ),
                    });
                }
            }
            for (k, color) in &tm.palette {
                if !all_finite(color) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.palette.{k}"),
                        message: "palette RGBA color must be finite".into(),
                    });
                }
            }
            if self.scene.mode != PhysicsMode::Mode2D && !tm.solid_tiles.is_empty() {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.solid_tiles"),
                    message: "tilemap colliders are only valid in 2d mode".into(),
                });
            }
        }

        let mut seen_names = HashSet::new();
        for (idx, entity) in self.entities.iter().enumerate() {
            let first_issue = issues.len();
            if entity
                .emitter
                .as_ref()
                .is_some_and(|d| !d.is_valid_for(self.scene.mode))
            {
                issues.push(ValidationIssue {
                    path: format!("entities[{idx}].emitter"),
                    message: "invalid emitter parameters".into(),
                });
            }
            if entity.trail.as_ref().is_some_and(|d| !d.is_valid()) {
                issues.push(ValidationIssue {
                    path: format!("entities[{idx}].trail"),
                    message: "invalid trail parameters".into(),
                });
            }
            let prefix = if entity.name.trim().is_empty() {
                format!("entities[{idx}]")
            } else {
                format!("entities[{}]", entity.name)
            };

            if entity.name.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: "must not be empty".into(),
                });
            } else if entity.name.contains("__col_") || entity.name.contains("__tile_") {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: "entity names must not contain reserved '__col_' or '__tile_' tokens"
                        .into(),
                });
            } else if !seen_names.insert(entity.name.as_str()) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: format!("duplicate entity name '{}'", entity.name),
                });
            }

            if !all_finite(&entity.transform.position)
                || !all_finite(&entity.transform.rotation_deg)
                || !all_finite(&entity.transform.scale)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.transform"),
                    message: "transform values must be finite".into(),
                });
            }

            if let Some(body) = &entity.body {
                if !body.mass.is_finite() || body.mass <= 0.0 {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.mass"),
                        message: "must be finite and > 0.0".into(),
                    });
                }
                if !body.friction.is_finite() || body.friction < 0.0 {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.friction"),
                        message: "must be finite and >= 0.0".into(),
                    });
                }
                if !body.restitution.is_finite() || body.restitution < 0.0 || body.restitution > 2.0
                {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.restitution"),
                        message: "must be finite and in [0.0, 2.0]".into(),
                    });
                }
                if !all_finite(&body.linear_velocity) || !all_finite(&body.angular_velocity) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.velocity"),
                        message: "linear_velocity and angular_velocity must be finite".into(),
                    });
                }
                if !body.linear_damping.is_finite()
                    || body.linear_damping < 0.0
                    || !body.angular_damping.is_finite()
                    || body.angular_damping < 0.0
                {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.damping"),
                        message: "damping values must be finite and >= 0.0".into(),
                    });
                }
                if !body.gravity_scale.is_finite() {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.gravity_scale"),
                        message: "gravity_scale must be finite".into(),
                    });
                }
                if entity.collider.is_none() {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.collider"),
                        message: "entities with a body must define a collider".into(),
                    });
                }
            }

            if entity
                .render
                .as_ref()
                .is_some_and(|r| r.primitive == RenderPrimitive::Heightfield)
                && !entity
                    .collider
                    .as_ref()
                    .is_some_and(|c| c.shape.valid_heightfield())
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.render.primitive"),
                    message: "heightfield rendering requires a heightfield collider grid".into(),
                });
            }
            if let Some(collider) = &entity.collider {
                match &collider.shape {
                    ColliderShape::Heightfield { .. } => {
                        if !collider.shape.valid_heightfield()
                            || self.scene.mode != PhysicsMode::Mode3D
                            || collider.is_sensor
                            || entity
                                .body
                                .as_ref()
                                .is_some_and(|b| b.body_type != BodyType::Static)
                        {
                            issues.push(ValidationIssue { path: format!("{prefix}.collider"), message: "heightfield requires a valid finite grid, positive scale, 3d mode, and a static non-sensor body".into() });
                        }
                    }
                    ColliderShape::Box { half_extents } => {
                        let [hx, hy, hz] = *half_extents;
                        let valid_z = match self.scene.mode {
                            PhysicsMode::Mode2D => hz.is_finite() && hz >= 0.0,
                            PhysicsMode::Mode3D => hz.is_finite() && hz > 0.0,
                        };
                        if !hx.is_finite() || hx <= 0.0 || !hy.is_finite() || hy <= 0.0 || !valid_z
                        {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.half_extents"),
                                message: "box half_extents must be positive and finite".into(),
                            });
                        }
                    }
                    ColliderShape::Sphere { radius } => {
                        if self.scene.mode == PhysicsMode::Mode2D {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.shape"),
                                message:
                                    "sphere collider is only valid in 3d mode (use circle in 2d)"
                                        .into(),
                            });
                        }
                        if !radius.is_finite() || *radius <= 0.0 {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.radius"),
                                message: "must be finite and > 0.0".into(),
                            });
                        }
                    }
                    ColliderShape::Circle { radius } => {
                        if self.scene.mode == PhysicsMode::Mode3D {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.shape"),
                                message:
                                    "circle collider is only valid in 2d mode (use sphere in 3d)"
                                        .into(),
                            });
                        }
                        if !radius.is_finite() || *radius <= 0.0 {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.radius"),
                                message: "must be finite and > 0.0".into(),
                            });
                        }
                    }
                    ColliderShape::Capsule {
                        radius,
                        half_height,
                    } => {
                        if !radius.is_finite() || *radius <= 0.0 {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.radius"),
                                message: "capsule radius must be finite and > 0.0".into(),
                            });
                        }
                        if !half_height.is_finite() || *half_height <= 0.0 {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.half_height"),
                                message: "capsule half_height must be finite and > 0.0".into(),
                            });
                        }
                    }
                    ColliderShape::Plane {
                        normal,
                        half_extent,
                    } => {
                        let n = Vec3::from_array(*normal);
                        if !all_finite(normal) || n.length_squared() < 1e-6 {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.normal"),
                                message: "plane normal must be finite and non-zero".into(),
                            });
                        }
                        if !half_extent.is_finite() || *half_extent <= 0.0 {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.half_extent"),
                                message: "plane half_extent must be finite and > 0.0".into(),
                            });
                        }
                        if let Some(body) = &entity.body
                            && body.body_type != BodyType::Static
                        {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.body.body_type"),
                                message: "plane colliders must use a static body".into(),
                            });
                        }
                        if collider.is_sensor && self.scene.mode == PhysicsMode::Mode3D {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.is_sensor"),
                                message: "3d plane collider cannot be a sensor (use box, sphere, or convex_hull)".into(),
                            });
                        }
                    }
                    ColliderShape::ConvexHull { mesh } => {
                        if self.scene.mode == PhysicsMode::Mode2D {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.shape"),
                                message: "convex_hull collider is only valid in 3d mode".into(),
                            });
                        }
                        if mesh.trim().is_empty() {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.mesh"),
                                message: "convex_hull collider requires a non-empty mesh path"
                                    .into(),
                            });
                        }
                    }
                    ColliderShape::TriMesh { mesh } => {
                        if self.scene.mode == PhysicsMode::Mode2D {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.shape"),
                                message: "trimesh collider is only valid in 3d mode".into(),
                            });
                        }
                        if mesh.trim().is_empty() {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.mesh"),
                                message: "trimesh collider requires a non-empty mesh path".into(),
                            });
                        }
                        if let Some(body) = &entity.body
                            && body.body_type != BodyType::Static
                        {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.body.body_type"),
                                message: "trimesh colliders must use a static body".into(),
                            });
                        }
                        if collider.is_sensor {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.is_sensor"),
                                message: "trimesh collider cannot be a sensor".into(),
                            });
                        }
                    }
                }
            }

            if let Some(render) = &entity.render {
                if let Some(terrain) = &render.terrain {
                    let result = if render.primitive == RenderPrimitive::Heightfield {
                        terrain.validate()
                    } else {
                        Err("terrain requires the heightfield render primitive".into())
                    };
                    if let Err(message) = result {
                        issues.push(ValidationIssue {
                            path: format!("{prefix}.render.terrain"),
                            message,
                        });
                    }
                }
                if render.primitive == RenderPrimitive::Mesh && render.mesh.is_none() {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.mesh"),
                        message: "mesh render primitive requires a mesh path".into(),
                    });
                }
                if !all_finite(&render.color) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.color"),
                        message: "RGBA color components must be finite".into(),
                    });
                }
                if let Some(size) = render.size
                    && (!all_finite(&size) || size.iter().any(|&s| s <= 0.0))
                {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.size"),
                        message: "size components must be finite and > 0.0".into(),
                    });
                }
                if let Some(atlas) = render.atlas {
                    let cells = atlas.cols.saturating_mul(atlas.rows);
                    if atlas.cols == 0 || atlas.rows == 0 || atlas.index >= cells {
                        issues.push(ValidationIssue {
                            path: format!("{prefix}.render.atlas"),
                            message: "atlas cols/rows must be > 0 and index must be < cols * rows"
                                .into(),
                        });
                    }
                }
                if !render.metallic.is_finite() || !(0.0..=1.0).contains(&render.metallic) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.metallic"),
                        message: "must be in [0.0, 1.0]".into(),
                    });
                }
                if !render.roughness.is_finite() || !(0.04..=1.0).contains(&render.roughness) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.roughness"),
                        message: "must be in [0.04, 1.0]".into(),
                    });
                }
                if !render.normal_scale.is_finite() || render.normal_scale < 0.0 {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.normal_scale"),
                        message: "must be finite and >= 0.0".into(),
                    });
                }
                if !render.alpha_cutoff.is_finite() || !(0.0..=1.0).contains(&render.alpha_cutoff) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.alpha_cutoff"),
                        message: "must be finite and in [0.0, 1.0]".into(),
                    });
                }
                if !all_finite(&render.emissive) || render.emissive.iter().any(|&c| c < 0.0) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.emissive"),
                        message: "RGB components must be finite and >= 0.0".into(),
                    });
                }
            }

            if let Some(anim) = &entity.animation {
                if let Some(machine) = &anim.machine {
                    let result =
                        if !entity.render.as_ref().is_some_and(|r| {
                            r.primitive == RenderPrimitive::Mesh && r.mesh.is_some()
                        }) {
                            Err("animation machine requires a glTF mesh".into())
                        } else if anim.clip.is_some() || !anim.looping || anim.speed != 1.0 {
                            Err("specify clip, looping and speed in machine states".into())
                        } else {
                            machine.validate()
                        };
                    if let Err(message) = result {
                        issues.push(ValidationIssue {
                            path: format!("{prefix}.animation.machine"),
                            message,
                        });
                    }
                }
                if !anim.speed.is_finite() || anim.speed < 0.0 {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.animation.speed"),
                        message: "must be finite and >= 0.0".into(),
                    });
                }
                if !anim.time.is_finite() || anim.time < 0.0 {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.animation.time"),
                        message: "must be finite and >= 0.0".into(),
                    });
                }
            }
            if let Some(prefab) = &entity.prefab {
                for issue in &mut issues[first_issue..] {
                    issue.message.push_str(&format!(
                        " (entity '{}' uses prefab '{prefab}')",
                        entity.name
                    ));
                }
            }
        }

        let entity_has_body: HashMap<&str, bool> = self
            .entities
            .iter()
            .map(|e| (e.name.as_str(), e.body.is_some() && e.collider.is_some()))
            .collect();
        let mut seen_joint_names = HashSet::new();
        for (idx, joint) in self.joints.iter().enumerate() {
            let prefix = format!("joints[{idx}]");
            if joint.name.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: "must not be empty".into(),
                });
            } else if !seen_joint_names.insert(joint.name.as_str()) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.name"),
                    message: format!("duplicate joint name '{}'", joint.name),
                });
            }
            if joint.entity_a == joint.entity_b {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.entity_b"),
                    message: "joint cannot connect an entity to itself".into(),
                });
            }
            for (field, target) in [
                ("entity_a", joint.entity_a.as_str()),
                ("entity_b", joint.entity_b.as_str()),
            ] {
                match entity_has_body.get(target) {
                    Some(true) => {}
                    Some(false) => issues.push(ValidationIssue {
                        path: format!("{prefix}.{field}"),
                        message: format!("entity '{target}' has no physics body/collider"),
                    }),
                    None => issues.push(ValidationIssue {
                        path: format!("{prefix}.{field}"),
                        message: format!("references unknown entity '{target}'"),
                    }),
                }
            }
            if !all_finite(&joint.anchor_a) || joint.anchor_b.is_some_and(|b| !all_finite(&b)) {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.anchor_a"),
                    message: "joint anchors must be finite".into(),
                });
            }
            let axis = Vec3::from_array(joint.axis);
            if !all_finite(&joint.axis) || axis.length_squared() < 1e-6 {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.axis"),
                    message: "must be finite and non-zero".into(),
                });
            }
            if let Some(len) = joint.length
                && (!len.is_finite() || len < 0.0)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.length"),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if let Some(min_l) = joint.min_length
                && (!min_l.is_finite() || min_l < 0.0)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.min_length"),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if let Some(max_l) = joint.max_length
                && (!max_l.is_finite() || max_l < 0.0)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.max_length"),
                    message: "must be finite and >= 0.0".into(),
                });
            }
            if let (Some(min_l), Some(max_l)) = (joint.min_length, joint.max_length)
                && min_l > max_l
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.max_length"),
                    message: "max_length must be >= min_length".into(),
                });
            }
            if let Some([lo, hi]) = joint.limits_deg
                && (!lo.is_finite() || !hi.is_finite() || lo > hi)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.limits_deg"),
                    message: "must be finite with min <= max".into(),
                });
            }
            let articulated = matches!(joint.kind, JointKind::SwingTwist | JointKind::Cone);
            if articulated && self.scene.mode != PhysicsMode::Mode3D {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.kind"),
                    message: "cone and swing_twist require 3D physics".into(),
                });
            }
            if let Some([a, b]) = joint.swing_deg
                && (!articulated
                    || !(0.0..=180.0).contains(&a)
                    || !(0.0..=180.0).contains(&b)
                    || (joint.kind == JointKind::Cone && a != b))
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.swing_deg"),
                    message:
                        "swing_twist needs two half angles in [0,180], cone needs equal half angles"
                            .into(),
                });
            }
            if articulated
                && joint.limits_deg.is_some_and(|[lo, hi]| {
                    joint.kind == JointKind::Cone || lo < -180. || hi > 180.
                })
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.limits_deg"),
                    message: "only swing_twist accepts twist limits in [-180,180]".into(),
                });
            }
            if articulated
                && (joint.motor_speed.is_some()
                    || joint.max_motor_torque.is_some()
                    || joint.anchor_b.is_some()
                    || joint.length.is_some()
                    || joint.min_length.is_some()
                    || joint.max_length.is_some())
            {
                issues.push(ValidationIssue{path:prefix.clone(),message:"cone and swing_twist use one shared anchor without length or motor settings".into()});
            }
            if let Some(speed) = joint.motor_speed
                && !speed.is_finite()
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.motor_speed"),
                    message: "must be finite".into(),
                });
            }
            if let Some(torque) = joint.max_motor_torque
                && (!torque.is_finite() || torque < 0.0)
            {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.max_motor_torque"),
                    message: "must be finite and >= 0.0".into(),
                });
            }
        }

        // Validate parent-child transform hierarchy (known parents, no cycles, no dynamic children, valid parent_bone).
        let parent_map: HashMap<&str, &str> = self
            .entities
            .iter()
            .filter_map(|e| e.parent.as_deref().map(|p| (e.name.as_str(), p)))
            .collect();
        for entity in &self.entities {
            let prefix = format!("entities[{}]", entity.name);
            if let Some(bone) = &entity.parent_bone {
                if bone.trim().is_empty() {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.parent_bone"),
                        message: "parent_bone must not be empty".into(),
                    });
                }
                if entity.parent.is_none() {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.parent_bone"),
                        message: "parent_bone requires parent to be set".into(),
                    });
                }
            }
            if let Some(parent_name) = &entity.parent {
                if parent_name == &entity.name {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.parent"),
                        message: "entity cannot be its own parent".into(),
                    });
                } else if !entity_has_body.contains_key(parent_name.as_str()) {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.parent"),
                        message: format!("references unknown parent entity '{parent_name}'"),
                    });
                } else {
                    let mut cursor = parent_name.as_str();
                    let mut visited = HashSet::new();
                    visited.insert(entity.name.as_str());
                    while let Some(&next) = parent_map.get(cursor) {
                        if !visited.insert(cursor) || next == entity.name.as_str() {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.parent"),
                                message: "parent hierarchy contains a cycle".into(),
                            });
                            break;
                        }
                        cursor = next;
                    }
                }
                if let Some(body) = &entity.body
                    && body.body_type == BodyType::Dynamic
                {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.body_type"),
                        message: "parented entities cannot use a dynamic physics body (use kinematic, static, or visual-only)".into(),
                    });
                }
            }
        }

        if issues.is_empty() {
            Ok(())
        } else {
            Err(SceneError::Validation(
                issues.len(),
                ValidationReport(issues),
            ))
        }
    }
}

/// Merged horizontal collider box derived from a [`TilemapDesc`].
#[derive(Debug, Clone, PartialEq)]
pub struct TileColliderSpan {
    pub center: [f32; 2],
    pub half_extents: [f32; 2],
}

/// Visual tile instance derived from a [`TilemapDesc`].
#[derive(Debug, Clone, PartialEq)]
pub struct TileRenderCell {
    pub center: [f32; 2],
    pub half_size: f32,
    pub tile_id: u32,
    pub color: [f32; 4],
    pub uv_rect: [f32; 4],
}

impl TilemapDesc {
    /// Merge contiguous horizontal runs of solid tiles into static box spans to avoid internal seam catches.
    pub fn build_collider_spans(&self) -> Vec<TileColliderSpan> {
        let solid: HashSet<u32> = self.solid_tiles.iter().copied().collect();
        if solid.is_empty() {
            return Vec::new();
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let s = self.tile_size;
        let mut spans = Vec::new();

        for row in 0..h {
            // Row 0 is top; world Y increases upward from origin[1].
            let world_row = (h - 1 - row) as f32;
            let cy = self.origin[1] + (world_row + 0.5) * s;
            let mut col = 0;
            while col < w {
                let id = self.tiles[row * w + col];
                if !solid.contains(&id) {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < w && solid.contains(&self.tiles[row * w + col]) {
                    col += 1;
                }
                let run_len = (col - start) as f32;
                let cx = self.origin[0] + (start as f32 + run_len * 0.5) * s;
                spans.push(TileColliderSpan {
                    center: [cx, cy],
                    half_extents: [run_len * 0.5 * s, 0.5 * s],
                });
            }
        }
        spans
    }

    /// Expand all non-zero tiles into visual cells for rendering.
    pub fn build_render_cells(&self) -> Vec<TileRenderCell> {
        let w = self.width as usize;
        let h = self.height as usize;
        let s = self.tile_size;
        let mut cells = Vec::new();
        for row in 0..h {
            let world_row = (h - 1 - row) as f32;
            let cy = self.origin[1] + (world_row + 0.5) * s;
            for col in 0..w {
                let id = self.tiles[row * w + col];
                if id == 0 {
                    continue;
                }
                let cx = self.origin[0] + (col as f32 + 0.5) * s;
                let color = self
                    .palette
                    .get(&id.to_string())
                    .copied()
                    .unwrap_or([0.45, 0.52, 0.62, 1.0]);
                let uv_rect = match (self.atlas_cols, self.atlas_rows) {
                    (Some(cols), Some(rows)) if cols > 0 && rows > 0 => SpriteAtlasDesc {
                        cols,
                        rows,
                        index: id.saturating_sub(1),
                    }
                    .uv_rect(),
                    _ => [0.0, 0.0, 1.0, 1.0],
                };
                cells.push(TileRenderCell {
                    center: [cx, cy],
                    half_size: s * 0.5,
                    tile_id: id,
                    color,
                    uv_rect,
                });
            }
        }
        cells
    }
}

fn merge_prefab_values(
    root: &mut serde_json::Value,
    base_dir: &Path,
    mut observe: impl FnMut(usize, &serde_json::Value),
) -> Result<(), SceneError> {
    let Some(entities) = root.get_mut("entities").and_then(|v| v.as_array_mut()) else {
        return Ok(());
    };
    let mut cache: HashMap<String, serde_json::Value> = HashMap::new();
    for (index, entity) in entities.iter_mut().enumerate() {
        let Some(prefab_rel) = entity
            .get("prefab")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
        else {
            continue;
        };
        observe(index, entity);
        let mut merged = if let Some(cached) = cache.get(&prefab_rel) {
            cached.clone()
        } else {
            let path = base_dir.join(&prefab_rel);
            let template = read_prefab(&path, &prefab_rel).map_err(|error| {
                let name = entity
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("<unnamed>");
                SceneError::Prefab {
                    path: path.display().to_string(),
                    message: format!("used by entity '{name}': {error}"),
                }
            })?;
            cache.insert(prefab_rel, template.clone());
            template
        };
        deep_merge_entity(&mut merged, entity.clone());
        *entity = merged;
    }
    Ok(())
}

fn read_prefab(path: &Path, relative: &str) -> Result<serde_json::Value, String> {
    if relative.trim().is_empty() {
        return Err("prefab path must not be empty".into());
    }
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut value: serde_json::Value = match path.extension().and_then(|e| e.to_str()) {
        Some("toml") => {
            let tv: toml::Value = toml::from_str(&raw).map_err(|e| e.to_string())?;
            serde_json::to_value(tv).map_err(|e| e.to_string())?
        }
        Some("json") => serde_json::from_str(&raw).map_err(|e| e.to_string())?,
        other => {
            return Err(format!(
                "unsupported prefab extension: {}",
                other.unwrap_or("<none>")
            ));
        }
    };
    // Validate before merging so an override cannot hide a malformed template.
    let _: PrefabFile = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    Ok(value["entity"].take())
}

/// Deep-merge `override_val` into `base`, preserving inherited sibling fields (e.g. prefab rotation/scale when overriding position)
/// and forming the deduplicated union of `tags`.
fn deep_merge_entity(base: &mut serde_json::Value, override_val: serde_json::Value) {
    match (base, override_val) {
        (serde_json::Value::Object(b_map), serde_json::Value::Object(o_map)) => {
            for (k, v) in o_map {
                if k == "tags" {
                    let mut combined: Vec<serde_json::Value> = b_map
                        .get("tags")
                        .and_then(|t| t.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if let Some(ov_tags) = v.as_array() {
                        for tag in ov_tags {
                            if !combined.contains(tag) {
                                combined.push(tag.clone());
                            }
                        }
                    }
                    b_map.insert(k, serde_json::Value::Array(combined));
                } else if let Some(existing) = b_map.get_mut(&k) {
                    deep_merge_entity(existing, v);
                } else {
                    b_map.insert(k, v);
                }
            }
        }
        (b, o) => *b = o,
    }
}

fn all_finite(arr: &[f32]) -> bool {
    arr.iter().all(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perspective_fit_preserves_width_on_narrow_views_only() {
        let mut cam = CameraDesc::default();
        let wide = cam.tan_half_fov(2.0);
        assert_eq!(cam.tan_half_fov(0.45), wide);
        cam.fit_aspect = Some(1.5);
        assert_eq!(cam.tan_half_fov(2.0), wide);
        for aspect in [0.45, 0.75, 1.0, 1.5] {
            assert!((cam.tan_half_fov(aspect) * aspect - wide * 1.5).abs() < 1e-6);
        }
        let source = "[scene]\nname='fit'\nmode='3d'\n[camera]\nfit_aspect=";
        for bad in ["0.0", "-1.0", "nan", "inf"] {
            let err = Scene::from_toml_str(&format!("{source}{bad}")).unwrap_err();
            assert!(format!("{err:?}").contains("camera.fit_aspect"));
        }
    }

    #[test]
    fn parses_valid_toml_and_json_scenes() {
        let toml_src = r#"
[scene]
name = "sample-2d"
mode = "2d"
fixed_dt = 0.016666668
gravity = [0.0, -9.81, 0.0]
seed = 7

[[entities]]
name = "floor"
[entities.transform]
position = [0.0, -2.0, 0.0]
[entities.body]
body_type = "static"
[entities.collider]
shape = "plane"
normal = [0.0, 1.0, 0.0]
half_extent = 10.0

[[entities]]
name = "ball"
[entities.transform]
position = [0.0, 3.0, 0.0]
[entities.body]
body_type = "dynamic"
restitution = 0.8
[entities.collider]
shape = "circle"
radius = 0.5
"#;
        let scene = Scene::from_toml_str(toml_src).expect("valid toml scene");
        assert_eq!(scene.scene.mode, PhysicsMode::Mode2D);
        assert_eq!(scene.entities.len(), 2);

        let json_src = serde_json::to_string(&scene).unwrap();
        let parsed = Scene::from_json_str(&json_src).expect("valid json scene");
        assert_eq!(parsed.scene.name, "sample-2d");
    }

    #[test]
    fn rejects_invalid_scene_with_clear_errors() {
        let bad = r#"
[scene]
name = ""
mode = "2d"
fixed_dt = -1.0

[[entities]]
name = "dup"
[entities.body]
body_type = "dynamic"
[entities.collider]
shape = "sphere"
radius = -0.5

[[entities]]
name = "dup"
"#;
        let err = Scene::from_toml_str(bad).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("scene.name"));
        assert!(msg.contains("scene.fixed_dt"));
        assert!(msg.contains("duplicate entity name"));
        assert!(msg.contains("sphere collider is only valid in 3d mode"));
    }

    #[test]
    fn tilemap_merges_horizontal_solid_runs() {
        let tm = TilemapDesc {
            name: "level".into(),
            origin: [0.0, 0.0],
            tile_size: 1.0,
            width: 5,
            height: 2,
            tiles: vec![
                0, 1, 1, 0, 1, // top row (y = 1.5)
                1, 1, 1, 1, 1, // bottom row (y = 0.5)
            ],
            solid_tiles: vec![1],
            palette: HashMap::new(),
            texture: None,
            atlas_cols: None,
            atlas_rows: None,
            friction: 0.5,
            restitution: 0.0,
        };
        let spans = tm.build_collider_spans();
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].center, [2.0, 1.5]);
        assert_eq!(spans[0].half_extents, [1.0, 0.5]);
        assert_eq!(spans[1].center, [4.5, 1.5]);
        assert_eq!(spans[1].half_extents, [0.5, 0.5]);
        assert_eq!(spans[2].center, [2.5, 0.5]);
        assert_eq!(spans[2].half_extents, [2.5, 0.5]);
        assert_eq!(tm.build_render_cells().len(), 8);
    }

    #[test]
    fn resolves_prefabs_with_field_level_overrides() {
        let dir = std::env::temp_dir().join("kardyn_prefab_test");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let prefab_path = dir.join("crate.toml");
        std::fs::write(
            &prefab_path,
            r#"
[entity]
tags = ["crate", "destructible"]
[entity.transform]
position = [5.0, 5.0, 5.0]
rotation_deg = [0.0, 45.0, 0.0]
scale = [2.0, 2.0, 2.0]
[entity.body]
body_type = "dynamic"
mass = 2.0
[entity.collider]
shape = "box"
half_extents = [0.5, 0.5, 0.5]
[entity.render]
primitive = "box"
color = [0.9, 0.5, 0.2, 1.0]
metallic = 0.7
"#,
        )
        .unwrap();

        let scene_path = dir.join("scene.toml");
        std::fs::write(
            &scene_path,
            r#"
[scene]
name = "prefab-demo"
mode = "3d"

[[entities]]
name = "crate_1"
prefab = "crate.toml"
tags = ["special"]
[entities.transform]
position = [0.0, 0.0, 0.0]
[entities.render]
color = [0.2, 0.8, 0.3, 1.0]
"#,
        )
        .unwrap();

        let scene = Scene::from_file(&scene_path).expect("resolve prefab scene");
        let e = &scene.entities[0];
        assert!(e.body.is_some());
        assert!(e.collider.is_some());
        // Explicit [0,0,0] position override must override prefab's [5,5,5],
        // while rotation_deg and scale are inherited cleanly!
        assert_eq!(e.transform.position, [0.0, 0.0, 0.0]);
        assert_eq!(e.transform.rotation_deg, [0.0, 45.0, 0.0]);
        assert_eq!(e.transform.scale, [2.0, 2.0, 2.0]);
        let r = e.render.as_ref().unwrap();
        assert_eq!(r.color, [0.2, 0.8, 0.3, 1.0]);
        assert!((r.metallic - 0.7).abs() < 1e-6);
        assert!(e.tags.contains(&"special".to_string()));
        assert!(e.tags.contains(&"crate".to_string()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_degenerate_camera_duplicate_audio_and_invalid_atlas() {
        let bad_cam_up = r#"
[scene]
name = "bad-cam"
mode = "3d"
[camera]
position = [0.0, 5.0, 0.0]
target = [0.0, 0.0, 0.0]
up = [0.0, 1.0, 0.0]
"#;
        assert!(Scene::from_toml_str(bad_cam_up).is_err());

        let bad_follow_zero = r#"
[scene]
name = "bad-follow"
mode = "3d"
[camera]
position = [0.0, 4.0, 8.0]
target = [0.0, 0.0, 0.0]
follow = "hero"
follow_offset = [0.0, 0.0, 0.0]
"#;
        assert!(Scene::from_toml_str(bad_follow_zero).is_err());

        let dup_audio_and_bad_atlas = r#"
[scene]
name = "bad-audio-atlas"
mode = "2d"
[[audio]]
name = "ping"
[[audio]]
name = "ping"
[[entities]]
name = "hero"
[entities.render]
primitive = "sprite"
[entities.render.atlas]
cols = 2
rows = 2
index = 4
"#;
        let err = Scene::from_toml_str(dup_audio_and_bad_atlas).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("duplicate audio clip name"));
        assert!(msg.contains("render.atlas"));

        let bad_tilemap_atlas = r#"
[scene]
name = "bad-tm-atlas"
mode = "2d"
[[tilemaps]]
name = "lvl"
width = 2
height = 1
tile_size = 1.0
atlas_cols = 1
atlas_rows = 1
tiles = [1, 2]
"#;
        let tm_err = Scene::from_toml_str(bad_tilemap_atlas).unwrap_err();
        assert!(tm_err.to_string().contains("atlas capacity"));
    }

    #[test]
    fn validates_streaming_audio_clip_declarations() {
        let valid = r#"
[scene]
name = "stream-audio-valid"
mode = "2d"
[[audio]]
name = "bgm"
path = "audio/bgm.wav"
gain = 0.6
stream = true
[[audio]]
name = "bgm_upper"
path = "audio/THEME.WAV"
stream = true
[[audio]]
name = "sfx"
path = "audio/hit.wav"
"#;
        let scene = Scene::from_toml_str(valid).unwrap();
        assert!(scene.audio[0].stream);
        assert!(scene.audio[1].stream);
        assert!(!scene.audio[2].stream);

        let missing_path = r#"
[scene]
name = "stream-no-path"
mode = "2d"
[[audio]]
name = "synth"
frequency_hz = 440.0
stream = true
"#;
        let err = Scene::from_toml_str(missing_path).unwrap_err().to_string();
        assert!(err.contains("audio[0].stream"), "unexpected error: {err}");

        let empty_path = r#"
[scene]
name = "stream-empty-path"
mode = "2d"
[[audio]]
name = "bgm"
path = "   "
stream = true
"#;
        let err = Scene::from_toml_str(empty_path).unwrap_err().to_string();
        assert!(err.contains("audio[0].stream"), "unexpected error: {err}");

        let ogg_stream = r#"
[scene]
name = "stream-ogg"
mode = "2d"
[[audio]]
name = "bgm"
path = "audio/bgm.ogg"
stream = true
"#;
        let err = Scene::from_toml_str(ogg_stream).unwrap_err().to_string();
        assert!(err.contains("audio[0].path"), "unexpected error: {err}");
    }

    #[test]
    fn validates_milestone4_lights_joints_sensors_and_convex_hull() {
        let valid = r#"
[scene]
name = "m4-valid"
mode = "3d"
[lighting]
sky_top = [0.02, 0.04, 0.14]
sky_horizon = [0.42, 0.18, 0.12]
[[lights]]
name = "lamp"
position = [0.0, 2.0, 0.0]
color = [1.0, 0.5, 0.1]
intensity = 6.0
range = 10.0
[[entities]]
name = "anchor"
[entities.body]
body_type = "static"
[entities.collider]
shape = "convex_hull"
mesh = "assets/anvil.glb"
[[entities]]
name = "bob"
[entities.transform]
position = [1.0, 2.0, 0.0]
[entities.body]
body_type = "dynamic"
[entities.collider]
shape = "sphere"
radius = 0.25
is_sensor = true
[[joints]]
name = "hinge"
kind = "revolute"
entity_a = "anchor"
entity_b = "bob"
anchor_a = [0.0, 2.0, 0.0]
axis = [0.0, 0.0, 1.0]
limits_deg = [-45.0, 45.0]
"#;
        let scene = Scene::from_toml_str(valid).expect("valid milestone 4 scene");
        assert_eq!(scene.lights.len(), 1);
        assert_eq!(scene.joints.len(), 1);
        assert!(scene.entities[1].collider.as_ref().unwrap().is_sensor);

        // Convex hull collider is rejected in 2D mode.
        let hull_2d = r#"
[scene]
name = "bad-hull-2d"
mode = "2d"
[[entities]]
name = "anvil"
[entities.body]
body_type = "static"
[entities.collider]
shape = "convex_hull"
mesh = "assets/anvil.glb"
"#;
        assert!(Scene::from_toml_str(hull_2d).is_err());

        // Self-joint and non-positive light range are rejected.
        let bad_joint_and_light = r#"
[scene]
name = "bad-m4"
mode = "3d"
[[lights]]
name = "bad_lamp"
range = 0.0
[[entities]]
name = "a"
[entities.body]
body_type = "dynamic"
[entities.collider]
shape = "sphere"
radius = 0.5
[[joints]]
name = "self_joint"
kind = "fixed"
entity_a = "a"
entity_b = "a"
"#;
        let err = Scene::from_toml_str(bad_joint_and_light).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("range"));
        assert!(msg.contains("cannot connect an entity to itself"));
    }

    #[test]
    fn validates_post_process_and_linked_scenes() {
        let valid = r#"
[scene]
name = "m5-pp"
mode = "3d"
scenes = ["level2.toml"]
[post_process]
tonemap = true
exposure = 1.1
bloom_intensity = 0.6
bloom_threshold = 0.85
fog_color = [0.1, 0.2, 0.3]
fog_start = 8.0
fog_end = 30.0
"#;
        let scene = Scene::from_toml_str(valid).expect("valid post_process scene");
        assert_eq!(scene.scene.scenes, vec!["level2.toml"]);
        assert!(scene.post_process.as_ref().unwrap().tonemap);

        let invalid = r#"
[scene]
name = "m5-pp-bad"
mode = "3d"
scenes = [""]
[post_process]
exposure = 0.0
bloom_intensity = -0.2
fog_color = [0.1, 0.2, 0.3]
fog_start = 20.0
fog_end = 10.0
"#;
        let err = Scene::from_toml_str(invalid).unwrap_err().to_string();
        assert!(err.contains("post_process.exposure"));
        assert!(err.contains("post_process.bloom_intensity"));
        assert!(err.contains("post_process.fog_end"));
        assert!(err.contains("scene.scenes[0]"));
    }

    #[test]
    fn validates_light_capacity() {
        let mut src = String::from("[scene]\nname='lights'\nmode='3d'\n");
        for i in 0..64 {
            src.push_str(&format!("[[lights]]\nname='light{i}'\n"));
        }
        assert_eq!(Scene::from_toml_str(&src).unwrap().lights.len(), 64);
        src.push_str("[[lights]]\nname='extra'\n");
        assert!(
            Scene::from_toml_str(&src)
                .unwrap_err()
                .to_string()
                .contains("at most 64")
        );
    }

    #[test]
    fn validates_spotlight_direction_and_cone() {
        let valid = r#"
[scene]
name = "spot-ok"
mode = "3d"
[[lights]]
name = "spot_a"
position = [0.0, 3.0, 0.0]
direction = [0.0, -1.0, 0.2]
cone_deg = 24.0
intensity = 5.0
range = 12.0
"#;
        let scene = Scene::from_toml_str(valid).expect("valid spotlight scene");
        assert_eq!(scene.lights[0].cone_deg, Some(24.0));
        assert_eq!(scene.lights[0].direction, Some([0.0, -1.0, 0.2]));

        let invalid = r#"
[scene]
name = "spot-bad"
mode = "3d"
[[lights]]
name = "spot_zero"
direction = [0.0, 0.0, 0.0]
cone_deg = 180.0
"#;
        let err = Scene::from_toml_str(invalid).unwrap_err().to_string();
        assert!(err.contains("lights[0].direction"));
        assert!(err.contains("lights[0].cone_deg"));
    }

    #[test]
    fn planar_reflection_requires_bounded_3d_surface() {
        let valid = r#"[scene]
name = "lake"
mode = "3d"
[lighting.planar_reflection]
center = [0, 0, 0]
half_extents = [4, 0.1, 4]
strength = 0.7
"#;
        let scene = Scene::from_toml_str(valid).unwrap();
        let plane = scene.lighting.unwrap().planar_reflection.unwrap();
        assert_eq!(plane.ripple, 0.0);
        assert!(!plane.water);

        let invalid = valid
            .replace("3d", "2d")
            .replace("[0, 0, 0]", "[nan, 0, 0]")
            .replace("[4, 0.1, 4]", "[4, 0, inf]")
            .replace("0.7", "-0.7");
        let SceneError::Validation(count, report) =
            Scene::from_toml_str(&format!("{invalid}ripple = nan")).unwrap_err()
        else {
            panic!("expected validation diagnostics");
        };
        assert_eq!(count, 5);
        for suffix in ["", ".center", ".half_extents", ".strength", ".ripple"] {
            let path = format!("lighting.planar_reflection{suffix}");
            assert!(report.0.iter().any(|issue| issue.path == path), "{path}");
        }
        for malformed in [
            valid.replace("0.1", "0.0"),
            valid.replace("0.7", "1.1"),
            valid.replace("0.7", "nan"),
            valid.replace("[0, 0, 0]", "[0, 0]"),
            valid.replace("strength", "strenght"),
            format!("{valid}ripple = 0.11"),
            format!("{valid}ripple = -0.01"),
            format!("{valid}water = 1"),
            format!("{valid}unknown = true"),
        ] {
            assert!(Scene::from_toml_str(&malformed).is_err(), "{malformed}");
        }
    }

    #[test]
    fn planar_reflection_is_optional_and_round_trips_in_json() {
        let mut scene = serde_json::json!({
            "scene": {"name":"lake", "mode":"3d"},
            "lighting": {}
        });
        let legacy = Scene::from_json_str(&scene.to_string()).unwrap();
        let encoded = serde_json::to_value(legacy).unwrap();
        assert!(encoded["lighting"].get("planar_reflection").is_none());
        assert!(encoded["scene"].get("schema_version").is_none());

        scene["lighting"]["planar_reflection"] = serde_json::json!({
            "center": [0, 1, 0], "half_extents": [4, 0.1, 4],
            "strength": 1, "ripple": 0.1, "water": true
        });
        let water = Scene::from_json_str(&scene.to_string()).unwrap();
        let copy = Scene::from_json_str(&serde_json::to_string(&water).unwrap()).unwrap();
        assert_eq!(water.lighting, copy.lighting);
        scene["lighting"]["planar_reflection"]["strength"] = serde_json::json!(0);
        assert!(Scene::from_json_str(&scene.to_string()).is_ok());
        scene["lighting"]["planar_reflection"]["half_extents"] = serde_json::json!([1, -1, 1]);
        let error = Scene::from_json_str(&scene.to_string()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("lighting.planar_reflection.half_extents")
        );
    }

    #[test]
    fn validates_milestone7_trimesh_capsule_layers_and_parent_hierarchy() {
        let valid = r#"
[scene]
name = "m7-ok"
mode = "3d"
[[entities]]
name = "arena"
[entities.body]
body_type = "static"
[entities.collider]
shape = "trimesh"
mesh = "assets/arena.glb"
layer = 1
mask = 6
[[entities]]
name = "hero"
[entities.transform]
position = [0.0, 1.5, 0.0]
[entities.body]
body_type = "kinematic"
ccd = true
[entities.collider]
shape = "capsule"
radius = 0.35
half_height = 0.55
layer = 2
mask = 1
[entities.render]
primitive = "capsule"
[[entities]]
name = "visor"
parent = "hero"
[entities.transform]
position = [0.0, 0.4, 0.3]
[entities.render]
primitive = "box"
"#;
        let scene = Scene::from_toml_str(valid).expect("valid milestone 7 scene");
        assert_eq!(scene.entities[2].parent.as_deref(), Some("hero"));
        assert!(scene.entities[1].body.as_ref().unwrap().ccd);
        assert_eq!(scene.entities[1].collider.as_ref().unwrap().layer, 2);

        let invalid = r#"
[scene]
name = "m7-bad"
mode = "3d"
[[entities]]
name = "a"
parent = "b"
[entities.body]
body_type = "dynamic"
[entities.collider]
shape = "trimesh"
mesh = "assets/level.glb"
[[entities]]
name = "b"
parent = "a"
parent_bone = ""
[entities.collider]
shape = "capsule"
radius = 0.0
half_height = -1.0
"#;
        let err = Scene::from_toml_str(invalid).unwrap_err().to_string();
        assert!(err.contains("trimesh colliders must use a static body"));
        assert!(err.contains("capsule radius"));
        assert!(err.contains("capsule half_height"));
        assert!(err.contains("parent hierarchy contains a cycle"));
        assert!(err.contains("parent_bone must not be empty"));
        assert!(err.contains("parented entities cannot use a dynamic physics body"));
    }

    #[test]
    fn environment_rejects_bad_controls_and_invalid_probe_boxes() {
        let parse = |opts: &str| {
            Scene::from_toml_str(&format!(
                "[scene]\nname='environment'\nmode='3d'\n[lighting]\nskybox='room.png'\n{opts}"
            ))
        };
        let valid = parse("ibl_diffuse=0.0\nibl_specular=1.5\nenvironment_yaw_deg=-90.0\nreflection_probe={center=[0,1,0],half_extents=[2,1,2]}").unwrap();
        let light = valid.lighting.unwrap();
        assert_eq!(light.ibl_diffuse, 0.);
        assert_eq!(light.ibl_specular, 1.5);
        assert_eq!(light.environment_yaw_deg, -90.);
        assert_eq!(light.reflection_probe.unwrap().fade, 0.15);
        let invalid = parse("ibl_diffuse=-0.1\nibl_specular=nan\nenvironment_yaw_deg=inf\nreflection_probe={center=[0,inf,0],half_extents=[1,0,1],fade=1.2}").unwrap_err().to_string();
        for field in [
            "ibl_diffuse",
            "ibl_specular",
            "environment_yaw_deg",
            "reflection_probe.center",
            "reflection_probe.half_extents",
            "reflection_probe.fade",
        ] {
            assert!(invalid.contains(&format!("lighting.{field}")), "{invalid}");
        }
        for (mode, sky) in [("2d", "skybox='x.png'"), ("3d", "")] {
            let source = format!(
                "[scene]\nname='probe'\nmode='{mode}'\n[lighting]\n{sky}\nreflection_probe={{center=[0,0,0],half_extents=[1,1,1]}}"
            );
            assert!(
                Scene::from_toml_str(&source)
                    .unwrap_err()
                    .to_string()
                    .contains("lighting.reflection_probe")
            );
        }
    }

    #[test]
    fn validates_milestone8_alpha_skybox_ssao_and_spot_shadows() {
        let valid = r#"
[scene]
name = "m8-ok"
mode = "3d"
[lighting]
skybox = "assets/twilight_sky.png"
ibl_intensity = 1.25
[post_process]
tonemap = true
ssao_intensity = 0.85
ssao_radius = 0.65
[[lights]]
name = "spot"
position = [0.0, 5.0, 2.0]
direction = [0.0, -1.0, -0.2]
cone_deg = 32.0
shadow_caster = true
[[entities]]
name = "glass"
[entities.render]
primitive = "box"
color = [0.2, 0.8, 1.0, 0.45]
alpha_mode = "blend"
double_sided = true
[[entities]]
name = "grate"
[entities.render]
primitive = "box"
alpha_mode = "mask"
alpha_cutoff = 0.4
"#;
        let scene = Scene::from_toml_str(valid).expect("valid milestone 8 scene");
        assert_eq!(
            scene.lighting.as_ref().unwrap().skybox.as_deref(),
            Some("assets/twilight_sky.png")
        );
        assert!(scene.lights[0].shadow_caster);
        assert_eq!(
            scene.entities[0].render.as_ref().unwrap().alpha_mode,
            Some(AlphaMode::Blend)
        );
        assert_eq!(
            scene.entities[1].render.as_ref().unwrap().alpha_mode,
            Some(AlphaMode::Mask)
        );

        let invalid = r#"
[scene]
name = "m8-bad"
mode = "3d"
[lighting]
skybox = "   "
ibl_intensity = -0.5
[post_process]
contact_shadows = 1.1
decals = [{position=[0,0,0],normal=[0,0,0],radius=1,depth=1,color=[1,1,1,1]}]
ssao_intensity = 5.0
ssao_radius = 0.0
[[lights]]
name = "omni"
position = [0.0, 4.0, 0.0]
shadow_caster = true
[[entities]]
name = "bad_mask"
[entities.render]
primitive = "box"
alpha_mode = "mask"
alpha_cutoff = 1.5
"#;
        let err = Scene::from_toml_str(invalid).unwrap_err().to_string();
        assert!(err.contains("lighting.skybox"));
        assert!(err.contains("lighting.ibl_intensity"));
        assert!(err.contains("post_process.contact_shadows"));
        assert!(err.contains("post_process.decals"));
        assert!(err.contains("post_process.ssao_intensity"));
        assert!(err.contains("post_process.ssao_radius"));
        assert!(err.contains("shadow_caster requires a spotlight direction"));
        assert!(err.contains("render.alpha_cutoff"));
    }
}

#[cfg(test)]
mod heightfield_tests {
    use super::*;
    #[test]
    fn heightfield_validation_and_centered_geometry() {
        let mut grid = ColliderShape::Heightfield {
            heights: vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
            rows: 2,
            cols: 3,
            scale: [2.0, 3.0, 4.0],
        };
        let (v, t) = grid.heightfield_geometry().unwrap();
        assert_eq!(v[0], [-2.0, 0.0, -2.0]);
        assert_eq!(v[5], [2.0, 15.0, 2.0]);
        assert_eq!(t, vec![[0, 3, 1], [1, 3, 4], [1, 4, 2], [2, 4, 5]]);
        if let ColliderShape::Heightfield { heights, .. } = &mut grid {
            heights[0] = f32::NAN;
        }
        assert!(grid.heightfield_geometry().is_none());
        for (rows, cols, scale) in [
            (1, 3, [1.0; 3]),
            (2, 2, [1.0; 3]),
            (2, 3, [0.0; 3]),
            (2, 3, [f32::INFINITY; 3]),
            (u32::MAX, 2, [1.0; 3]),
        ] {
            assert!(
                !ColliderShape::Heightfield {
                    heights: vec![0.0; 6],
                    rows,
                    cols,
                    scale
                }
                .valid_heightfield()
            );
        }
    }
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    #[test]
    fn effect_defaults_round_trip_and_reject_invalid_parameters() {
        let source = r#"[scene]
name = "effects"
mode = "3d"
[[entities]]
name = "torch"
emitter = { rate = 20.0, color_start = [1.0, 0.0, 0.0, 1.0] }
trail = { width = 0.4 }
"#;
        let scene = Scene::from_toml_str(source).unwrap();
        assert!(scene.entities[0].emitter.as_ref().unwrap().enabled);
        assert_eq!(scene.entities[0].trail.as_ref().unwrap().width, 0.4);
        let encoded = serde_json::to_string(&scene).unwrap();
        let decoded: Scene = serde_json::from_str(&encoded).unwrap();
        assert_eq!(scene.entities[0].emitter, decoded.entities[0].emitter);
        assert_eq!(scene.entities[0].trail, decoded.entities[0].trail);
        assert!(Scene::from_toml_str(&source.replace("rate = 20.0", "rate = -1.0")).is_err());
        assert!(Scene::from_toml_str(&source.replace("width = 0.4", "lifetime = 0.0")).is_err());
        assert!(
            !ParticleEmitterDesc {
                size_end: f32::NAN,
                ..Default::default()
            }
            .is_valid()
        );
    }
}
