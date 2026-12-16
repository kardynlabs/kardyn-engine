//! Jolt Physics 5.7 backend (`oxijolt` with `cross-platform-deterministic`).

use crate::{BodyState, PhysicsError};
use glam::{Quat, Vec3};
use kardyn_core::{
    BodyDesc, BodyType, ColliderDesc, ColliderShape, CollisionEvent, EntityId, RaycastHit,
    TransformDesc,
};
use oxijolt::{
    Activation, AllowedDofs, BodyId, BodySettings, ContactEvent, EventSettings,
    PhysicsWorld as JoltWorld, Quat as JQuat, QueryFilter, RVec3 as JRVec3, RayCast, Shape,
    Vec3 as JVec3, WorldSettings,
};
use std::collections::HashMap;

pub struct Physics3D {
    world: JoltWorld,
    entity_to_body: HashMap<EntityId, BodyId>,
    body_to_entity: HashMap<BodyId, (EntityId, String)>,
}

fn to_jvec3(v: Vec3) -> JVec3 {
    JVec3::new(v.x, v.y, v.z)
}

fn to_jrvec3(v: Vec3) -> JRVec3 {
    JRVec3::new(v.x, v.y, v.z)
}

fn from_jvec3(v: JVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

fn to_jquat(q: Quat) -> JQuat {
    JQuat::from_xyzw(q.x, q.y, q.z, q.w)
}

fn from_jquat(q: JQuat) -> Quat {
    Quat::from_xyzw(q.x, q.y, q.z, q.w)
}

impl Physics3D {
    pub fn new(gravity: Vec3) -> Result<Self, PhysicsError> {
        let settings = WorldSettings::default()
            .single_threaded()
            .gravity(to_jvec3(gravity));
        let mut world =
            JoltWorld::new(settings).map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        world.set_event_settings(EventSettings::default().contacts(true));
        Ok(Self {
            world,
            entity_to_body: HashMap::new(),
            body_to_entity: HashMap::new(),
        })
    }

    pub fn add_entity(
        &mut self,
        id: EntityId,
        name: String,
        transform: &TransformDesc,
        body: &BodyDesc,
        collider: &ColliderDesc,
    ) -> Result<(), PhysicsError> {
        let shape = match &collider.shape {
            ColliderShape::Box { half_extents } => Shape::new_box(JVec3::new(
                half_extents[0],
                half_extents[1],
                half_extents[2],
            ))
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?,
            ColliderShape::Sphere { radius } => {
                Shape::new_sphere(*radius).map_err(|e| PhysicsError::Jolt3D(e.to_string()))?
            }
            ColliderShape::Plane {
                normal,
                half_extent,
            } => {
                let n = Vec3::from_array(*normal).normalize_or(Vec3::Y);
                Shape::new_plane(to_jvec3(n), 0.0, *half_extent)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?
            }
            ColliderShape::Circle { .. } => {
                return Err(PhysicsError::UnsupportedCollider(
                    "circle is not supported in 3d mode".into(),
                ));
            }
        };

        let mut settings = match body.body_type {
            BodyType::Static => BodySettings::new_static(),
            BodyType::Dynamic => BodySettings::new_dynamic()
                .mass(body.mass)
                .linear_velocity(JVec3::new(
                    body.linear_velocity[0],
                    body.linear_velocity[1],
                    body.linear_velocity[2],
                ))
                .angular_velocity(JVec3::new(
                    body.angular_velocity[0],
                    body.angular_velocity[1],
                    body.angular_velocity[2],
                ))
                .linear_damping(body.linear_damping)
                .angular_damping(body.angular_damping)
                .gravity_factor(body.gravity_scale),
            BodyType::Kinematic => BodySettings::new_kinematic()
                .linear_velocity(JVec3::new(
                    body.linear_velocity[0],
                    body.linear_velocity[1],
                    body.linear_velocity[2],
                ))
                .angular_velocity(JVec3::new(
                    body.angular_velocity[0],
                    body.angular_velocity[1],
                    body.angular_velocity[2],
                )),
        };

        settings = settings
            .position(to_jrvec3(transform.position_vec()))
            .rotation(to_jquat(transform.rotation_quat()))
            .friction(body.friction)
            .restitution(body.restitution)
            .user_data(id.to_u64());
        if body.fixed_rotation {
            settings = settings.allowed_dofs(
                AllowedDofs::TRANSLATION_X
                    | AllowedDofs::TRANSLATION_Y
                    | AllowedDofs::TRANSLATION_Z,
            );
        }

        let jolt_body = self
            .world
            .create_body(&shape, &settings)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;

        self.entity_to_body.insert(id, jolt_body);
        self.body_to_entity.insert(jolt_body, (id, name));
        Ok(())
    }

    pub fn step(&mut self, dt: f32, tick: u64) -> Result<Vec<CollisionEvent>, PhysicsError> {
        let report = self
            .world
            .step(dt)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        if !report.is_complete() {
            return Err(PhysicsError::Jolt3D(format!(
                "incomplete physics step: {report:?}"
            )));
        }
        let events = self.world.take_events();
        let mut out = Vec::new();
        for ev in events.contacts {
            if let ContactEvent::Added { manifold, .. } = ev {
                let Some((entity_a, name_a)) =
                    self.body_to_entity.get(&manifold.pair.body1).cloned()
                else {
                    continue;
                };
                let Some((entity_b, name_b)) =
                    self.body_to_entity.get(&manifold.pair.body2).cloned()
                else {
                    continue;
                };
                let point = manifold
                    .points
                    .first()
                    .map(|p| [p.point_on1.x, p.point_on1.y, p.point_on1.z])
                    .unwrap_or([0.0, 0.0, 0.0]);
                out.push(CollisionEvent {
                    tick,
                    entity_a,
                    name_a,
                    entity_b,
                    name_b,
                    point,
                    normal: [manifold.normal.x, manifold.normal.y, manifold.normal.z],
                });
            }
        }
        Ok(out)
    }

    pub fn body_state(&self, id: EntityId) -> Option<BodyState> {
        let body_id = *self.entity_to_body.get(&id)?;
        let body = self.world.body(body_id).ok()?;
        let pos = body.position();
        Some(BodyState {
            position: Vec3::new(pos.x, pos.y, pos.z),
            rotation: from_jquat(body.rotation()),
            linear_velocity: from_jvec3(body.linear_velocity()),
            angular_velocity: from_jvec3(body.angular_velocity()),
        })
    }

    pub fn remove_entity(&mut self, id: EntityId) -> Result<(), PhysicsError> {
        let Some(body_id) = self.entity_to_body.remove(&id) else {
            return Err(PhysicsError::UnknownEntity(id));
        };
        self.body_to_entity.remove(&body_id);
        self.world
            .remove_body(body_id)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        Ok(())
    }

    pub fn body_count(&self) -> usize {
        self.entity_to_body.len()
    }

    pub fn set_position(&mut self, id: EntityId, position: Vec3) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.set_position(to_jrvec3(position), Activation::Activate)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
    }

    pub fn set_rotation(&mut self, id: EntityId, rotation: Quat) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.set_rotation(to_jquat(rotation), Activation::Activate)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
    }

    pub fn set_linear_velocity(
        &mut self,
        id: EntityId,
        velocity: Vec3,
    ) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.set_linear_velocity(to_jvec3(velocity))
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
    }

    pub fn apply_impulse(&mut self, id: EntityId, impulse: Vec3) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.add_impulse(to_jvec3(impulse))
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
    }

    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
    ) -> Result<Option<RaycastHit>, PhysicsError> {
        if direction.length_squared() < 1e-8 || max_distance <= 0.0 {
            return Ok(None);
        }
        let dir = direction.normalize() * max_distance;
        let ray = RayCast::new(to_jrvec3(origin), to_jvec3(dir));
        let Some(hit) = self
            .world
            .cast_ray(&ray, &QueryFilter::default())
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?
        else {
            return Ok(None);
        };
        let Some((entity, name)) = self.body_to_entity.get(&hit.body).cloned() else {
            return Ok(None);
        };
        let pt = ray.point_at(hit.fraction);
        Ok(Some(RaycastHit {
            entity,
            name,
            point: [pt.x, pt.y, pt.z],
            normal: [hit.normal.x, hit.normal.y, hit.normal.z],
            distance: hit.distance,
        }))
    }
}
