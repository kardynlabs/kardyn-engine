//! Fixed-capacity reusable entity pool descriptors, validation, and runtime statistics.

use crate::scene::{BodyType, ParticleEmitterDesc, PhysicsMode, TrailDesc};
use serde::{Deserialize, Serialize};

pub const MAX_POOLS: usize = 64;
pub const MAX_POOL_CAPACITY: u32 = 4096;
pub const MAX_TOTAL_POOL_CAPACITY: usize = 8192;
pub const MAX_POOL_TAGS: usize = 32;

/// Collider and primitive shape supported by pooled entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PoolShape {
    Box,
    Circle,
    Sphere,
    Capsule,
}

/// Pool creation parameters: fixed capacity, optional prewarm count, and reset template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolSpec {
    pub capacity: u32,
    #[serde(default)]
    pub prewarm: u32,
    #[serde(default)]
    pub template: PoolTemplate,
}

/// Reusable entity template restored on every slot acquire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolTemplate {
    /// Name of a 3D scene entity whose mesh and material properties are reused.
    #[serde(default)]
    pub mesh_source: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_scale")]
    pub scale: [f32; 3],
    #[serde(default)]
    pub body_type: Option<BodyType>,
    #[serde(default = "default_one")]
    pub mass: f32,
    #[serde(default = "default_friction")]
    pub friction: f32,
    #[serde(default = "default_restitution")]
    pub restitution: f32,
    #[serde(default = "default_damping")]
    pub linear_damping: f32,
    #[serde(default = "default_damping")]
    pub angular_damping: f32,
    #[serde(default = "default_one")]
    pub gravity_scale: f32,
    #[serde(default)]
    pub fixed_rotation: bool,
    #[serde(default)]
    pub ccd: bool,
    #[serde(default)]
    pub shape: Option<PoolShape>,
    #[serde(default)]
    pub half_extents: Option<[f32; 3]>,
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub half_height: Option<f32>,
    #[serde(default)]
    pub is_sensor: bool,
    #[serde(default = "default_layer")]
    pub layer: u32,
    #[serde(default = "default_mask")]
    pub mask: u32,
    #[serde(default = "default_color")]
    pub color: [f32; 4],
    #[serde(default)]
    pub emissive: [f32; 3],
    #[serde(default)]
    pub linear_velocity: [f32; 3],
    #[serde(default)]
    pub angular_velocity: [f32; 3],
    #[serde(default)]
    pub cast_shadow: Option<bool>,
    #[serde(default)]
    pub health: Option<u32>,
    #[serde(default)]
    pub emitter: Option<ParticleEmitterDesc>,
    #[serde(default)]
    pub trail: Option<TrailDesc>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub parent_bone: Option<String>,
}

impl Default for PoolTemplate {
    fn default() -> Self {
        Self {
            mesh_source: None,
            tags: Vec::new(),
            position: [0.0; 3],
            rotation_deg: [0.0; 3],
            scale: default_scale(),
            body_type: None,
            mass: default_one(),
            friction: default_friction(),
            restitution: default_restitution(),
            linear_damping: default_damping(),
            angular_damping: default_damping(),
            gravity_scale: default_one(),
            fixed_rotation: false,
            ccd: false,
            shape: None,
            half_extents: None,
            radius: None,
            half_height: None,
            is_sensor: false,
            layer: default_layer(),
            mask: default_mask(),
            color: default_color(),
            emissive: [0.0; 3],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            cast_shadow: None,
            health: None,
            emitter: None,
            trail: None,
            parent: None,
            parent_bone: None,
        }
    }
}

/// Optional per-acquire overrides applied on top of the pool template for one lease.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolAcquireSpec {
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    #[serde(default)]
    pub scale: Option<[f32; 3]>,
    #[serde(default)]
    pub linear_velocity: Option<[f32; 3]>,
    #[serde(default)]
    pub angular_velocity: Option<[f32; 3]>,
    #[serde(default)]
    pub color: Option<[f32; 4]>,
    #[serde(default)]
    pub emissive: Option<[f32; 3]>,
    #[serde(default)]
    pub health: Option<Option<u32>>,
    #[serde(default)]
    pub parent: Option<Option<String>>,
    #[serde(default)]
    pub parent_bone: Option<Option<String>>,
}

/// Deterministic runtime counters and slot occupancy for a single pool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolStats {
    pub capacity: u32,
    pub active: u32,
    pub available: u32,
    pub peak_active: u32,
    pub acquires: u64,
    pub releases: u64,
    pub reused: u64,
}

fn default_scale() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_one() -> f32 {
    1.0
}

fn default_friction() -> f32 {
    0.5
}

fn default_restitution() -> f32 {
    0.2
}

fn default_damping() -> f32 {
    0.02
}

fn default_layer() -> u32 {
    1
}

fn default_mask() -> u32 {
    u32::MAX
}

fn default_color() -> [f32; 4] {
    [0.85, 0.85, 0.9, 1.0]
}

fn all_finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

fn valid_tag(tag: &str) -> bool {
    !tag.trim().is_empty() && tag.len() <= 128 && !tag.chars().any(char::is_control)
}

/// Validate a pool identifier. Disallows `#`, control characters, and reserved prefixes.
pub fn valid_pool_id(id: &str) -> bool {
    !id.is_empty()
        && id == id.trim()
        && id.len() <= 64
        && !id.chars().any(|c| c.is_control() || c == '#')
        && !id.contains("__col_")
        && !id.contains("__tile_")
}

impl PoolSpec {
    pub fn validate(&self, mode: PhysicsMode) -> bool {
        (1..=MAX_POOL_CAPACITY).contains(&self.capacity)
            && self.prewarm <= self.capacity
            && self.template.validate(mode)
    }
}

impl PoolTemplate {
    pub fn resolved_shape(&self, mode: PhysicsMode) -> PoolShape {
        self.shape.unwrap_or(match mode {
            PhysicsMode::Mode2D => PoolShape::Circle,
            PhysicsMode::Mode3D => PoolShape::Box,
        })
    }

    pub fn validate(&self, mode: PhysicsMode) -> bool {
        if !all_finite(&self.position)
            || !all_finite(&self.rotation_deg)
            || !all_finite(&self.scale)
            || self.scale.iter().any(|&v| v <= 0.0)
            || !self.mass.is_finite()
            || self.mass <= 0.0
            || !self.friction.is_finite()
            || self.friction < 0.0
            || !self.restitution.is_finite()
            || self.restitution < 0.0
            || !self.linear_damping.is_finite()
            || self.linear_damping < 0.0
            || !self.angular_damping.is_finite()
            || self.angular_damping < 0.0
            || !self.gravity_scale.is_finite()
            || !all_finite(&self.color)
            || !all_finite(&self.emissive)
            || self.emissive.iter().any(|&v| v < 0.0)
            || !all_finite(&self.linear_velocity)
            || !all_finite(&self.angular_velocity)
        {
            return false;
        }
        if self.tags.len() > MAX_POOL_TAGS || !self.tags.iter().all(|t| valid_tag(t)) {
            return false;
        }
        if let Some(source) = &self.mesh_source
            && (mode != PhysicsMode::Mode3D || source.trim().is_empty())
        {
            return false;
        }
        if let Some(parent) = &self.parent
            && (parent.trim().is_empty() || self.body_type == Some(BodyType::Dynamic))
        {
            return false;
        }
        if let Some(bone) = &self.parent_bone
            && (bone.trim().is_empty() || self.parent.is_none())
        {
            return false;
        }
        if let Some(emitter) = &self.emitter
            && !emitter.is_valid()
        {
            return false;
        }
        if let Some(trail) = &self.trail
            && !trail.is_valid()
        {
            return false;
        }
        match self.resolved_shape(mode) {
            PoolShape::Box => {
                let he = self.half_extents.unwrap_or([0.5, 0.5, 0.5]);
                all_finite(&he)
                    && he[0] > 0.0
                    && he[1] > 0.0
                    && (mode == PhysicsMode::Mode2D || he[2] > 0.0)
            }
            PoolShape::Circle => {
                let r = self.radius.unwrap_or(0.4);
                mode == PhysicsMode::Mode2D && r.is_finite() && r > 0.0
            }
            PoolShape::Sphere => {
                let r = self.radius.unwrap_or(0.4);
                mode == PhysicsMode::Mode3D && r.is_finite() && r > 0.0
            }
            PoolShape::Capsule => {
                let r = self.radius.unwrap_or(0.35);
                let hh = self.half_height.unwrap_or(0.5);
                r.is_finite() && r > 0.0 && hh.is_finite() && hh > 0.0
            }
        }
    }
}

impl PoolAcquireSpec {
    pub fn validate(&self) -> bool {
        if let Some(p) = self.position
            && !all_finite(&p)
        {
            return false;
        }
        if let Some(r) = self.rotation_deg
            && !all_finite(&r)
        {
            return false;
        }
        if let Some(s) = self.scale
            && (!all_finite(&s) || s.iter().any(|&v| v <= 0.0))
        {
            return false;
        }
        if let Some(v) = self.linear_velocity
            && !all_finite(&v)
        {
            return false;
        }
        if let Some(v) = self.angular_velocity
            && !all_finite(&v)
        {
            return false;
        }
        if let Some(c) = self.color
            && !all_finite(&c)
        {
            return false;
        }
        if let Some(e) = self.emissive
            && (!all_finite(&e) || e.iter().any(|&v| v < 0.0))
        {
            return false;
        }
        if let Some(Some(parent)) = &self.parent
            && parent.trim().is_empty()
        {
            return false;
        }
        if let Some(Some(bone)) = &self.parent_bone
            && bone.trim().is_empty()
        {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_id_validation_rejects_reserved_and_malformed_names() {
        assert!(valid_pool_id("bullets"));
        assert!(valid_pool_id("enemy_drones-1"));
        for bad in [
            "",
            " ",
            " bullets",
            "bullets ",
            "a#0",
            "line\nbreak",
            "foo__col_0",
            "foo__tile_1",
            &"x".repeat(65),
        ] {
            assert!(!valid_pool_id(bad), "should reject {bad:?}");
        }
    }

    #[test]
    fn pool_spec_validation_enforces_capacity_and_mode_shapes() {
        let base = PoolSpec {
            capacity: 4,
            prewarm: 2,
            template: PoolTemplate::default(),
        };
        assert!(base.validate(PhysicsMode::Mode2D));
        assert!(base.validate(PhysicsMode::Mode3D));

        assert!(
            !PoolSpec {
                capacity: 0,
                prewarm: 0,
                template: PoolTemplate::default(),
            }
            .validate(PhysicsMode::Mode2D)
        );
        assert!(
            !PoolSpec {
                capacity: MAX_POOL_CAPACITY + 1,
                prewarm: 0,
                template: PoolTemplate::default(),
            }
            .validate(PhysicsMode::Mode3D)
        );
        assert!(
            !PoolSpec {
                capacity: 2,
                prewarm: 3,
                template: PoolTemplate::default(),
            }
            .validate(PhysicsMode::Mode2D)
        );

        let sphere = PoolSpec {
            capacity: 2,
            prewarm: 0,
            template: PoolTemplate {
                shape: Some(PoolShape::Sphere),
                ..Default::default()
            },
        };
        assert!(!sphere.validate(PhysicsMode::Mode2D));
        assert!(sphere.validate(PhysicsMode::Mode3D));

        let circle = PoolSpec {
            capacity: 2,
            prewarm: 0,
            template: PoolTemplate {
                shape: Some(PoolShape::Circle),
                ..Default::default()
            },
        };
        assert!(circle.validate(PhysicsMode::Mode2D));
        assert!(!circle.validate(PhysicsMode::Mode3D));

        let bad_parent = PoolSpec {
            capacity: 1,
            prewarm: 0,
            template: PoolTemplate {
                body_type: Some(BodyType::Dynamic),
                parent: Some("hero".into()),
                ..Default::default()
            },
        };
        assert!(!bad_parent.validate(PhysicsMode::Mode3D));

        let bad_mesh = PoolSpec {
            capacity: 1,
            prewarm: 0,
            template: PoolTemplate {
                mesh_source: Some("crate".into()),
                ..Default::default()
            },
        };
        assert!(!bad_mesh.validate(PhysicsMode::Mode2D));
        assert!(bad_mesh.validate(PhysicsMode::Mode3D));
    }

    #[test]
    fn acquire_override_validation_rejects_invalid_numbers_and_blank_parents() {
        assert!(PoolAcquireSpec::default().validate());
        assert!(
            !PoolAcquireSpec {
                position: Some([f32::NAN, 0.0, 0.0]),
                ..Default::default()
            }
            .validate()
        );
        assert!(
            !PoolAcquireSpec {
                scale: Some([1.0, 0.0, 1.0]),
                ..Default::default()
            }
            .validate()
        );
        assert!(
            !PoolAcquireSpec {
                emissive: Some([-0.1, 0.0, 0.0]),
                ..Default::default()
            }
            .validate()
        );
        assert!(
            !PoolAcquireSpec {
                parent: Some(Some("  ".into())),
                ..Default::default()
            }
            .validate()
        );
        assert!(
            PoolAcquireSpec {
                parent: Some(None),
                health: Some(Some(12)),
                ..Default::default()
            }
            .validate()
        );
    }
}
