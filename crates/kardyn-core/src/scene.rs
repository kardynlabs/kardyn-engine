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
    pub scripts: Vec<ScriptDesc>,
    #[serde(default)]
    pub audio: Vec<AudioClipDesc>,
    #[serde(default)]
    pub tilemaps: Vec<TilemapDesc>,
    #[serde(default)]
    pub entities: Vec<EntityDesc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneMeta {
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
    #[serde(default = "default_cam_pos")]
    pub position: [f32; 3],
    #[serde(default)]
    pub target: [f32; 3],
    #[serde(default = "default_cam_up")]
    pub up: [f32; 3],
    #[serde(default = "default_fov_deg")]
    pub fov_deg: f32,
    #[serde(default = "default_ortho_height")]
    pub ortho_height: f32,
    #[serde(default)]
    pub follow: Option<String>,
    #[serde(default)]
    pub follow_offset: [f32; 3],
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

impl Default for CameraDesc {
    fn default() -> Self {
        Self {
            position: default_cam_pos(),
            target: [0.0, 0.0, 0.0],
            up: default_cam_up(),
            fov_deg: default_fov_deg(),
            ortho_height: default_ortho_height(),
            follow: None,
            follow_offset: [0.0, 0.0, 0.0],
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase", deny_unknown_fields)]
pub enum ColliderShape {
    Box { half_extents: [f32; 3] },
    Sphere { radius: f32 },
    Circle { radius: f32 },
    Plane {
        #[serde(default = "default_plane_normal")]
        normal: [f32; 3],
        #[serde(default = "default_plane_half_extent")]
        half_extent: f32,
    },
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderPrimitive {
    Box,
    Sphere,
    Circle,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderDesc {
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
    pub atlas: Option<SpriteAtlasDesc>,
    #[serde(default = "default_metallic")]
    pub metallic: f32,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default)]
    pub cast_shadow: Option<bool>,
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
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let mut scene = match path.extension().and_then(|e| e.to_str()) {
            Some("toml") => toml::from_str::<Self>(&raw)?,
            Some("json") => serde_json::from_str::<Self>(&raw)?,
            other => {
                return Err(SceneError::UnsupportedFormat(
                    other.unwrap_or("<none>").to_string(),
                ));
            }
        };
        let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
        scene.resolve_prefabs(base_dir)?;
        scene.validate()?;
        Ok(scene)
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

    /// Resolve any `prefab` references on entities relative to `base_dir`, merging prefab defaults with entity overrides.
    pub fn resolve_prefabs(&mut self, base_dir: &Path) -> Result<(), SceneError> {
        let mut cache: HashMap<String, PrefabTemplate> = HashMap::new();
        for entity in &mut self.entities {
            let Some(prefab_rel) = entity.prefab.clone() else {
                continue;
            };
            let tmpl = if let Some(cached) = cache.get(&prefab_rel) {
                cached.clone()
            } else {
                let full_path = base_dir.join(&prefab_rel);
                let raw = std::fs::read_to_string(&full_path).map_err(|e| SceneError::Prefab {
                    path: full_path.display().to_string(),
                    message: e.to_string(),
                })?;
                let parsed: PrefabFile = match full_path.extension().and_then(|e| e.to_str()) {
                    Some("toml") => toml::from_str(&raw).map_err(|e| SceneError::Prefab {
                        path: full_path.display().to_string(),
                        message: e.to_string(),
                    })?,
                    Some("json") => serde_json::from_str(&raw).map_err(|e| SceneError::Prefab {
                        path: full_path.display().to_string(),
                        message: e.to_string(),
                    })?,
                    other => {
                        return Err(SceneError::Prefab {
                            path: full_path.display().to_string(),
                            message: format!("unsupported prefab extension: {}", other.unwrap_or("<none>")),
                        });
                    }
                };
                cache.insert(prefab_rel, parsed.entity.clone());
                parsed.entity
            };

            if entity.body.is_none() {
                entity.body = tmpl.body;
            }
            if entity.collider.is_none() {
                entity.collider = tmpl.collider;
            }
            if entity.render.is_none() {
                entity.render = tmpl.render;
            }
            if let Some(t) = tmpl.transform
                && entity.transform == TransformDesc::default()
            {
                entity.transform = t;
            }
            for tag in tmpl.tags {
                if !entity.tags.contains(&tag) {
                    entity.tags.push(tag);
                }
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), SceneError> {
        let mut issues = Vec::new();

        if self.scene.name.trim().is_empty() {
            issues.push(ValidationIssue {
                path: "scene.name".into(),
                message: "must not be empty".into(),
            });
        }
        if !self.scene.fixed_dt.is_finite() || self.scene.fixed_dt <= 0.0 || self.scene.fixed_dt > 0.5 {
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
            if !all_finite(&cam.position)
                || !all_finite(&cam.target)
                || !all_finite(&cam.up)
                || !all_finite(&cam.follow_offset)
            {
                issues.push(ValidationIssue {
                    path: "camera".into(),
                    message: "position, target, up, and follow_offset must be finite".into(),
                });
            }
            if !cam.fov_deg.is_finite() || cam.fov_deg <= 1.0 || cam.fov_deg >= 179.0 {
                issues.push(ValidationIssue {
                    path: "camera.fov_deg".into(),
                    message: "must be in (1.0, 179.0)".into(),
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
            if !light.intensity.is_finite() || light.intensity < 0.0 {
                issues.push(ValidationIssue {
                    path: "lighting.intensity".into(),
                    message: "must be finite and >= 0.0".into(),
                });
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
            if self.scene.mode != PhysicsMode::Mode2D && !tm.solid_tiles.is_empty() {
                issues.push(ValidationIssue {
                    path: format!("{prefix}.solid_tiles"),
                    message: "tilemap colliders are only valid in 2d mode".into(),
                });
            }
        }

        let mut seen_names = HashSet::new();
        for (idx, entity) in self.entities.iter().enumerate() {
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
                if !body.restitution.is_finite() || body.restitution < 0.0 || body.restitution > 2.0 {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.body.restitution"),
                        message: "must be finite and in [0.0, 2.0]".into(),
                    });
                }
                if entity.collider.is_none() {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.collider"),
                        message: "entities with a body must define a collider".into(),
                    });
                }
            }

            if let Some(collider) = &entity.collider {
                match &collider.shape {
                    ColliderShape::Box { half_extents } => {
                        let [hx, hy, hz] = *half_extents;
                        let valid_z = match self.scene.mode {
                            PhysicsMode::Mode2D => hz.is_finite() && hz >= 0.0,
                            PhysicsMode::Mode3D => hz.is_finite() && hz > 0.0,
                        };
                        if !hx.is_finite() || hx <= 0.0 || !hy.is_finite() || hy <= 0.0 || !valid_z {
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
                                message: "sphere collider is only valid in 3d mode (use circle in 2d)".into(),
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
                                message: "circle collider is only valid in 2d mode (use sphere in 3d)".into(),
                            });
                        }
                        if !radius.is_finite() || *radius <= 0.0 {
                            issues.push(ValidationIssue {
                                path: format!("{prefix}.collider.radius"),
                                message: "must be finite and > 0.0".into(),
                            });
                        }
                    }
                    ColliderShape::Plane { normal, half_extent } => {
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
                    }
                }
            }

            if let Some(render) = &entity.render {
                if render.primitive == RenderPrimitive::Mesh && render.mesh.is_none() {
                    issues.push(ValidationIssue {
                        path: format!("{prefix}.render.mesh"),
                        message: "mesh render primitive requires a mesh path".into(),
                    });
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
            }
        }

        if issues.is_empty() {
            Ok(())
        } else {
            Err(SceneError::Validation(issues.len(), ValidationReport(issues)))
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

fn all_finite(arr: &[f32]) -> bool {
    arr.iter().all(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn resolves_prefabs_with_overrides() {
        let dir = std::env::temp_dir().join("kardyn_prefab_test");
        let _ = std::fs::create_dir_all(&dir);
        let prefab_path = dir.join("crate.toml");
        std::fs::write(
            &prefab_path,
            r#"
[entity]
tags = ["crate", "destructible"]
[entity.body]
body_type = "dynamic"
mass = 2.0
[entity.collider]
shape = "box"
half_extents = [0.5, 0.5, 0.5]
[entity.render]
primitive = "box"
color = [0.9, 0.5, 0.2, 1.0]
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
position = [1.0, 2.0, 0.0]
"#,
        )
        .unwrap();

        let scene = Scene::from_file(&scene_path).expect("resolve prefab scene");
        let e = &scene.entities[0];
        assert!(e.body.is_some());
        assert!(e.collider.is_some());
        assert!(e.render.is_some());
        assert_eq!(e.transform.position, [1.0, 2.0, 0.0]);
        assert!(e.tags.contains(&"special".to_string()));
        assert!(e.tags.contains(&"crate".to_string()));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
