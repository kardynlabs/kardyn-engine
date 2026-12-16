//! Plain-text TOML and JSON scene representation with schema validation.

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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
    pub scripts: Vec<ScriptDesc>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptDesc {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityDesc {
    pub name: String,
    #[serde(default)]
    pub transform: TransformDesc,
    #[serde(default)]
    pub body: Option<BodyDesc>,
    #[serde(default)]
    pub collider: Option<ColliderDesc>,
    #[serde(default)]
    pub render: Option<RenderDesc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderDesc {
    pub primitive: RenderPrimitive,
    #[serde(default = "default_color")]
    pub color: [f32; 4],
    /// Optional explicit visual size override: [half_x, half_y, half_z] for box/plane or [radius, 0, 0] for sphere/circle.
    #[serde(default)]
    pub size: Option<[f32; 3]>,
}

fn default_color() -> [f32; 4] {
    [0.85, 0.85, 0.88, 1.0]
}

impl Scene {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, SceneError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.display().to_string(),
            source,
        })?;
        match path.extension().and_then(|e| e.to_str()) {
            Some("toml") => Self::from_toml_str(&raw),
            Some("json") => Self::from_json_str(&raw),
            other => Err(SceneError::UnsupportedFormat(
                other.unwrap_or("<none>").to_string(),
            )),
        }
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
            if !all_finite(&cam.position) || !all_finite(&cam.target) || !all_finite(&cam.up) {
                issues.push(ValidationIssue {
                    path: "camera".into(),
                    message: "position, target, and up must be finite".into(),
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

        for (idx, script) in self.scripts.iter().enumerate() {
            if script.path.trim().is_empty() {
                issues.push(ValidationIssue {
                    path: format!("scripts[{idx}].path"),
                    message: "must not be empty".into(),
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
        }

        if issues.is_empty() {
            Ok(())
        } else {
            Err(SceneError::Validation(issues.len(), ValidationReport(issues)))
        }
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
}
