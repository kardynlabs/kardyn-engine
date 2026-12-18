//! Box2D v3 physics backend (`boxdd`).

use crate::{BodyState, PhysicsError, SweepHit};
use boxdd::{
    BodyDef, BodyId, BodyType as B2BodyType, Capsule, Circle, ContactId, DistanceJointDef, Filter,
    Polygon, Position as B2Position, QueryFilter, RevoluteJointDef, Rot, Segment, ShapeDef,
    ShapeId, ShapeProxy, SurfaceMaterial, WeldJointDef, World, WorldDef,
};
use glam::{Quat, Vec3};
use kardyn_core::{
    BodyDesc, BodyType, ColliderDesc, ColliderShape, CollisionEvent, EntityId, JointDesc,
    JointKind, RaycastHit, TransformDesc,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type ManifoldSample = ([f32; 2], [f32; 2]);

pub struct Physics2D {
    world: World,
    entity_to_body: HashMap<EntityId, BodyId>,
    body_to_entity: HashMap<BodyId, (EntityId, String)>,
    entity_proxies: HashMap<EntityId, ShapeProxy>,
    entity_filters: HashMap<EntityId, (u32, u32)>,
    pre_solve_manifolds: Arc<Mutex<HashMap<(ShapeId, ShapeId), ManifoldSample>>>,
}

impl Physics2D {
    pub fn new(gravity: Vec3) -> Result<Self, PhysicsError> {
        let def = WorldDef::default()
            .gravity([gravity.x, gravity.y])
            .worker_count(1)
            .hit_event_threshold(0.1);
        let mut world = World::try_new(def).map_err(|e| PhysicsError::Box2D(e.to_string()))?;
        let pre_solve_manifolds: Arc<Mutex<HashMap<(ShapeId, ShapeId), ManifoldSample>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let manifolds_cb = pre_solve_manifolds.clone();
        world.set_pre_solve_callback(move |shape_a, shape_b, manifold| {
            if let Some(pt) = manifold.points().first()
                && let Ok(mut map) = manifolds_cb.lock()
            {
                map.entry((shape_a, shape_b)).or_insert((
                    [pt.anchor_a.x, pt.anchor_a.y],
                    [manifold.normal.x, manifold.normal.y],
                ));
            }
        });
        Ok(Self {
            world,
            entity_to_body: HashMap::new(),
            body_to_entity: HashMap::new(),
            entity_proxies: HashMap::new(),
            entity_filters: HashMap::new(),
            pre_solve_manifolds,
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
            .fixed_rotation(body.fixed_rotation)
            .is_bullet(body.ccd && body.body_type == BodyType::Dynamic);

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
            ColliderShape::Capsule {
                radius,
                half_height,
            } => std::f32::consts::PI * radius * radius + 4.0 * radius * half_height,
            ColliderShape::Plane { .. } => 1.0,
            ColliderShape::Sphere { .. } => {
                return Err(PhysicsError::UnsupportedCollider(
                    "sphere is not supported in 2d mode".into(),
                ));
            }
            ColliderShape::ConvexHull { .. } => {
                return Err(PhysicsError::UnsupportedCollider(
                    "convex_hull is not supported in 2d mode".into(),
                ));
            }
            ColliderShape::Heightfield { .. } | ColliderShape::TriMesh { .. } => {
                return Err(PhysicsError::UnsupportedCollider(
                    "trimesh is not supported in 2d mode".into(),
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
            .is_sensor(collider.is_sensor)
            .filter(Filter {
                category_bits: collider.layer as u64,
                mask_bits: collider.mask as u64,
                group_index: 0,
            })
            .enable_sensor_events(true)
            .enable_contact_events(!collider.is_sensor)
            .enable_hit_events(!collider.is_sensor)
            .enable_pre_solve_events(!collider.is_sensor);

        let sweep_proxy = match &collider.shape {
            ColliderShape::Circle { radius } => {
                let c = Circle::unit(*radius);
                self.world
                    .create_circle_shape(b2_body, shape_def, c)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
                Some(ShapeProxy::from_circle(&c))
            }
            ColliderShape::Box { half_extents } => {
                let poly = Polygon::try_box(half_extents[0], half_extents[1])
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
                self.world
                    .create_polygon_shape(b2_body, shape_def, poly)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
                Some(ShapeProxy::from_polygon(&poly))
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => {
                let cap = Capsule::new([0.0, -*half_height], [0.0, *half_height], *radius);
                self.world
                    .create_capsule_shape(b2_body, shape_def, cap)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
                Some(ShapeProxy::from_capsule(&cap))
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
                None
            }
            ColliderShape::Sphere { .. }
            | ColliderShape::ConvexHull { .. }
            | ColliderShape::Heightfield { .. }
            | ColliderShape::TriMesh { .. } => unreachable!(),
        };

        self.entity_to_body.insert(id, b2_body);
        self.body_to_entity.insert(b2_body, (id, name));
        self.entity_filters
            .insert(id, (collider.layer, collider.mask));
        if let Some(proxy) = sweep_proxy {
            self.entity_proxies.insert(id, proxy);
        }
        Ok(())
    }

    pub fn add_joint(
        &mut self,
        id_a: EntityId,
        id_b: EntityId,
        joint: &JointDesc,
    ) -> Result<(), PhysicsError> {
        let body_a = *self
            .entity_to_body
            .get(&id_a)
            .ok_or(PhysicsError::UnknownEntity(id_a))?;
        let body_b = *self
            .entity_to_body
            .get(&id_b)
            .ok_or(PhysicsError::UnknownEntity(id_b))?;
        let anchor_a = [joint.anchor_a[0], joint.anchor_a[1]];
        let anchor_b_raw = joint.anchor_b.unwrap_or(joint.anchor_a);
        let anchor_b = [anchor_b_raw[0], anchor_b_raw[1]];

        match joint.kind {
            JointKind::Distance => {
                let mut def = DistanceJointDef::from_world_anchors(
                    &self.world,
                    body_a,
                    body_b,
                    anchor_a,
                    anchor_b,
                )
                .map_err(|e| PhysicsError::Box2D(e.to_string()))?
                .collide_connected(joint.collide_connected);
                if let Some(len) = joint.length {
                    def = def.rest_length(len.max(1e-3));
                }
                if joint.min_length.is_some() || joint.max_length.is_some() {
                    let lo = joint.min_length.unwrap_or(def.rest_length).max(1e-3);
                    let hi = joint.max_length.unwrap_or(def.rest_length).max(lo);
                    def = def.enable_limit(true).limits(lo, hi);
                }
                self.world
                    .create_distance_joint(def)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
            }
            JointKind::Revolute => {
                let mut def =
                    RevoluteJointDef::from_world_anchor(&self.world, body_a, body_b, anchor_a)
                        .map_err(|e| PhysicsError::Box2D(e.to_string()))?
                        .collide_connected(joint.collide_connected);
                if let Some([lo_deg, hi_deg]) = joint.limits_deg {
                    def = def
                        .enable_limit(true)
                        .limits(lo_deg.to_radians(), hi_deg.to_radians());
                }
                if let Some(speed) = joint.motor_speed {
                    def = def
                        .enable_motor(true)
                        .target_motor_speed(speed)
                        .max_motor_torque(joint.max_motor_torque.unwrap_or(50.0));
                }
                self.world
                    .create_revolute_joint(def)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
            }
            JointKind::Cone | JointKind::SwingTwist => {
                return Err(PhysicsError::Box2D(
                    "cone and swing_twist require 3D physics".into(),
                ));
            }
            JointKind::Fixed => {
                let def = WeldJointDef::from_world_anchor(&self.world, body_a, body_b, anchor_a)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?
                    .collide_connected(joint.collide_connected);
                self.world
                    .create_weld_joint(def)
                    .map_err(|e| PhysicsError::Box2D(e.to_string()))?;
            }
        }
        Ok(())
    }

    pub fn step(&mut self, dt: f32, tick: u64) -> Vec<CollisionEvent> {
        if let Ok(mut map) = self.pre_solve_manifolds.lock() {
            map.clear();
        }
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
                false,
            ) {
                out.push(ev);
            }
        }

        // Also capture begin-touch pairs that did not exceed hit threshold, strictly using real Box2D manifolds.
        for begin in &raw_events.begin {
            let Some((point, normal)) =
                self.contact_geometry_for_begin(begin.contact_id, begin.shape_a, begin.shape_b)
            else {
                continue;
            };
            if let Some(ev) =
                self.map_shape_pair(tick, begin.shape_a, begin.shape_b, point, normal, false)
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

        // Capture sensor overlap begin events without physical response.
        let sensor_events = self.world.sensor_events();
        for begin in &sensor_events.begin {
            let point = self
                .world
                .shape(begin.visitor_shape)
                .and_then(|s| self.world.body(s.body_id()))
                .map(|b| {
                    let p = b.position();
                    [p.x, p.y, 0.0]
                })
                .unwrap_or([0.0, 0.0, 0.0]);
            if let Some(ev) = self.map_shape_pair(
                tick,
                begin.sensor_shape,
                begin.visitor_shape,
                point,
                [0.0, 0.0, 0.0],
                true,
            ) {
                out.push(ev);
            }
        }

        out
    }

    fn contact_geometry_for_begin(
        &self,
        contact_id: ContactId,
        shape_a: ShapeId,
        shape_b: ShapeId,
    ) -> Option<([f32; 3], [f32; 3])> {
        if let Some(cd) = self.world.contact_data(contact_id)
            && let Some(pt) = cd.manifold.points().first()
            && let Some(body_a) = self
                .world
                .shape(cd.shape_a)
                .and_then(|s| self.world.body(s.body_id()))
        {
            let sign = if cd.shape_a == shape_a { 1.0 } else { -1.0 };
            let com = body_a.world_center_of_mass();
            let wp = [com.x + pt.anchor_a.x, com.y + pt.anchor_a.y, 0.0];
            let normal = [
                cd.manifold.normal.x * sign,
                cd.manifold.normal.y * sign,
                0.0,
            ];
            return Some((wp, normal));
        }

        if let Ok(map) = self.pre_solve_manifolds.lock() {
            if let Some(&(anchor_a, n)) = map.get(&(shape_a, shape_b))
                && let Some(body_a) = self
                    .world
                    .shape(shape_a)
                    .and_then(|s| self.world.body(s.body_id()))
            {
                let com = body_a.world_center_of_mass();
                return Some((
                    [com.x + anchor_a[0], com.y + anchor_a[1], 0.0],
                    [n[0], n[1], 0.0],
                ));
            }
            if let Some(&(anchor_a, n)) = map.get(&(shape_b, shape_a))
                && let Some(body_b) = self
                    .world
                    .shape(shape_b)
                    .and_then(|s| self.world.body(s.body_id()))
            {
                let com = body_b.world_center_of_mass();
                return Some((
                    [com.x + anchor_a[0], com.y + anchor_a[1], 0.0],
                    [-n[0], -n[1], 0.0],
                ));
            }
        }

        None
    }

    fn map_shape_pair(
        &self,
        tick: u64,
        shape_a: boxdd::ShapeId,
        shape_b: boxdd::ShapeId,
        point: [f32; 3],
        normal: [f32; 3],
        is_sensor: bool,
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
            is_sensor,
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
        self.entity_proxies.remove(&id);
        self.entity_filters.remove(&id);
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

    pub fn set_angular_velocity(
        &mut self,
        id: EntityId,
        angular_velocity: Vec3,
    ) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        body.set_angular_velocity(angular_velocity.z);
        Ok(())
    }

    pub fn apply_angular_impulse(
        &mut self,
        id: EntityId,
        impulse: Vec3,
    ) -> Result<(), PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let mut body = self
            .world
            .body_mut(body_id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        body.apply_angular_impulse(impulse.z, true);
        Ok(())
    }

    pub fn overlap_sphere(&self, center: Vec3, radius: f32) -> Vec<EntityId> {
        let probe = ShapeProxy::from_circle(&Circle::unit(radius));
        self.world
            .overlap_shape_all([center.x, center.y], &probe, QueryFilter::all())
            .into_iter()
            .filter_map(|id| {
                let shape = self.world.shape(id)?;
                self.body_to_entity
                    .get(&shape.body_id())
                    .map(|entry| entry.0)
            })
            .collect()
    }

    pub fn sight_hits(&self, origin: Vec3, delta: Vec3) -> Vec<(EntityId, f32)> {
        self.world
            .cast_ray_all([origin.x, origin.y], [delta.x, delta.y], QueryFilter::all())
            .into_iter()
            .filter_map(|hit| {
                let shape = self.world.shape(hit.shape_id)?;
                if shape.is_sensor() {
                    return None;
                }
                let &(id, _) = self.body_to_entity.get(&shape.body_id())?;
                Some((id, hit.fraction))
            })
            .collect()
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

    pub fn sweep_entity(
        &self,
        id: EntityId,
        origin: Vec3,
        delta: Vec3,
    ) -> Result<Option<SweepHit>, PhysicsError> {
        let body_id = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        let proxy = self.entity_proxies.get(&id).ok_or_else(|| {
            PhysicsError::UnsupportedCollider("entity shape cannot be swept as a character".into())
        })?;
        let qf = if let Some(&(layer, mask)) = self.entity_filters.get(&id) {
            QueryFilter {
                category_bits: layer as u64,
                mask_bits: mask as u64,
            }
        } else {
            QueryFilter::all()
        };
        let hits = self.world.cast_shape_all(
            B2Position::new(origin.x, origin.y),
            proxy,
            [delta.x, delta.y],
            qf,
        );
        let mut best: Option<SweepHit> = None;
        for h in hits {
            let Some(shape_ref) = self.world.shape(h.shape_id) else {
                continue;
            };
            if shape_ref.body_id() == body_id || shape_ref.is_sensor() {
                continue;
            }
            let cand = SweepHit {
                fraction: h.fraction.clamp(0.0, 1.0),
                normal: Vec3::new(h.normal.x, h.normal.y, 0.0).normalize_or_zero(),
                penetration_depth: 0.0,
            };
            if best.is_none_or(|b| cand.fraction < b.fraction) {
                best = Some(cand);
            }
        }
        Ok(best)
    }
}
