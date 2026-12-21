//! Unified deterministic 2D (Box2D) and 3D (Jolt Physics) physics layer.

mod backend2d;
mod backend3d;

use glam::{Quat, Vec3};
use kardyn_core::{
    BodyDesc, ColliderDesc, CollisionEvent, EntityId, JointDesc, PhysicsMode, RaySpan, RaycastHit,
    TransformDesc,
};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PhysicsError {
    #[error("2D physics (Box2D) error: {0}")]
    Box2D(String),
    #[error("3D physics (Jolt) error: {0}")]
    Jolt3D(String),
    #[error("unsupported collider for physics mode: {0}")]
    UnsupportedCollider(String),
    #[error("unknown physics entity: {0}")]
    UnknownEntity(EntityId),
}

/// Snapshot of a rigid body's kinematic state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyState {
    pub position: Vec3,
    pub rotation: Quat,
    pub linear_velocity: Vec3,
    pub angular_velocity: Vec3,
}

/// Configuration for [`PhysicsWorld::move_character`] collide-and-slide sweeps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMoveOptions {
    /// Maximum walkable floor slope angle in degrees (default `45.0`).
    pub max_slope_deg: f32,
    /// Maximum vertical stair step-up height in world units (default `0.3`).
    pub step_height: f32,
    /// Small collision clearance margin kept away from walls and floors (default `0.02`).
    pub skin_width: f32,
    /// Maximum number of horizontal slide iterations per call (default `4`).
    pub max_slides: u32,
}

impl Default for CharacterMoveOptions {
    fn default() -> Self {
        Self {
            max_slope_deg: 45.0,
            step_height: 0.3,
            skin_width: 0.02,
            max_slides: 4,
        }
    }
}

/// Result of a [`PhysicsWorld::move_character`] sweep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMoveResult {
    pub position: Vec3,
    pub grounded: bool,
    pub hit_wall: bool,
    pub hit_ceiling: bool,
    pub ground_normal: Vec3,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SweepHit {
    pub fraction: f32,
    pub normal: Vec3,
    pub penetration_depth: f32,
}

enum Backend {
    Mode2D(Box<backend2d::Physics2D>),
    Mode3D(Box<backend3d::Physics3D>),
}

/// Unified physics world backed by Box2D (2D) or Jolt Physics (3D).
pub struct PhysicsWorld {
    mode: PhysicsMode,
    backend: Backend,
}

impl PhysicsWorld {
    pub fn new(mode: PhysicsMode, gravity: Vec3) -> Result<Self, PhysicsError> {
        let backend = match mode {
            PhysicsMode::Mode2D => Backend::Mode2D(Box::new(backend2d::Physics2D::new(gravity)?)),
            PhysicsMode::Mode3D => Backend::Mode3D(Box::new(backend3d::Physics3D::new(gravity)?)),
        };
        Ok(Self { mode, backend })
    }

    pub fn mode(&self) -> PhysicsMode {
        self.mode
    }

    pub fn add_entity(
        &mut self,
        id: EntityId,
        name: String,
        transform: &TransformDesc,
        body: &BodyDesc,
        collider: &ColliderDesc,
    ) -> Result<(), PhysicsError> {
        self.add_entity_with_root(id, name, transform, body, collider, None)
    }

    pub fn add_entity_with_root(
        &mut self,
        id: EntityId,
        name: String,
        transform: &TransformDesc,
        body: &BodyDesc,
        collider: &ColliderDesc,
        asset_root: Option<&Path>,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.add_entity(id, name, transform, body, collider),
            Backend::Mode3D(w) => w.add_entity(id, name, transform, body, collider, asset_root),
        }
    }

    pub fn add_joint(
        &mut self,
        id_a: EntityId,
        id_b: EntityId,
        joint: &JointDesc,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.add_joint(id_a, id_b, joint),
            Backend::Mode3D(w) => w.add_joint(id_a, id_b, joint),
        }
    }

    pub fn step(&mut self, dt: f32, tick: u64) -> Result<Vec<CollisionEvent>, PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => Ok(w.step(dt, tick)),
            Backend::Mode3D(w) => w.step(dt, tick),
        }
    }

    pub fn body_state(&self, id: EntityId) -> Option<BodyState> {
        match &self.backend {
            Backend::Mode2D(w) => w.body_state(id),
            Backend::Mode3D(w) => w.body_state(id),
        }
    }

    pub fn remove_entity(&mut self, id: EntityId) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.remove_entity(id),
            Backend::Mode3D(w) => w.remove_entity(id),
        }
    }

    pub fn body_count(&self) -> usize {
        match &self.backend {
            Backend::Mode2D(w) => w.body_count(),
            Backend::Mode3D(w) => w.body_count(),
        }
    }

    pub fn set_position(&mut self, id: EntityId, position: Vec3) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.set_position(id, position),
            Backend::Mode3D(w) => w.set_position(id, position),
        }
    }

    pub fn set_rotation(&mut self, id: EntityId, rotation: Quat) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.set_rotation(id, rotation),
            Backend::Mode3D(w) => w.set_rotation(id, rotation),
        }
    }

    pub fn set_linear_velocity(
        &mut self,
        id: EntityId,
        velocity: Vec3,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.set_linear_velocity(id, velocity),
            Backend::Mode3D(w) => w.set_linear_velocity(id, velocity),
        }
    }

    pub fn apply_impulse(&mut self, id: EntityId, impulse: Vec3) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.apply_impulse(id, impulse),
            Backend::Mode3D(w) => w.apply_impulse(id, impulse),
        }
    }

    pub fn set_angular_velocity(
        &mut self,
        id: EntityId,
        angular_velocity: Vec3,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.set_angular_velocity(id, angular_velocity),
            Backend::Mode3D(w) => w.set_angular_velocity(id, angular_velocity),
        }
    }

    pub fn apply_angular_impulse(
        &mut self,
        id: EntityId,
        impulse: Vec3,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode2D(w) => w.apply_angular_impulse(id, impulse),
            Backend::Mode3D(w) => w.apply_angular_impulse(id, impulse),
        }
    }

    /// Collider overlaps, including sensors, with one result per entity.
    pub fn overlap_sphere(&self, center: Vec3, radius: f32) -> Result<Vec<EntityId>, PhysicsError> {
        if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return Ok(Vec::new());
        }
        let mut ids = match &self.backend {
            Backend::Mode3D(w) => w.overlap_sphere(center, radius)?,
            Backend::Mode2D(w) => w.overlap_sphere(center, radius),
        };
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    /// Nearest solid on a finite segment that matches the caller's filter.
    pub fn first_obstacle(
        &self,
        origin: Vec3,
        end: Vec3,
        mut accept: impl FnMut(EntityId) -> bool,
    ) -> Result<Option<EntityId>, PhysicsError> {
        let mut delta = end - origin;
        if self.mode() == PhysicsMode::Mode2D {
            delta.z = 0.0;
        }
        if !origin.is_finite() || !delta.is_finite() || delta.length_squared() < 1e-10 {
            return Ok(None);
        }
        let hits = match &self.backend {
            Backend::Mode3D(w) => w.sight_hits(origin, delta)?,
            Backend::Mode2D(w) => w.sight_hits(origin, delta),
        };
        Ok(hits
            .into_iter()
            .filter(|&(id, _)| accept(id))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|h| h.0))
    }

    /// Nearest first, excluding sensors. Only the 3D backend has solid intervals.
    pub fn raycast_all(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<EntityId>,
    ) -> Result<Vec<RaySpan>, PhysicsError> {
        match &self.backend {
            Backend::Mode3D(w) => w.raycast_all(origin, direction, max_distance, exclude),
            Backend::Mode2D(_) => Ok(Vec::new()),
        }
    }

    /// Apply linear and angular momentum together at a world-space point.
    pub fn apply_impulse_at_point(
        &mut self,
        id: EntityId,
        impulse: Vec3,
        point: Vec3,
    ) -> Result<(), PhysicsError> {
        match &mut self.backend {
            Backend::Mode3D(w) => w.apply_impulse_at_point(id, impulse, point),
            Backend::Mode2D(_) => Err(PhysicsError::Box2D("point impulses require 3D".into())),
        }
    }

    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
    ) -> Result<Option<RaycastHit>, PhysicsError> {
        self.raycast_excluding(origin, direction, max_distance, None)
    }

    /// Ignore a 3D body, for example when firing from inside a player capsule.
    pub fn raycast_excluding(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<EntityId>,
    ) -> Result<Option<RaycastHit>, PhysicsError> {
        match &self.backend {
            Backend::Mode2D(w) => Ok(w.raycast(origin, direction, max_distance)),
            Backend::Mode3D(w) => w.raycast(origin, direction, max_distance, exclude),
        }
    }

    /// Fraction of a 3D sphere sweep that is clear of solid bodies on the selected layers.
    /// The optional excluded entity need not have a physics body.
    pub fn sweep_sphere(
        &mut self,
        origin: Vec3,
        delta: Vec3,
        radius: f32,
        exclude: Option<EntityId>,
        layers: u32,
    ) -> Result<f32, PhysicsError> {
        if !origin.is_finite()
            || !(origin + delta).is_finite()
            || !radius.is_finite()
            || radius <= 0.
        {
            return Err(PhysicsError::UnsupportedCollider(
                "invalid sphere sweep".into(),
            ));
        }
        match &mut self.backend {
            Backend::Mode3D(w) => w.sweep_sphere(origin, delta, radius, exclude, layers),
            Backend::Mode2D(_) => Err(PhysicsError::UnsupportedCollider(
                "sphere sweeps require 3D".into(),
            )),
        }
    }

    /// Resize an upright kinematic capsule while keeping its feet in place.
    /// Returns false if overhead geometry blocks the requested stance.
    pub fn resize_capsule(
        &mut self,
        id: EntityId,
        radius: f32,
        previous: f32,
        next: f32,
    ) -> Result<bool, PhysicsError> {
        if !next.is_finite() || next <= 0.0 {
            return Ok(false);
        }
        match &mut self.backend {
            Backend::Mode3D(w) => w.resize_capsule(id, radius, previous, next),
            Backend::Mode2D(_) => Ok(false),
        }
    }

    /// Move a rigid body as a kinematic character using shape-sweep collide-and-slide,
    /// walkable slope projection, optional stair step-up, and ground probing.
    /// Sensor colliders are automatically ignored so trigger volumes do not block movement.
    pub fn move_character(
        &mut self,
        id: EntityId,
        delta: Vec3,
        options: CharacterMoveOptions,
    ) -> Result<CharacterMoveResult, PhysicsError> {
        let start = self
            .body_state(id)
            .ok_or(PhysicsError::UnknownEntity(id))?
            .position;
        let clamped_delta = match self.mode {
            PhysicsMode::Mode2D => Vec3::new(delta.x, delta.y, 0.0),
            PhysicsMode::Mode3D => delta,
        };
        let is_2d = self.mode == PhysicsMode::Mode2D;
        let result =
            sweep_move_character(
                start,
                clamped_delta,
                options,
                is_2d,
                |orig, d| match &self.backend {
                    Backend::Mode2D(w) => w.sweep_entity(id, orig, d),
                    Backend::Mode3D(w) => w.sweep_entity(id, orig, d),
                },
            )?;
        if start != result.position {
            self.set_position(id, result.position)?;
        }
        Ok(result)
    }
}

fn sweep_move_character<F>(
    start: Vec3,
    delta: Vec3,
    options: CharacterMoveOptions,
    is_2d: bool,
    mut sweep: F,
) -> Result<CharacterMoveResult, PhysicsError>
where
    F: FnMut(Vec3, Vec3) -> Result<Option<SweepHit>, PhysicsError>,
{
    let skin = options.skin_width.clamp(0.001, 0.25);
    let max_slides = options.max_slides.clamp(1, 8);
    let min_ground_ny = options.max_slope_deg.clamp(0.0, 89.0).to_radians().cos();
    let step_height = options.step_height.max(0.0);

    let mut pos = start;
    let mut grounded = false;
    let mut hit_wall = false;
    let mut hit_ceiling = false;
    let mut ground_normal = Vec3::Y;

    // 1. Horizontal collide-and-slide with walkable slope projection and optional stair step-up.
    let mut rem_h = Vec3::new(delta.x, 0.0, if is_2d { 0.0 } else { delta.z });
    let mut stepped_this_move = false;
    for _ in 0..max_slides {
        let dist = rem_h.length();
        if dist <= 1e-5 {
            break;
        }
        let dir = rem_h / dist;
        let cast_len = dist + skin;
        let Some(hit) = sweep(pos, dir * cast_len)? else {
            pos += rem_h;
            break;
        };

        let n = if is_2d {
            Vec3::new(hit.normal.x, hit.normal.y, 0.0).normalize_or(-dir)
        } else {
            hit.normal.normalize_or(-dir)
        };

        let hit_dist = hit.fraction * cast_len;
        if hit_dist >= cast_len - 1e-5 {
            pos += rem_h;
            break;
        }

        // Ignore grazing floor contacts when moving parallel to a flat walkable surface.
        if n.y >= 0.92 && dir.dot(n) >= -1e-3 {
            pos += rem_h;
            break;
        }

        // If starting genuinely penetrating an obstacle, nudge gently out along outward normal.
        if hit.fraction <= 0.0 && hit.penetration_depth > 1e-4 && n.dot(dir) < 0.0 {
            let push = (hit.penetration_depth + skin * 0.5).min(0.25);
            pos += n * push;
        }

        let safe_dist = (hit_dist - skin).clamp(0.0, dist);
        let moved = dir * safe_dist;
        pos += moved;
        let leftover = rem_h - moved;

        if n.y >= min_ground_ny {
            // Walkable slope: project remaining motion up the slope surface.
            grounded = true;
            ground_normal = n;
            let proj = leftover - n * leftover.dot(n);
            rem_h = if is_2d {
                Vec3::new(proj.x, proj.y, 0.0)
            } else {
                proj
            };
        } else {
            // Steep obstacle: attempt stair step-up once before wall sliding.
            let mut stepped = false;
            if step_height > skin && !stepped_this_move && leftover.length_squared() > 1e-6 {
                let up_cast = step_height + skin;
                let lift = match sweep(pos, Vec3::new(0.0, up_cast, 0.0))? {
                    Some(up_hit) => (up_hit.fraction * up_cast - skin).clamp(0.0, step_height),
                    None => step_height,
                };
                if lift > skin * 1.5 {
                    let lifted_pos = pos + Vec3::new(0.0, lift, 0.0);
                    let fwd_dist = leftover.length();
                    let fwd_dir = leftover / fwd_dist;
                    let fwd_cast = fwd_dist + skin;
                    let fwd_advance = match sweep(lifted_pos, fwd_dir * fwd_cast)? {
                        Some(fh) => (fh.fraction * fwd_cast - skin).clamp(0.0, fwd_dist),
                        None => fwd_dist,
                    };
                    if fwd_advance > skin * 0.5 || (!is_2d && fwd_advance > 1e-5) {
                        let advanced_pos = lifted_pos + fwd_dir * fwd_advance;
                        let drop_dist = lift + skin * 2.0;
                        if let Some(land) = sweep(advanced_pos, Vec3::new(0.0, -drop_dist, 0.0))? {
                            let ln = if is_2d {
                                Vec3::new(land.normal.x, land.normal.y, 0.0).normalize_or(Vec3::Y)
                            } else {
                                land.normal.normalize_or(Vec3::Y)
                            };
                            // A capsule at walking speed can touch just the rounded lip
                            // on this tick. Check for a reachable tread beyond it, but
                            // never move farther than the requested horizontal distance.
                            let down = -Vec3::Y * drop_dist;
                            let support = if ln.y >= min_ground_ny {
                                Some(ln)
                            } else if !is_2d
                                && ln.y > 0.
                                && delta.y <= 0.
                                && fwd_advance >= fwd_dist
                                && sweep(advanced_pos, fwd_dir * lift)?.is_none()
                            {
                                sweep(advanced_pos + fwd_dir * lift, down)?
                                    .filter(|h| {
                                        h.normal.y >= min_ground_ny
                                            && h.fraction > 0.
                                            && h.fraction < land.fraction
                                    })
                                    .map(|h| h.normal)
                            } else {
                                None
                            };
                            if let Some(normal) = support {
                                let drop = (land.fraction * drop_dist - skin).clamp(0.0, drop_dist);
                                pos = advanced_pos - Vec3::new(0.0, drop, 0.0);
                                grounded = true;
                                ground_normal = normal;
                                rem_h = leftover - fwd_dir * fwd_advance;
                                stepped = true;
                                stepped_this_move = true;
                            }
                        }
                    }
                }
            }
            if !stepped {
                hit_wall = true;
                let n_h = Vec3::new(n.x, 0.0, if is_2d { 0.0 } else { n.z }).normalize_or_zero();
                if n_h.length_squared() > 1e-6 {
                    let into = leftover.dot(n_h);
                    if into < 0.0 {
                        rem_h = leftover - n_h * into;
                    } else {
                        rem_h = leftover;
                    }
                    rem_h.y = 0.0;
                } else {
                    break;
                }
            }
        }
    }

    // 2. Vertical movement sweep (extended by `skin` so gravity never erodes the clearance margin).
    if delta.y.abs() > 1e-6 {
        let sign = delta.y.signum();
        let dist = delta.y.abs();
        let cast_len = dist + skin;
        let vert = Vec3::new(0.0, sign * cast_len, 0.0);
        if let Some(hit) = sweep(pos, vert)? {
            let n = if is_2d {
                Vec3::new(hit.normal.x, hit.normal.y, 0.0).normalize_or(Vec3::Y)
            } else {
                hit.normal.normalize_or(Vec3::Y)
            };
            let hit_dist = hit.fraction * cast_len;
            let safe = (hit_dist - skin).clamp(0.0, dist);
            pos.y += safe * sign;
            if delta.y < 0.0 && n.y >= min_ground_ny {
                grounded = true;
                ground_normal = n;
            } else if delta.y > 0.0 && n.y < -0.5 {
                hit_ceiling = true;
            }
        } else {
            pos.y += delta.y;
        }
    }

    // 3. Short ground probe when not ascending so standing/walking characters report grounded reliably.
    if !grounded && delta.y <= 1e-4 {
        let probe = Vec3::new(0.0, -(skin + 0.06), 0.0);
        if let Some(hit) = sweep(pos, probe)? {
            let n = if is_2d {
                Vec3::new(hit.normal.x, hit.normal.y, 0.0).normalize_or(Vec3::Y)
            } else {
                hit.normal.normalize_or(Vec3::Y)
            };
            if n.y >= min_ground_ny {
                grounded = true;
                ground_normal = n;
            }
        }
    }

    if is_2d {
        pos.z = 0.0;
    }
    Ok(CharacterMoveResult {
        position: pos,
        grounded,
        hit_wall,
        hit_ceiling,
        ground_normal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::{BodyType, ColliderShape, EntityAllocator};

    #[test]
    fn heightfield_ball_rolls_and_character_climbs_deterministically() {
        fn run() -> (Vec3, Vec3) {
            let mut alloc = EntityAllocator::new();
            let terrain = alloc.spawn();
            let ball = alloc.spawn();
            let hero = alloc.spawn();
            let mut world =
                PhysicsWorld::new(PhysicsMode::Mode3D, Vec3::new(0.0, -9.81, 0.0)).unwrap();
            let body = BodyDesc {
                body_type: BodyType::Static,
                mass: 1.0,
                friction: 0.6,
                restitution: 0.0,
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                linear_damping: 0.0,
                angular_damping: 0.0,
                gravity_scale: 1.0,
                fixed_rotation: false,
                ccd: false,
            };
            let collider = |shape| ColliderDesc {
                shape,
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            };
            let heights = (0..9)
                .flat_map(|_| (0..17).map(|c| c as f32 * 0.2))
                .collect();
            world
                .add_entity(
                    terrain,
                    "terrain".into(),
                    &TransformDesc::default(),
                    &body,
                    &collider(ColliderShape::Heightfield {
                        heights,
                        rows: 9,
                        cols: 17,
                        scale: [1.0; 3],
                    }),
                )
                .unwrap();
            world
                .add_entity(
                    ball,
                    "ball".into(),
                    &TransformDesc {
                        position: [2.0, 3.0, -1.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Dynamic,
                        ..body.clone()
                    },
                    &collider(ColliderShape::Sphere { radius: 0.25 }),
                )
                .unwrap();
            world
                .add_entity(
                    hero,
                    "hero".into(),
                    &TransformDesc {
                        position: [-3.0, 2.0, 1.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Kinematic,
                        fixed_rotation: true,
                        ..body
                    },
                    &collider(ColliderShape::Capsule {
                        radius: 0.25,
                        half_height: 0.4,
                    }),
                )
                .unwrap();
            for _ in 0..20 {
                world
                    .move_character(
                        hero,
                        Vec3::new(0.0, -0.15, 0.0),
                        CharacterMoveOptions::default(),
                    )
                    .unwrap();
            }
            let start = world.body_state(hero).unwrap().position;
            let mut grounded = false;
            for tick in 1..=120 {
                world.step(1.0 / 60.0, tick).unwrap();
                grounded |= world
                    .move_character(
                        hero,
                        Vec3::new(0.025, -0.05, 0.0),
                        CharacterMoveOptions::default(),
                    )
                    .unwrap()
                    .grounded;
            }
            let b = world.body_state(ball).unwrap().position;
            let h = world.body_state(hero).unwrap().position;
            assert!(b.x < 1.0 && b.y > 0.2, "ball: {b:?}");
            assert!(
                grounded && h.x > start.x + 1.0 && h.y > start.y + 0.2,
                "hero: {start:?} to {h:?}"
            );
            (b, h)
        }
        assert_eq!(run(), run());
    }

    fn run_2d_sim() -> (BodyState, Vec<CollisionEvent>, Option<RaycastHit>) {
        let mut alloc = EntityAllocator::new();
        let floor_id = alloc.spawn();
        let ball_id = alloc.spawn();

        let mut world = PhysicsWorld::new(PhysicsMode::Mode2D, Vec3::new(0.0, -9.81, 0.0)).unwrap();
        world
            .add_entity(
                floor_id,
                "floor".into(),
                &TransformDesc {
                    position: [0.0, 0.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: 0.4,
                    restitution: 0.8,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Plane {
                        normal: [0.0, 1.0, 0.0],
                        half_extent: 20.0,
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        world
            .add_entity(
                ball_id,
                "ball".into(),
                &TransformDesc {
                    position: [0.0, 4.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 1.0,
                    friction: 0.2,
                    restitution: 0.8,
                    linear_velocity: [1.5, 0.0, 0.0],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Circle { radius: 0.5 },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        let mut all_events = Vec::new();
        for tick in 1..=120 {
            let events = world.step(1.0 / 60.0, tick).unwrap();
            all_events.extend(events);
        }

        let state = world.body_state(ball_id).unwrap();
        let hit = world
            .raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 10.0)
            .unwrap();
        (state, all_events, hit)
    }

    fn run_3d_sim() -> (
        BodyState,
        BodyState,
        Vec<CollisionEvent>,
        Option<RaycastHit>,
    ) {
        let mut alloc = EntityAllocator::new();
        let floor_id = alloc.spawn();
        let box_a = alloc.spawn();
        let sphere_b = alloc.spawn();

        let mut world = PhysicsWorld::new(PhysicsMode::Mode3D, Vec3::new(0.0, -9.81, 0.0)).unwrap();
        world
            .add_entity(
                floor_id,
                "floor".into(),
                &TransformDesc::default(),
                &BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: 0.6,
                    restitution: 0.2,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Plane {
                        normal: [0.0, 1.0, 0.0],
                        half_extent: 50.0,
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        world
            .add_entity(
                box_a,
                "crate".into(),
                &TransformDesc {
                    position: [0.0, 2.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 2.0,
                    friction: 0.6,
                    restitution: 0.1,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.05,
                    angular_damping: 0.05,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [0.5, 0.5, 0.5],
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        world
            .add_entity(
                sphere_b,
                "sphere".into(),
                &TransformDesc {
                    position: [0.1, 4.5, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 1.0,
                    friction: 0.4,
                    restitution: 0.4,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.02,
                    angular_damping: 0.02,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Sphere { radius: 0.4 },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        let mut all_events = Vec::new();
        for tick in 1..=120 {
            let events = world.step(1.0 / 60.0, tick).unwrap();
            all_events.extend(events);
        }

        let s_box = world.body_state(box_a).unwrap();
        let s_sphere = world.body_state(sphere_b).unwrap();
        let hit = world
            .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 20.0)
            .unwrap();
        (s_box, s_sphere, all_events, hit)
    }

    #[test]
    fn box2d_is_deterministic_and_reports_collisions_and_raycasts() {
        let (state1, events1, hit1) = run_2d_sim();
        let (state2, events2, hit2) = run_2d_sim();

        assert_eq!(
            state1.position.to_array().map(f32::to_bits),
            state2.position.to_array().map(f32::to_bits)
        );
        assert_eq!(
            state1.linear_velocity.to_array().map(f32::to_bits),
            state2.linear_velocity.to_array().map(f32::to_bits)
        );
        assert_eq!(events1, events2);
        assert_eq!(hit1, hit2);

        assert!(!events1.is_empty(), "expected 2D ball-floor collisions");
        assert!(
            state1.position.y >= 0.4,
            "ball should stay above floor, got {}",
            state1.position.y
        );
        assert!(state1.position.x > 1.0, "ball should travel right");
        let hit = hit1.expect("raycast should hit floor");
        assert_eq!(hit.name, "floor");
        assert!((hit.distance - 5.0).abs() < 0.05);
    }

    #[test]
    fn jolt3d_is_deterministic_and_reports_collisions_and_raycasts() {
        let (box1, sph1, events1, hit1) = run_3d_sim();
        let (box2, sph2, events2, hit2) = run_3d_sim();

        assert_eq!(
            box1.position.to_array().map(f32::to_bits),
            box2.position.to_array().map(f32::to_bits)
        );
        assert_eq!(
            sph1.position.to_array().map(f32::to_bits),
            sph2.position.to_array().map(f32::to_bits)
        );
        assert_eq!(events1, events2);
        assert_eq!(hit1, hit2);

        assert!(!events1.is_empty(), "expected 3D collision events");
        assert!(
            box1.position.y >= 0.45 && box1.position.y <= 0.65,
            "crate should rest on floor, got {}",
            box1.position.y
        );
        assert!(hit1.is_some(), "expected 3D downward raycast hit");
    }

    #[test]
    fn runtime_spawn_and_despawn_work_in_both_2d_and_3d() {
        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let mut alloc = EntityAllocator::new();
            let id = alloc.spawn();
            let mut world = PhysicsWorld::new(mode, Vec3::new(0.0, -9.81, 0.0)).unwrap();
            let shape = match mode {
                PhysicsMode::Mode2D => ColliderShape::Circle { radius: 0.5 },
                PhysicsMode::Mode3D => ColliderShape::Sphere { radius: 0.5 },
            };
            world
                .add_entity(
                    id,
                    "temp".into(),
                    &TransformDesc {
                        position: [0.0, 2.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Dynamic,
                        mass: 1.0,
                        friction: 0.3,
                        restitution: 0.2,
                        linear_velocity: [0.0; 3],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 1.0,
                        fixed_rotation: true,
                        ccd: false,
                    },
                    &ColliderDesc {
                        shape,
                        is_sensor: false,
                        layer: 1,
                        mask: u32::MAX,
                    },
                )
                .unwrap();
            assert_eq!(world.body_count(), 1);
            world.step(1.0 / 60.0, 1).unwrap();
            assert!(world.body_state(id).is_some());
            world.remove_entity(id).unwrap();
            assert_eq!(world.body_count(), 0);
            assert!(world.body_state(id).is_none());
        }
    }

    #[test]
    fn box2d_wall_begin_contact_reports_real_horizontal_normal() {
        let mut alloc = EntityAllocator::new();
        let wall = alloc.spawn();
        let mover = alloc.spawn();
        let mut world = PhysicsWorld::new(PhysicsMode::Mode2D, Vec3::ZERO).unwrap();

        world
            .add_entity(
                wall,
                "wall".into(),
                &TransformDesc {
                    position: [1.0, 0.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: 0.3,
                    restitution: 0.0,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 0.0,
                    fixed_rotation: true,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [0.2, 2.0, 0.1],
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        // Slow velocity below hit_event_threshold (0.1) so it triggers begin-touch rather than hit-event.
        world
            .add_entity(
                mover,
                "mover".into(),
                &TransformDesc {
                    position: [0.28, 0.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 1.0,
                    friction: 0.3,
                    restitution: 0.0,
                    linear_velocity: [0.08, 0.0, 0.0],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 0.0,
                    fixed_rotation: true,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Box {
                        half_extents: [0.5, 0.5, 0.1],
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        let mut found = None;
        for tick in 1..=90 {
            for ev in world.step(1.0 / 60.0, tick).unwrap() {
                found = Some(ev);
            }
            if found.is_some() {
                break;
            }
        }
        let ev = found.expect("expected wall begin contact");
        assert!(
            ev.normal[0].abs() > 0.9 && ev.normal[1].abs() < 0.1,
            "expected horizontal wall normal, got {:?}",
            ev.normal
        );
        assert!(
            (ev.point[0] - 0.8).abs() < 0.15,
            "expected contact point near x=0.8, got {:?}",
            ev.point
        );
    }

    #[test]
    fn kinematic_initial_velocity_moves_in_both_2d_and_3d() {
        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let mut alloc = EntityAllocator::new();
            let id = alloc.spawn();
            let mut world = PhysicsWorld::new(mode, Vec3::ZERO).unwrap();
            let shape = match mode {
                PhysicsMode::Mode2D => ColliderShape::Box {
                    half_extents: [0.5, 0.5, 0.1],
                },
                PhysicsMode::Mode3D => ColliderShape::Box {
                    half_extents: [0.5, 0.5, 0.5],
                },
            };
            world
                .add_entity(
                    id,
                    "plat".into(),
                    &TransformDesc {
                        position: [10.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Kinematic,
                        mass: 1.0,
                        friction: 0.5,
                        restitution: 0.0,
                        linear_velocity: [1.0, 0.0, 0.0],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 0.0,
                        fixed_rotation: true,
                        ccd: false,
                    },
                    &ColliderDesc {
                        shape,
                        is_sensor: false,
                        layer: 1,
                        mask: u32::MAX,
                    },
                )
                .unwrap();
            for tick in 1..=5 {
                world.step(1.0 / 60.0, tick).unwrap();
            }
            let pos = world.body_state(id).unwrap().position;
            let expected_x = 10.0 + 5.0 / 60.0;
            assert!(
                (pos.x - expected_x).abs() < 1e-3,
                "mode={mode:?} expected x~{expected_x}, got {}",
                pos.x
            );
        }
    }

    #[test]
    fn sensors_fire_overlap_events_without_blocking_in_2d_and_3d() {
        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let mut alloc = EntityAllocator::new();
            let sensor = alloc.spawn();
            let ball = alloc.spawn();
            let mut world = PhysicsWorld::new(mode, Vec3::new(0.0, -9.81, 0.0)).unwrap();

            let sensor_shape = match mode {
                PhysicsMode::Mode2D => ColliderShape::Box {
                    half_extents: [2.0, 0.4, 0.1],
                },
                PhysicsMode::Mode3D => ColliderShape::Box {
                    half_extents: [2.0, 0.4, 2.0],
                },
            };
            let ball_shape = match mode {
                PhysicsMode::Mode2D => ColliderShape::Circle { radius: 0.4 },
                PhysicsMode::Mode3D => ColliderShape::Sphere { radius: 0.4 },
            };

            world
                .add_entity(
                    sensor,
                    "trigger_zone".into(),
                    &TransformDesc {
                        position: [0.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Static,
                        mass: 1.0,
                        friction: 0.5,
                        restitution: 0.0,
                        linear_velocity: [0.0; 3],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 1.0,
                        fixed_rotation: true,
                        ccd: false,
                    },
                    &ColliderDesc {
                        shape: sensor_shape,
                        is_sensor: true,
                        layer: 1,
                        mask: u32::MAX,
                    },
                )
                .unwrap();

            world
                .add_entity(
                    ball,
                    "runner".into(),
                    &TransformDesc {
                        position: [0.0, 2.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Dynamic,
                        mass: 1.0,
                        friction: 0.2,
                        restitution: 0.5,
                        linear_velocity: [0.0; 3],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 1.0,
                        fixed_rotation: false,
                        ccd: false,
                    },
                    &ColliderDesc {
                        shape: ball_shape,
                        is_sensor: false,
                        layer: 1,
                        mask: u32::MAX,
                    },
                )
                .unwrap();

            let mut saw_sensor = false;
            for tick in 1..=90 {
                for ev in world.step(1.0 / 60.0, tick).unwrap() {
                    if ev.is_sensor {
                        saw_sensor = true;
                    }
                }
            }
            assert!(saw_sensor, "mode={mode:?}: expected sensor overlap event");
            // Because the sensor does not physically block, the ball must pass straight through y < -1.0.
            let y = world.body_state(ball).unwrap().position.y;
            assert!(
                y < -1.0,
                "mode={mode:?}: ball should pass unimpeded through sensor, got y={y}"
            );
        }
    }

    #[test]
    fn distance_and_revolute_joints_constrain_bodies_in_2d_and_3d() {
        use kardyn_core::{JointDesc, JointKind};

        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let mut alloc = EntityAllocator::new();
            let anchor = alloc.spawn();
            let bob = alloc.spawn();
            let mut world = PhysicsWorld::new(mode, Vec3::new(0.0, -9.81, 0.0)).unwrap();

            let box_shape = match mode {
                PhysicsMode::Mode2D => ColliderShape::Box {
                    half_extents: [0.2, 0.2, 0.1],
                },
                PhysicsMode::Mode3D => ColliderShape::Box {
                    half_extents: [0.2, 0.2, 0.2],
                },
            };
            world
                .add_entity(
                    anchor,
                    "pivot".into(),
                    &TransformDesc {
                        position: [0.0, 5.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Static,
                        mass: 1.0,
                        friction: 0.3,
                        restitution: 0.0,
                        linear_velocity: [0.0; 3],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 1.0,
                        fixed_rotation: true,
                        ccd: false,
                    },
                    &ColliderDesc {
                        shape: box_shape.clone(),
                        is_sensor: false,
                        layer: 1,
                        mask: u32::MAX,
                    },
                )
                .unwrap();

            // Place bob horizontally offset by 2.0m so it swings like a pendulum under gravity.
            world
                .add_entity(
                    bob,
                    "bob".into(),
                    &TransformDesc {
                        position: [2.0, 5.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Dynamic,
                        mass: 1.0,
                        friction: 0.3,
                        restitution: 0.0,
                        linear_velocity: [0.0; 3],
                        angular_velocity: [0.0; 3],
                        linear_damping: 0.0,
                        angular_damping: 0.0,
                        gravity_scale: 1.0,
                        fixed_rotation: false,
                        ccd: false,
                    },
                    &ColliderDesc {
                        shape: box_shape,
                        is_sensor: false,
                        layer: 1,
                        mask: u32::MAX,
                    },
                )
                .unwrap();

            let joint = JointDesc {
                name: "pendulum".into(),
                kind: JointKind::Revolute,
                entity_a: "pivot".into(),
                entity_b: "bob".into(),
                anchor_a: [0.0, 5.0, 0.0],
                anchor_b: None,
                axis: [0.0, 0.0, 1.0],
                length: None,
                min_length: None,
                max_length: None,
                limits_deg: None,
                swing_deg: None,
                motor_speed: None,
                max_motor_torque: None,
                collide_connected: false,
            };
            world.add_joint(anchor, bob, &joint).unwrap();

            for tick in 1..=45 {
                world.step(1.0 / 60.0, tick).unwrap();
            }
            let pos = world.body_state(bob).unwrap().position;
            let dist = (pos - Vec3::new(0.0, 5.0, 0.0)).length();
            assert!(
                (dist - 2.0).abs() < 0.15,
                "mode={mode:?}: revolute pendulum must keep radius ~2.0, got dist={dist} at {pos:?}"
            );
            assert!(
                pos.y < 4.5,
                "mode={mode:?}: pendulum bob should have swung downward, got y={}",
                pos.y
            );
        }
    }

    #[test]
    fn jolt_convex_hull_collider_loads_cad_glb_and_supports_falling_sphere() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/animated-3d");
        let mut alloc = EntityAllocator::new();
        let hull_id = alloc.spawn();
        let orb_id = alloc.spawn();
        let mut world = PhysicsWorld::new(PhysicsMode::Mode3D, Vec3::new(0.0, -9.81, 0.0)).unwrap();

        world
            .add_entity_with_root(
                hull_id,
                "cad_pedestal".into(),
                &TransformDesc::default(),
                &BodyDesc {
                    body_type: BodyType::Static,
                    mass: 1.0,
                    friction: 0.6,
                    restitution: 0.2,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    fixed_rotation: true,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::ConvexHull {
                        mesh: "assets/cad_pedestal.glb".into(),
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
                Some(&root),
            )
            .unwrap();

        world
            .add_entity(
                orb_id,
                "orb".into(),
                &TransformDesc {
                    position: [0.0, 2.0, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    mass: 1.0,
                    friction: 0.4,
                    restitution: 0.1,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    linear_damping: 0.1,
                    angular_damping: 0.1,
                    gravity_scale: 1.0,
                    fixed_rotation: false,
                    ccd: false,
                },
                &ColliderDesc {
                    shape: ColliderShape::Sphere { radius: 0.3 },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        for tick in 1..=90 {
            world.step(1.0 / 60.0, tick).unwrap();
        }
        let y = world.body_state(orb_id).unwrap().position.y;
        // Pedestal top is y=0.42, sphere radius 0.3 -> sphere rests near y ~ 0.72!
        assert!(
            y > 0.55 && y < 0.95,
            "orb should rest on top of cad_pedestal.glb convex hull, got y={y}"
        );
    }

    #[test]
    fn kinematic_character_controller_slides_steps_and_ignores_sensors_in_2d_and_3d() {
        let static_body = BodyDesc {
            body_type: BodyType::Static,
            mass: 1.0,
            friction: 0.5,
            restitution: 0.0,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 1.0,
            fixed_rotation: false,
            ccd: false,
        };
        let kin_body = BodyDesc {
            body_type: BodyType::Kinematic,
            ..static_body.clone()
        };

        // 2D test: floor, step (height 0.25), sensor gate, and tall wall.
        let mut alloc2 = EntityAllocator::new();
        let floor2 = alloc2.spawn();
        let step2 = alloc2.spawn();
        let sensor2 = alloc2.spawn();
        let wall2 = alloc2.spawn();
        let player2 = alloc2.spawn();
        let mut w2 = PhysicsWorld::new(PhysicsMode::Mode2D, Vec3::new(0.0, -9.81, 0.0)).unwrap();
        w2.add_entity(
            floor2,
            "floor".into(),
            &TransformDesc {
                position: [0.0, -0.5, 0.0],
                ..Default::default()
            },
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [15.0, 0.5, 0.5],
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w2.add_entity(
            step2,
            "step".into(),
            &TransformDesc {
                position: [2.0, 0.125, 0.0],
                ..Default::default()
            },
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [1.0, 0.125, 0.5],
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w2.add_entity(
            sensor2,
            "sensor".into(),
            &TransformDesc {
                position: [0.8, 0.5, 0.0],
                ..Default::default()
            },
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [0.15, 0.5, 0.5],
                },
                is_sensor: true,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w2.add_entity(
            wall2,
            "wall".into(),
            &TransformDesc {
                position: [3.6, 1.5, 0.0],
                ..Default::default()
            },
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [0.3, 1.5, 0.5],
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w2.add_entity(
            player2,
            "player".into(),
            &TransformDesc {
                position: [0.0, 0.52, 0.0],
                ..Default::default()
            },
            &kin_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [0.3, 0.5, 0.3],
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();

        let opts = CharacterMoveOptions {
            step_height: 0.35,
            ..Default::default()
        };
        let mut hit_wall_2d = false;
        let mut climbed_2d = false;
        for _ in 0..30 {
            let res = w2
                .move_character(player2, Vec3::new(0.18, -0.15, 0.0), opts)
                .unwrap();
            if res.position.y > 0.70 && res.grounded {
                climbed_2d = true;
            }
            if res.hit_wall {
                hit_wall_2d = true;
            }
        }
        assert!(climbed_2d, "2D character must step up onto 0.25m ledge");
        assert!(
            hit_wall_2d,
            "2D character must detect and stop at tall wall"
        );
        let p2_end = w2.body_state(player2).unwrap().position;
        assert!(
            p2_end.x > 2.2 && p2_end.x < 3.1,
            "2D character should pass sensor, climb step, and stop before wall, x={}",
            p2_end.x
        );

        // 3D test: floor, diagonal wall slide, step up, and sensor pass-through.
        let mut alloc3 = EntityAllocator::new();
        let floor3 = alloc3.spawn();
        let step3 = alloc3.spawn();
        let wall3 = alloc3.spawn();
        let sensor3 = alloc3.spawn();
        let player3 = alloc3.spawn();
        let mut w3 = PhysicsWorld::new(PhysicsMode::Mode3D, Vec3::new(0.0, -9.81, 0.0)).unwrap();
        w3.add_entity(
            floor3,
            "floor".into(),
            &TransformDesc::default(),
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Plane {
                    normal: [0.0, 1.0, 0.0],
                    half_extent: 20.0,
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w3.add_entity(
            step3,
            "step".into(),
            &TransformDesc {
                position: [1.8, 0.12, 0.0],
                ..Default::default()
            },
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [0.8, 0.12, 2.0],
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w3.add_entity(
            wall3,
            "wall".into(),
            &TransformDesc {
                position: [3.2, 1.5, 0.0],
                ..Default::default()
            },
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [0.3, 1.5, 4.0],
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w3.add_entity(
            sensor3,
            "sensor".into(),
            &TransformDesc {
                position: [0.7, 0.5, 0.0],
                ..Default::default()
            },
            &static_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [0.15, 0.5, 1.0],
                },
                is_sensor: true,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();
        w3.add_entity(
            player3,
            "player".into(),
            &TransformDesc {
                position: [0.0, 0.55, 0.0],
                ..Default::default()
            },
            &kin_body,
            &ColliderDesc {
                shape: ColliderShape::Box {
                    half_extents: [0.3, 0.5, 0.3],
                },
                is_sensor: false,
                layer: 1,
                mask: u32::MAX,
            },
        )
        .unwrap();

        let mut climbed_3d = false;
        let mut slid_z_against_wall = false;
        for _ in 0..35 {
            let res = w3
                .move_character(player3, Vec3::new(0.16, -0.15, 0.12), opts)
                .unwrap();
            if res.position.y > 0.68 && res.grounded {
                climbed_3d = true;
            }
            if res.hit_wall && res.position.z > 1.0 {
                slid_z_against_wall = true;
            }
        }
        assert!(climbed_3d, "3D character must step up onto 0.24m stair");
        assert!(
            slid_z_against_wall,
            "3D character must slide smoothly along Z when hitting X wall"
        );
    }

    #[test]
    fn jolt_trimesh_collider_loads_gltf_and_supports_capsule_character_and_ball() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let mesh_path = root.join("examples/animated-3d/assets/cad_pedestal.glb");
        assert!(mesh_path.is_file(), "missing {}", mesh_path.display());

        let mut alloc = EntityAllocator::new();
        let level_id = alloc.spawn();
        let ball_id = alloc.spawn();
        let hero_id = alloc.spawn();
        let mut world = PhysicsWorld::new(PhysicsMode::Mode3D, Vec3::new(0.0, -9.81, 0.0)).unwrap();

        let static_body = BodyDesc {
            body_type: BodyType::Static,
            mass: 1.0,
            friction: 0.6,
            restitution: 0.05,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 1.0,
            fixed_rotation: false,
            ccd: false,
        };
        world
            .add_entity_with_root(
                level_id,
                "pedestal_trimesh".into(),
                &TransformDesc::default(),
                &static_body,
                &ColliderDesc {
                    shape: ColliderShape::TriMesh {
                        mesh: mesh_path.display().to_string(),
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
                None,
            )
            .expect("add trimesh collider");

        // Drop a dynamic sphere onto the trimesh and verify it rests on top.
        world
            .add_entity(
                ball_id,
                "ball".into(),
                &TransformDesc {
                    position: [0.0, 2.5, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Dynamic,
                    ..static_body.clone()
                },
                &ColliderDesc {
                    shape: ColliderShape::Sphere { radius: 0.25 },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        // Add an upright kinematic capsule above the trimesh and move it down to ground on it.
        world
            .add_entity(
                hero_id,
                "capsule_hero".into(),
                &TransformDesc {
                    position: [0.35, 2.2, 0.0],
                    ..Default::default()
                },
                &BodyDesc {
                    body_type: BodyType::Kinematic,
                    fixed_rotation: true,
                    ..static_body
                },
                &ColliderDesc {
                    shape: ColliderShape::Capsule {
                        radius: 0.25,
                        half_height: 0.4,
                    },
                    is_sensor: false,
                    layer: 1,
                    mask: u32::MAX,
                },
            )
            .unwrap();

        for tick in 1..=90 {
            world.step(1.0 / 60.0, tick).unwrap();
        }
        let y = world.body_state(ball_id).unwrap().position.y;
        assert!(
            y > 0.3 && y < 1.6,
            "ball should rest on trimesh pedestal, got y={y}"
        );

        let hit = world
            .raycast(Vec3::new(0.0, 4.0, 0.0), Vec3::NEG_Y, 10.0)
            .unwrap();
        assert!(hit.is_some(), "raycast should hit trimesh or ball");

        let mut grounded = false;
        for _ in 0..25 {
            let res = world
                .move_character(
                    hero_id,
                    Vec3::new(-0.02, -0.14, 0.0),
                    CharacterMoveOptions::default(),
                )
                .unwrap();
            if res.grounded {
                grounded = true;
            }
        }
        assert!(
            grounded,
            "capsule character should ground on trimesh surface"
        );
    }

    #[test]
    fn capsule_layers_masks_and_ccd_work_in_2d_and_3d() {
        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let mut alloc = EntityAllocator::new();
            let wall_l1 = alloc.spawn();
            let ghost_l2 = alloc.spawn();
            let bullet_l1 = alloc.spawn();
            let cap_id = alloc.spawn();
            let floor_id = alloc.spawn();

            let mut world = PhysicsWorld::new(mode, Vec3::new(0.0, -9.81, 0.0)).unwrap();
            let static_body = BodyDesc {
                body_type: BodyType::Static,
                mass: 1.0,
                friction: 0.3,
                restitution: 0.0,
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                linear_damping: 0.0,
                angular_damping: 0.0,
                gravity_scale: 1.0,
                fixed_rotation: false,
                ccd: false,
            };

            // Layer 1 thin static wall at x = 2.0 (thickness 0.1).
            world
                .add_entity(
                    wall_l1,
                    "wall_l1".into(),
                    &TransformDesc {
                        position: [2.0, 2.0, 0.0],
                        ..Default::default()
                    },
                    &static_body,
                    &ColliderDesc {
                        shape: ColliderShape::Box {
                            half_extents: [0.05, 2.0, 2.0],
                        },
                        is_sensor: false,
                        layer: 1,
                        mask: 1,
                    },
                )
                .unwrap();

            // Layer 2 projectile (mask=2) should pass straight through Layer 1 wall without colliding.
            world
                .add_entity(
                    ghost_l2,
                    "ghost_l2".into(),
                    &TransformDesc {
                        position: [0.0, 2.0, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Dynamic,
                        gravity_scale: 0.0,
                        linear_velocity: [15.0, 0.0, 0.0],
                        ccd: true,
                        ..static_body.clone()
                    },
                    &ColliderDesc {
                        shape: ColliderShape::Box {
                            half_extents: [0.15, 0.15, 0.15],
                        },
                        is_sensor: false,
                        layer: 2,
                        mask: 2,
                    },
                )
                .unwrap();

            // Layer 1 high-speed CCD projectile (mask=1, vx=120 m/s -> 2.0 m/tick) must NOT tunnel past thin wall at x=2.0.
            world
                .add_entity(
                    bullet_l1,
                    "bullet_l1".into(),
                    &TransformDesc {
                        position: [0.0, 2.8, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Dynamic,
                        gravity_scale: 0.0,
                        linear_velocity: [120.0, 0.0, 0.0],
                        ccd: true,
                        ..static_body.clone()
                    },
                    &ColliderDesc {
                        shape: ColliderShape::Box {
                            half_extents: [0.12, 0.12, 0.12],
                        },
                        is_sensor: false,
                        layer: 1,
                        mask: 1,
                    },
                )
                .unwrap();

            // Floor + upright capsule character on layer 4 (mask=4) verifying 2D & 3D capsule sweeps.
            world
                .add_entity(
                    floor_id,
                    "floor_l4".into(),
                    &TransformDesc {
                        position: [0.0, -5.0, 0.0],
                        ..Default::default()
                    },
                    &static_body,
                    &ColliderDesc {
                        shape: ColliderShape::Box {
                            half_extents: [10.0, 0.5, 4.0],
                        },
                        is_sensor: false,
                        layer: 4,
                        mask: 4,
                    },
                )
                .unwrap();
            world
                .add_entity(
                    cap_id,
                    "cap_l4".into(),
                    &TransformDesc {
                        position: [0.0, -3.5, 0.0],
                        ..Default::default()
                    },
                    &BodyDesc {
                        body_type: BodyType::Kinematic,
                        fixed_rotation: true,
                        ..static_body
                    },
                    &ColliderDesc {
                        shape: ColliderShape::Capsule {
                            radius: 0.3,
                            half_height: 0.4,
                        },
                        is_sensor: false,
                        layer: 4,
                        mask: 4,
                    },
                )
                .unwrap();

            for tick in 1..=20 {
                world.step(1.0 / 60.0, tick).unwrap();
            }

            let ghost_x = world.body_state(ghost_l2).unwrap().position.x;
            assert!(
                ghost_x > 3.5,
                "{mode:?}: layer-2 body should pass through layer-1 wall, got x={ghost_x}"
            );

            let bullet_x = world.body_state(bullet_l1).unwrap().position.x;
            assert!(
                bullet_x < 2.2,
                "{mode:?}: CCD bullet must stop at thin wall x=2.0 instead of tunneling, got x={bullet_x}"
            );

            let mut cap_grounded = false;
            for _ in 0..12 {
                let res = world
                    .move_character(
                        cap_id,
                        Vec3::new(0.05, -0.18, 0.0),
                        CharacterMoveOptions::default(),
                    )
                    .unwrap();
                if res.grounded {
                    cap_grounded = true;
                }
            }
            assert!(
                cap_grounded,
                "{mode:?}: capsule kinematic character must ground on layer-4 floor"
            );
        }
    }
}
