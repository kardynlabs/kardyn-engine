//! Box2D v3 physics backend (`boxdd`).

use crate::{BodyState, PhysicsError};
use boxdd::{
    BodyDef, BodyId, BodyType as B2BodyType, Circle, Polygon, QueryFilter, Rot, Segment, ShapeDef,
    SurfaceMaterial, World, WorldDef,
};
use glam::{Quat, Vec3};
use kardyn_core::{
    BodyDesc, BodyType, ColliderDesc, ColliderShape, CollisionEvent, EntityId, RaycastHit,
    TransformDesc,
};
use std::collections::HashMap;

pub struct Physics2D {
    world: World,
    entity_to_body: HashMap<EntityId, BodyId>,
    body_to_entity: HashMap<BodyId, (EntityId, String)>,
}

impl Physics2D {
    pub fn new(gravity: Vec3) -> Result<Self, PhysicsError> {
        let def = WorldDef::default()
            .gravity([gravity.x, gravity.y])
            .worker_count(1)
            .hit_event_threshold(0.1);
        let world = World::try_new(def).map_err(|e| PhysicsError::Box2D(e.to_string()))?;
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
        let btype = match body.body_type {
            BodyType::Static => B2BodyType::Static,
            BodyType::Dynamic => B2BodyType::Dynamic,
            BodyType::Kinematic => B2BodyType::Kinematic,
        };
        let angle = transform.rotation_deg[2].to_radians();
        let body_def = BodyDef::default()
            .body_type(btype)
            .name(name.clone())
            .position([transform.position[0], transform.position[1]])
            .rotation(Rot::from_radians(angle))
            .linear_velocity([body.linear_velocity[0], body.linear_velocity[1]])
            .angular_velocity(body.angular_velocity[2])
            .linear_damping(body.linear_damping)
            .angular_damping(body.angular_damping)
            .gravity_scale(body.gravity_scale)
            .fixed_rotation(body.fixed_rotation);

        let b2_body = self
            .world
            .try_create_body(body_def)
            .map_err(|e| PhysicsError::Box2D(e.to_string()))?;

        let material = SurfaceMaterial {
            friction: body.friction,
            restitution: body.restitution,
            ..Default::default()
        };

        let area = match &collider.shape {
            ColliderShape::Circle { radius } => std::f32::consts::PI * radius * radius,
            ColliderShape::Box { half_extents } => 4.0 * half_extents[0] * half_extents[1],
            ColliderShape::Plane { .. } => 1.0,
            ColliderShape::Sphere { .. } => {
                return Err(PhysicsError::UnsupportedCollider(
                    "sphere is not supported in 2d mode".into(),
                ));
            }
        };
        let density = if body.body_type == BodyType::Dynamic && area > 1e-6 {
            (body.mass / area).max(1e-4)
        } else {
            1.0
        };

        let shape_def = ShapeDef::default()
            .material(material)
            .density(density)
            .enable_contact_events(true)
            .enable_hit_events(true);

        match &collider.shape {
            ColliderShape::Circle { radius } => {
                self.world
                    .create_circle_shape(b2_body, shape_def, Circle::unit(*radius))
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
            }
            ColliderShape::Box { half_extents } => {
                let poly = Polygon::try_box(half_extents[0], half_extents[1])
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
                self.world
                    .create_polygon_shape(b2_body, shape_def, poly)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
            }
            ColliderShape::Plane {
                normal,
                half_extent,
            } => {
                let n = glam::Vec2::new(normal[0], normal[1]).normalize_or(glam::Vec2::Y);
                let tangent = glam::Vec2::new(n.y, -n.x) * *half_extent;
                let seg = Segment::new([-tangent.x, -tangent.y], [tangent.x, tangent.y]);
                self.world
                    .create_segment_shape(b2_body, shape_def, seg)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
            }
            ColliderShape::Sphere { .. } => unreachable!(),
        }

        self.entity_to_body.insert(id, b2_body);
        self.body_to_entity.insert(b2_body, (id, name));
        Ok(())
    }

    pub fn step(&mut self, dt: f32, tick: u64) -> Vec<CollisionEvent> {
        self.world.step(dt, 4);
        let raw_events = self.world.contact_events();
        let mut out = Vec::new();

        for hit in &raw_events.hit {
            if let Some(ev) = self.map_shape_pair(
                tick,
                hit.shape_a,
                hit.shape_b,
                [hit.point.x, hit.point.y, 0.0],
                [hit.normal.x, hit.normal.y, 0.0],
            ) {
                out.push(ev);
            }
        }

        // Also capture begin-touch pairs that did not exceed hit threshold, using real manifold geometry.
        for begin in &raw_events.begin {
            let (point, normal) = self.contact_geometry_for_shapes(begin.shape_a, begin.shape_b);
            if let Some(ev) = self.map_shape_pair(tick, begin.shape_a, begin.shape_b, point, normal)
            {
                let already = out.iter().any(|e| {
                    (e.entity_a == ev.entity_a && e.entity_b == ev.entity_b)
                        || (e.entity_a == ev.entity_b && e.entity_b == ev.entity_a)
                });
                if !already {
                    out.push(ev);
                }
            }
        }

        out
    }

    fn contact_geometry_for_shapes(
        &self,
        shape_a: boxdd::ShapeId,
        shape_b: boxdd::ShapeId,
    ) -> ([f32; 3], [f32; 3]) {
        if let Some(sa) = self.world.shape(shape_a) {
            for cd in sa.contact_data() {
                let forward = cd.shape_a == shape_a && cd.shape_b == shape_b;
                let reverse = cd.shape_a == shape_b && cd.shape_b == shape_a;
                if forward || reverse {
                    let sign = if forward { 1.0 } else { -1.0 };
                    let n = cd.manifold.normal;
                    let normal = [n.x * sign, n.y * sign, 0.0];
                    if let Some(pt) = cd.manifold.points().first()
                        && let Some(body_a) = self
                            .world
                            .shape(cd.shape_a)
                            .and_then(|s| self.world.body(s.body_id()))
                    {
                        let p = body_a.position();
                        let wp = [p.x + pt.anchor_a.x, p.y + pt.anchor_a.y, 0.0];
                        return (wp, normal);
                    }
                    return ([0.0, 0.0, 0.0], normal);
                }
            }
        }
        // Fallback: direction between body centers if contact already separated within the step.
        if let (Some(sa), Some(sb)) = (self.world.shape(shape_a), self.world.shape(shape_b))
            && let (Some(ba), Some(bb)) =
                (self.world.body(sa.body_id()), self.world.body(sb.body_id()))
        {
            let pa = glam::Vec2::new(ba.position().x, ba.position().y);
            let pb = glam::Vec2::new(bb.position().x, bb.position().y);
            let delta = pb - pa;
            let mid = (pa + pb) * 0.5;
            let n = delta.normalize_or(glam::Vec2::Y);
            return ([mid.x, mid.y, 0.0], [n.x, n.y, 0.0]);
        }
        ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
    }

    fn map_shape_pair(
        &self,
        tick: u64,
        shape_a: boxdd::ShapeId,
        shape_b: boxdd::ShapeId,
        point: [f32; 3],
        normal: [f32; 3],
    ) -> Option<CollisionEvent> {
        let body_a = self.world.shape(shape_a)?.body_id();
        let body_b = self.world.shape(shape_b)?.body_id();
        let (entity_a, name_a) = self.body_to_entity.get(&body_a)?.clone();
        let (entity_b, name_b) = self.body_to_entity.get(&body_b)?.clone();
        Some(CollisionEvent {
            tick,
            entity_a,
            name_a,
            entity_b,
            name_b,
            point,
            normal,
        })
    }

    pub fn body_state(&self, id: EntityId) -> Option<BodyState> {
        let body_id = *self.entity_to_body.get(&id)?;
        let body = self.world.body(body_id)?;
        let pos = body.position();
        let rot = body.rotation();
        let angle = rot.s.atan2(rot.c);
        let lin = body.linear_velocity();
        let ang = body.angular_velocity();
        Some(BodyState {
            position: Vec3::new(pos.x, pos.y, 0.0),
            rotation: Quat::from_rotation_z(angle),
            linear_velocity: Vec3::new(lin.x, lin.y, 0.0),
            angular_velocity: Vec3::new(0.0, 0.0, ang),
        })
    }

    pub fn remove_entity(&mut self, id: EntityId) -> Result<(), PhysicsError> {
        let Some(body_id) = self.entity_to_body.remove(&id) else {
            return Err(PhysicsError::UnknownEntity(id));
        };
        self.body_to_entity.remove(&body_id);
        self.world.destroy_body(body_id);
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
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let rot = body.rotation();
        body.set_transform([position.x, position.y], rot);
        body.set_awake(true);
        Ok(())
    }

    pub fn set_rotation(&mut self, id: EntityId, rotation: Quat) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let pos = body.position();
        let (_, _, angle) = rotation.to_euler(glam::EulerRot::XYZ);
        body.set_transform(pos, Rot::from_radians(angle));
        body.set_awake(true);
        Ok(())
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
            .ok_or(PhysicsError::UnknownEntity(id))?;
        body.set_linear_velocity([velocity.x, velocity.y]);
        body.set_awake(true);
        Ok(())
    }

    pub fn apply_impulse(&mut self, id: EntityId, impulse: Vec3) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        body.apply_linear_impulse_to_center([impulse.x, impulse.y], true);
        Ok(())
    }

    pub fn raycast(&self, origin: Vec3, direction: Vec3, max_distance: f32) -> Option<RaycastHit> {
        let dir2 = glam::Vec2::new(direction.x, direction.y);
        if dir2.length_squared() < 1e-8 || max_distance <= 0.0 {
            return None;
        }
        let dir_unit = dir2.normalize();
        let translation = dir_unit * max_distance;
        let hit = self.world.cast_ray_closest(
            [origin.x, origin.y],
            [translation.x, translation.y],
            QueryFilter::all(),
        )?;
        let body_id = self.world.shape(hit.shape_id)?.body_id();
        let (entity, name) = self.body_to_entity.get(&body_id)?.clone();
        Some(RaycastHit {
            entity,
            name,
            point: [hit.point.x, hit.point.y, 0.0],
            normal: [hit.normal.x, hit.normal.y, 0.0],
            distance: hit.fraction * max_distance,
        })
    }
}
