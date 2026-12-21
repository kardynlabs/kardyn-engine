//! Jolt Physics 5.7 backend (`oxijolt` with `cross-platform-deterministic`).

use crate::{BodyState, PhysicsError, SweepHit};
use glam::{Mat4, Quat, Vec3};
use kardyn_core::{
    BodyDesc, BodyType, ColliderDesc, ColliderShape, CollisionEvent, EntityId, JointDesc,
    JointKind, RaySpan, RaycastHit, TransformDesc,
};
use oxijolt::{
    Activation, AllowedDofs, BodyId, BodySettings, CompoundChild, ContactCandidate, ContactEvent,
    ContactListener, DistanceConstraintSettings, DistanceRange, EventSettings,
    FixedConstraintSettings, HingeConstraintSettings, MotionQuality, MotorSettings, MotorState,
    PhysicsWorld as JoltWorld, Quat as JQuat, QueryFilter, RVec3 as JRVec3, RayCast, Shape,
    ShapeCast, ValidateResult, Vec3 as JVec3, WorldSettings,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

struct ContactFilter {
    ignored_pairs: Arc<RwLock<HashSet<(u64, u64)>>>,
    entity_filters: Arc<RwLock<HashMap<u64, (u32, u32)>>>,
}

impl ContactListener for ContactFilter {
    fn contact_validate(&self, contact: &ContactCandidate) -> ValidateResult {
        let a = contact.user_data[0];
        let b = contact.user_data[1];
        let key = if a <= b { (a, b) } else { (b, a) };
        if let Ok(guard) = self.ignored_pairs.read()
            && guard.contains(&key)
        {
            return ValidateResult::RejectAllContactsForThisBodyPair;
        }
        if let Ok(filters) = self.entity_filters.read()
            && let (Some(&(la, ma)), Some(&(lb, mb))) = (filters.get(&a), filters.get(&b))
            && ((la & mb) == 0 || (lb & ma) == 0)
        {
            return ValidateResult::RejectAllContactsForThisBodyPair;
        }
        ValidateResult::AcceptAllContactsForThisBodyPair
    }
}

pub struct Physics3D {
    world: JoltWorld,
    entity_to_body: HashMap<EntityId, BodyId>,
    body_to_entity: HashMap<BodyId, (EntityId, String)>,
    entity_shapes: HashMap<EntityId, Shape>,
    sensor_bodies: HashSet<BodyId>,
    sweep_ball: Option<(f32, Shape)>,
    ignored_pairs: Arc<RwLock<HashSet<(u64, u64)>>>,
    entity_filters: Arc<RwLock<HashMap<u64, (u32, u32)>>>,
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
        let ignored_pairs = Arc::new(RwLock::new(HashSet::new()));
        let entity_filters = Arc::new(RwLock::new(HashMap::new()));
        world.set_contact_listener(Some(Arc::new(ContactFilter {
            ignored_pairs: Arc::clone(&ignored_pairs),
            entity_filters: Arc::clone(&entity_filters),
        })));
        Ok(Self {
            world,
            entity_to_body: HashMap::new(),
            body_to_entity: HashMap::new(),
            entity_shapes: HashMap::new(),
            sensor_bodies: HashSet::new(),
            sweep_ball: None,
            ignored_pairs,
            entity_filters,
        })
    }

    pub fn add_entity(
        &mut self,
        id: EntityId,
        name: String,
        transform: &TransformDesc,
        body: &BodyDesc,
        collider: &ColliderDesc,
        asset_root: Option<&Path>,
    ) -> Result<(), PhysicsError> {
        let shape = match &collider.shape {
            ColliderShape::Heightfield { .. } => {
                // Meshes preserve rectangular grids and exact sample heights without heightfield compression.
                if body.body_type != BodyType::Static || collider.is_sensor {
                    return Err(PhysicsError::UnsupportedCollider(
                        "heightfield requires a static non-sensor body".into(),
                    ));
                }
                let (vertices, mut triangles) =
                    collider.shape.heightfield_geometry().ok_or_else(|| {
                        PhysicsError::UnsupportedCollider("invalid heightfield grid".into())
                    })?;
                let vertices: Vec<_> = vertices
                    .into_iter()
                    .map(|p| to_jvec3(Vec3::from_array(p) * transform.scale_vec()))
                    .collect();
                if transform.scale_vec().element_product() < 0.0 {
                    for triangle in &mut triangles {
                        triangle.swap(1, 2);
                    }
                }
                Shape::new_mesh(&vertices, &triangles)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?
                    .0
            }
            ColliderShape::Box { half_extents } => Shape::new_box(JVec3::new(
                half_extents[0],
                half_extents[1],
                half_extents[2],
            ))
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?,
            ColliderShape::Sphere { radius } => {
                Shape::new_sphere(*radius).map_err(|e| PhysicsError::Jolt3D(e.to_string()))?
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => Shape::new_capsule(*half_height, *radius)
                .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?,
            ColliderShape::Plane {
                normal,
                half_extent,
            } => {
                let n = Vec3::from_array(*normal).normalize_or(Vec3::Y);
                Shape::new_plane(to_jvec3(n), 0.0, *half_extent)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?
            }
            ColliderShape::ConvexHull { mesh } => {
                let full_path = resolve_mesh_path(mesh, asset_root);
                build_gltf_convex_hull_shape(&full_path, transform.scale_vec())?
            }
            ColliderShape::TriMesh { mesh } => {
                if body.body_type != BodyType::Static {
                    return Err(PhysicsError::UnsupportedCollider(
                        "trimesh collider requires a static body".into(),
                    ));
                }
                let full_path = resolve_mesh_path(mesh, asset_root);
                build_gltf_trimesh_shape(&full_path, transform.scale_vec())?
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
            .sensor(collider.is_sensor)
            .user_data(id.to_u64());
        if body.fixed_rotation && body.body_type != BodyType::Static {
            settings = settings.allowed_dofs(
                AllowedDofs::TRANSLATION_X
                    | AllowedDofs::TRANSLATION_Y
                    | AllowedDofs::TRANSLATION_Z,
            );
        }
        if body.ccd && body.body_type == BodyType::Dynamic && !collider.is_sensor {
            settings = settings.motion_quality(MotionQuality::LinearCast);
        }

        let jolt_body = self
            .world
            .create_body(&shape, &settings)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;

        self.entity_to_body.insert(id, jolt_body);
        self.body_to_entity.insert(jolt_body, (id, name));
        if let Ok(mut filters) = self.entity_filters.write() {
            filters.insert(id.to_u64(), (collider.layer, collider.mask));
        }
        if collider.is_sensor {
            self.sensor_bodies.insert(jolt_body);
        }
        if !matches!(
            collider.shape,
            ColliderShape::Plane { .. }
                | ColliderShape::TriMesh { .. }
                | ColliderShape::Heightfield { .. }
        ) {
            self.entity_shapes.insert(id, shape);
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

        let p1 = to_jrvec3(Vec3::from_array(joint.anchor_a));
        let p2 = to_jrvec3(Vec3::from_array(joint.anchor_b.unwrap_or(joint.anchor_a)));

        match joint.kind {
            JointKind::Distance => {
                let mut settings = DistanceConstraintSettings::new(p1, p2);
                if joint.length.is_some()
                    || joint.min_length.is_some()
                    || joint.max_length.is_some()
                {
                    let initial = (Vec3::from_array(joint.anchor_b.unwrap_or(joint.anchor_a))
                        - Vec3::from_array(joint.anchor_a))
                    .length();
                    let target = joint.length.unwrap_or(initial);
                    let min = joint.min_length.unwrap_or(target).max(0.0);
                    let max = joint.max_length.unwrap_or(target).max(min);
                    settings = settings.range(DistanceRange::Range { min, max });
                }
                self.world
                    .create_constraint(body_a, body_b, &settings)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
            }
            JointKind::Revolute => {
                let hinge_axis = Vec3::from_array(joint.axis).normalize_or(Vec3::Z);
                let ref_vec = if hinge_axis.y.abs() < 0.9 {
                    Vec3::Y
                } else {
                    Vec3::X
                };
                let normal_axis = ref_vec.cross(hinge_axis).normalize_or(Vec3::X);
                let mut settings =
                    HingeConstraintSettings::new(p1, to_jvec3(hinge_axis), to_jvec3(normal_axis));
                if let Some([lo_deg, hi_deg]) = joint.limits_deg {
                    let pi = std::f32::consts::PI;
                    let lo = lo_deg.to_radians().clamp(-pi, 0.0);
                    let hi = hi_deg.to_radians().clamp(0.0, pi);
                    settings = settings.limits(lo, hi);
                }
                if joint.motor_speed.is_some() {
                    let max_t = joint.max_motor_torque.unwrap_or(50.0).max(0.0);
                    settings =
                        settings.motor(MotorSettings::default().torque_limits(-max_t, max_t));
                }
                let cid = self
                    .world
                    .create_constraint(body_a, body_b, &settings)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
                if let Some(speed) = joint.motor_speed
                    && let Ok(mut c) = self.world.constraint_mut(cid)
                {
                    c.set_motor_state(MotorState::Velocity);
                    c.set_target_angular_velocity(speed)
                        .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
                }
            }
            JointKind::Cone => {
                let axis = Vec3::from(joint.axis).normalize_or(Vec3::Z);
                let angle = joint.swing_deg.unwrap_or([45.; 2])[0].to_radians();
                let settings = oxijolt::ConeConstraintSettings::new(p1, to_jvec3(axis), angle);
                self.world
                    .create_constraint(body_a, body_b, &settings)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
            }
            JointKind::SwingTwist => {
                let axis = Vec3::from(joint.axis).normalize_or(Vec3::Z);
                let plane = axis.any_orthonormal_vector();
                let [normal, side] = joint.swing_deg.unwrap_or([45.; 2]);
                let [lo, hi] = joint.limits_deg.unwrap_or([-30., 30.]);
                let settings =
                    oxijolt::SwingTwistConstraintSettings::new(p1, to_jvec3(axis), to_jvec3(plane))
                        .half_cone_angles(normal.to_radians(), side.to_radians())
                        .twist_limits(lo.to_radians(), hi.to_radians());
                self.world
                    .create_constraint(body_a, body_b, &settings)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
            }
            JointKind::Fixed => {
                let settings = FixedConstraintSettings::new(
                    p1,
                    JVec3::new(1.0, 0.0, 0.0),
                    JVec3::new(0.0, 1.0, 0.0),
                );
                self.world
                    .create_constraint(body_a, body_b, &settings)
                    .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
            }
        }
        if !joint.collide_connected {
            let a = id_a.to_u64();
            let b = id_b.to_u64();
            let key = if a <= b { (a, b) } else { (b, a) };
            if let Ok(mut guard) = self.ignored_pairs.write() {
                guard.insert(key);
            }
            if let Ok(mut ba) = self.world.body_mut(body_a) {
                ba.invalidate_contact_cache();
            }
            if let Ok(mut bb) = self.world.body_mut(body_b) {
                bb.invalidate_contact_cache();
            }
        }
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
            if let ContactEvent::Added {
                manifold, settings, ..
            } = ev
            {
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
                    is_sensor: settings.is_sensor(),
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
        self.entity_shapes.remove(&id);
        self.sensor_bodies.remove(&body_id);
        let raw = id.to_u64();
        if let Ok(mut guard) = self.ignored_pairs.write() {
            guard.retain(|&(a, b)| a != raw && b != raw);
        }
        if let Ok(mut filters) = self.entity_filters.write() {
            filters.remove(&raw);
        }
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
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.set_angular_velocity(to_jvec3(angular_velocity))
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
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
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.add_angular_impulse(to_jvec3(impulse))
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
    }

    pub fn apply_impulse_at_point(
        &mut self,
        id: EntityId,
        impulse: Vec3,
        point: Vec3,
    ) -> Result<(), PhysicsError> {
        if !impulse.is_finite() || !point.is_finite() {
            return Err(PhysicsError::Jolt3D("non-finite point impulse".into()));
        }
        let body = *self
            .entity_to_body
            .get(&id)
            .ok_or(PhysicsError::UnknownEntity(id))?;
        self.world
            .body_mut(body)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?
            .add_impulse_at_point(to_jvec3(impulse), to_jrvec3(point))
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
    }

    pub fn raycast_all(
        &self,
        origin: Vec3,
        direction: Vec3,
        range: f32,
        exclude: Option<EntityId>,
    ) -> Result<Vec<RaySpan>, PhysicsError> {
        let Some(unit) = direction.try_normalize() else {
            return Ok(vec![]);
        };
        let delta = unit * range;
        let end = origin + delta;
        if !origin.is_finite() || !end.is_finite() || range <= 0.0 {
            return Ok(vec![]);
        }
        let filter = exclude
            .and_then(|id| self.entity_to_body.get(&id))
            .map(|id| QueryFilter::new().exclude_body(*id))
            .unwrap_or_default();
        let cast = |from, offset| {
            self.world
                .cast_ray_all(&RayCast::new(to_jrvec3(from), to_jvec3(offset)), &filter)
                .map_err(|e| PhysicsError::Jolt3D(e.to_string()))
        };
        let entries = cast(origin, delta)?;
        if entries.is_empty() {
            return Ok(vec![]);
        }
        // Convex leaves report their first face. A ray from the other end finds
        // the far face of that same leaf, even in a compound with air gaps.
        // Fraction zero on the return cast means the segment ended inside.
        let exits: HashMap<_, _> = cast(end, -delta)?
            .into_iter()
            .filter(|h| h.fraction > 0.0)
            .map(|h| ((h.body, h.sub_shape_id), h))
            .collect();
        let mut spans = Vec::new();
        for hit in entries {
            if self.sensor_bodies.contains(&hit.body) {
                continue;
            }
            let Some((entity, name)) = self.body_to_entity.get(&hit.body) else {
                continue;
            };
            let face = |distance: f32, normal| RaycastHit {
                entity: *entity,
                name: name.clone(),
                distance,
                point: (origin + unit * distance).to_array(),
                normal: from_jvec3(normal).to_array(),
            };
            // Triangles and planes have no solid interior. Never infer thickness
            // from two unrelated triangles of a level mesh.
            let exit = exits
                .get(&(hit.body, hit.sub_shape_id))
                .filter(|_| self.entity_shapes.contains_key(entity))
                .map(|h| face(range - h.distance, h.normal))
                .filter(|h| h.distance > hit.distance);
            spans.push(RaySpan {
                entry: face(hit.distance, hit.normal),
                exit,
            });
        }
        spans.sort_by(|a, b| {
            a.entry
                .distance
                .total_cmp(&b.entry.distance)
                .then_with(|| a.entry.entity.cmp(&b.entry.entity))
        });
        Ok(spans)
    }

    pub fn overlap_sphere(&self, center: Vec3, radius: f32) -> Result<Vec<EntityId>, PhysicsError> {
        let shape = Shape::new_sphere(radius).map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        let query = oxijolt::CollideShape::new(&shape, to_jrvec3(center), JQuat::IDENTITY)
            .collide_with_back_faces(true);
        let hits = self
            .world
            .collide_shape(&query, &QueryFilter::default())
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        Ok(hits
            .into_iter()
            .filter_map(|hit| self.body_to_entity.get(&hit.body).map(|entry| entry.0))
            .collect())
    }

    pub fn sight_hits(
        &self,
        origin: Vec3,
        delta: Vec3,
    ) -> Result<Vec<(EntityId, f32)>, PhysicsError> {
        let ray = RayCast::new(to_jrvec3(origin), to_jvec3(delta));
        let hits = self
            .world
            .cast_ray_all(&ray, &QueryFilter::default())
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        Ok(hits
            .into_iter()
            .filter_map(|hit| {
                if self.sensor_bodies.contains(&hit.body) {
                    return None;
                }
                let &(id, _) = self.body_to_entity.get(&hit.body)?;
                Some((id, hit.fraction))
            })
            .collect())
    }

    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<EntityId>,
    ) -> Result<Option<RaycastHit>, PhysicsError> {
        if !origin.is_finite()
            || !direction.is_finite()
            || !max_distance.is_finite()
            || direction.length_squared() < 1e-8
            || max_distance <= 0.0
        {
            return Ok(None);
        }
        let dir = direction.normalize() * max_distance;
        let ray = RayCast::new(to_jrvec3(origin), to_jvec3(dir));
        let filter = exclude
            .and_then(|id| self.entity_to_body.get(&id))
            .map(|id| QueryFilter::new().exclude_body(*id))
            .unwrap_or_default();
        let Some(hit) = self
            .world
            .cast_ray(&ray, &filter)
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

    pub fn resize_capsule(
        &mut self,
        id: EntityId,
        radius: f32,
        previous: f32,
        next: f32,
    ) -> Result<bool, PhysicsError> {
        let state = self.body_state(id).ok_or(PhysicsError::UnknownEntity(id))?;
        let lift = next - previous;
        // The top moves twice as far as the center. Sweep before standing up.
        if lift > 0.0
            && self
                .sweep_entity(id, state.position, Vec3::Y * (lift * 2.0))?
                .is_some()
        {
            return Ok(false);
        }
        let shape =
            Shape::new_capsule(next, radius).map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        let mut body = self
            .world
            .body_mut(self.entity_to_body[&id])
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.set_shape(&shape, None, Activation::Activate)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        body.set_position(
            to_jrvec3(state.position + Vec3::Y * lift),
            Activation::Activate,
        )
        .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        self.entity_shapes.insert(id, shape);
        Ok(true)
    }

    pub fn sweep_sphere(
        &mut self,
        origin: Vec3,
        delta: Vec3,
        radius: f32,
        exclude: Option<EntityId>,
        layers: u32,
    ) -> Result<f32, PhysicsError> {
        if delta.length_squared() < 1e-12 || layers == 0 {
            return Ok(1.);
        }
        // Keep just the most recent probe, even if a script varies its radius.
        let ball = match &self.sweep_ball {
            Some((r, ball)) if *r == radius => ball,
            _ => {
                &self
                    .sweep_ball
                    .insert((
                        radius,
                        Shape::new_sphere(radius)
                            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?,
                    ))
                    .1
            }
        };
        let cast = ShapeCast::new(ball, to_jrvec3(origin), JQuat::IDENTITY, to_jvec3(delta))
            .collide_with_back_faces(true);
        let mut filter = QueryFilter::new();
        if let Some(body) = exclude.and_then(|id| self.entity_to_body.get(&id)) {
            filter = filter.exclude_body(*body);
        }
        let hits = self
            .world
            .cast_shape_all(&cast, &filter)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        let masks = self
            .entity_filters
            .read()
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        let mut fraction = 1.0_f32;
        for hit in hits {
            if self.sensor_bodies.contains(&hit.body) {
                continue;
            }
            if let Some((id, _)) = self.body_to_entity.get(&hit.body)
                && masks
                    .get(&id.to_u64())
                    .is_some_and(|(layer, _)| layer & layers == 0)
            {
                continue;
            }
            fraction = fraction.min(hit.fraction.max(0.));
        }
        Ok(fraction)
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
        let shape = self.entity_shapes.get(&id).ok_or_else(|| {
            PhysicsError::UnsupportedCollider("entity shape cannot be swept as a character".into())
        })?;
        let rot = self
            .world
            .body(body_id)
            .map(|b| b.rotation())
            .unwrap_or(JQuat::IDENTITY);
        let cast = ShapeCast::new(shape, to_jrvec3(origin), rot, to_jvec3(delta))
            .return_deepest_point(true);
        let filter = QueryFilter::new().exclude_body(body_id);
        let hits = self
            .world
            .cast_shape_all(&cast, &filter)
            .map_err(|e| PhysicsError::Jolt3D(e.to_string()))?;
        let filters = self.entity_filters.read().ok();
        let my_filter = filters.as_ref().and_then(|f| f.get(&id.to_u64()).copied());
        let mut best: Option<SweepHit> = None;
        for h in hits {
            if h.body == body_id || self.sensor_bodies.contains(&h.body) {
                continue;
            }
            if let (Some((la, ma)), Some((other_id, _))) =
                (my_filter, self.body_to_entity.get(&h.body))
                && let Some((lb, mb)) = filters
                    .as_ref()
                    .and_then(|f| f.get(&other_id.to_u64()).copied())
                && ((la & mb) == 0 || (lb & ma) == 0)
            {
                continue;
            }
            let cand = SweepHit {
                fraction: h.fraction.clamp(0.0, 1.0),
                normal: Vec3::new(h.normal.x, h.normal.y, h.normal.z).normalize_or_zero(),
                penetration_depth: h.penetration_depth.max(0.0),
            };
            let is_better = match best {
                None => true,
                Some(b) => {
                    cand.fraction < b.fraction
                        || (cand.fraction == 0.0
                            && b.fraction == 0.0
                            && cand.penetration_depth > b.penetration_depth)
                }
            };
            if is_better {
                best = Some(cand);
            }
        }
        Ok(best)
    }
}

fn is_valid_vec3_f32_accessor(acc: &gltf::Accessor<'_>, buffers: &[gltf::buffer::Data]) -> bool {
    let count = acc.count();
    if count == 0
        || acc.dimensions() != gltf::accessor::Dimensions::Vec3
        || acc.data_type() != gltf::accessor::DataType::F32
    {
        return false;
    }
    if let Some(sparse) = acc.sparse()
        && (sparse.count() == 0 || sparse.count() > count)
    {
        return false;
    }
    if let Some(view) = acc.view() {
        let Some(buf) = buffers.get(view.buffer().index()) else {
            return false;
        };
        let elem_size = acc.size();
        let stride = view.stride().unwrap_or(elem_size);
        if stride < elem_size {
            return false;
        }
        let Some(span) = (count - 1)
            .checked_mul(stride)
            .and_then(|s| s.checked_add(elem_size))
            .and_then(|s| s.checked_add(acc.offset()))
        else {
            return false;
        };
        if span > view.length() {
            return false;
        }
        let Some(buf_end) = view.offset().checked_add(view.length()) else {
            return false;
        };
        buf_end <= buf.0.len()
    } else {
        acc.sparse().is_some()
    }
}

fn resolve_mesh_path(rel: &str, asset_root: Option<&Path>) -> PathBuf {
    let p = Path::new(rel);
    if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(root) = asset_root {
        root.join(p)
    } else {
        p.to_path_buf()
    }
}

/// Build a Jolt convex hull (or compound of `UCX_*` convex hulls) from a `.gltf`/`.glb` file.
/// If any scene nodes start with `UCX_`, each `UCX_*` mesh becomes a convex child hull.
/// Otherwise, all visual mesh vertices are combined into a single convex hull.
fn build_gltf_convex_hull_shape(path: &Path, scale: Vec3) -> Result<Shape, PhysicsError> {
    let (doc, buffers, _) = gltf::import(path).map_err(|e| {
        PhysicsError::Jolt3D(format!("failed to load hull mesh {}: {e}", path.display()))
    })?;

    let mut ucx_clouds: Vec<Vec<JVec3>> = Vec::new();
    let mut fallback_cloud: Vec<JVec3> = Vec::new();

    fn collect_node(
        node: &gltf::Node<'_>,
        parent: Mat4,
        scale: Vec3,
        buffers: &[gltf::buffer::Data],
        ucx_clouds: &mut Vec<Vec<JVec3>>,
        fallback_cloud: &mut Vec<JVec3>,
    ) {
        let local = Mat4::from_cols_array_2d(&node.transform().matrix());
        let world = parent * local;
        let is_ucx = node.name().is_some_and(|n| n.starts_with("UCX_"));

        if let Some(mesh) = node.mesh() {
            let mut pts = Vec::new();
            for prim in mesh.primitives() {
                let Some(pos_acc) = prim.get(&gltf::Semantic::Positions) else {
                    continue;
                };
                if !is_valid_vec3_f32_accessor(&pos_acc, buffers) {
                    continue;
                }
                let reader = prim.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
                if let Some(iter) = reader.read_positions() {
                    for p in iter {
                        let wp = world.transform_point3(Vec3::from_array(p)) * scale;
                        if wp.is_finite() {
                            pts.push(to_jvec3(wp));
                        }
                    }
                }
            }
            if pts.len() >= 4 {
                if is_ucx {
                    ucx_clouds.push(pts);
                } else {
                    fallback_cloud.extend(pts);
                }
            }
        }

        for child in node.children() {
            collect_node(&child, world, scale, buffers, ucx_clouds, fallback_cloud);
        }
    }

    if let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) {
        for root in scene.nodes() {
            collect_node(
                &root,
                Mat4::IDENTITY,
                scale,
                &buffers,
                &mut ucx_clouds,
                &mut fallback_cloud,
            );
        }
    }

    let clouds = if !ucx_clouds.is_empty() {
        ucx_clouds
    } else {
        vec![fallback_cloud]
    };

    let mut hull_shapes = Vec::new();
    for cloud in clouds {
        if cloud.len() < 4 {
            continue;
        }
        let hull = Shape::new_convex_hull(&cloud).map_err(|e| {
            PhysicsError::Jolt3D(format!(
                "convex hull build failed for {}: {e}",
                path.display()
            ))
        })?;
        hull_shapes.push(hull);
    }

    match hull_shapes.len() {
        0 => Err(PhysicsError::Jolt3D(format!(
            "convex hull mesh '{}' contained fewer than 4 finite vertices",
            path.display()
        ))),
        1 => Ok(hull_shapes.pop().unwrap()),
        _ => {
            let children: Vec<CompoundChild<'_>> = hull_shapes
                .iter()
                .enumerate()
                .map(|(i, s)| CompoundChild {
                    shape: s,
                    position: JVec3::ZERO,
                    rotation: JQuat::IDENTITY,
                    user_data: i as u32,
                })
                .collect();
            Shape::new_compound(&children).map_err(|e| {
                PhysicsError::Jolt3D(format!(
                    "compound UCX hull build failed for {}: {e}",
                    path.display()
                ))
            })
        }
    }
}

/// Build a static Jolt triangle-mesh collider (`Shape::new_mesh`) directly from a `.gltf`/`.glb` file.
/// Uses all non-`UCX_*` triangle primitives transformed by node hierarchy and `scale`.
fn build_gltf_trimesh_shape(path: &Path, scale: Vec3) -> Result<Shape, PhysicsError> {
    let (doc, buffers, _) = gltf::import(path).map_err(|e| {
        PhysicsError::Jolt3D(format!("failed to load trimesh {}: {e}", path.display()))
    })?;

    let mut vertices: Vec<JVec3> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();

    fn collect_node(
        node: &gltf::Node<'_>,
        parent: Mat4,
        scale: Vec3,
        buffers: &[gltf::buffer::Data],
        vertices: &mut Vec<JVec3>,
        triangles: &mut Vec<[u32; 3]>,
    ) {
        let local = Mat4::from_cols_array_2d(&node.transform().matrix());
        let world = parent * local;
        let is_ucx = node.name().is_some_and(|n| n.starts_with("UCX_"));
        let scale_mat = Mat4::from_scale(scale);
        let full = scale_mat * world;
        let flip_winding = full.determinant() < 0.0;

        if !is_ucx && let Some(mesh) = node.mesh() {
            for prim in mesh.primitives() {
                if prim.mode() != gltf::mesh::Mode::Triangles {
                    continue;
                }
                let Some(pos_acc) = prim.get(&gltf::Semantic::Positions) else {
                    continue;
                };
                if !is_valid_vec3_f32_accessor(&pos_acc, buffers) {
                    continue;
                }
                let reader = prim.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
                let Some(pos_iter) = reader.read_positions() else {
                    continue;
                };
                let base = vertices.len() as u32;
                let mut local_count = 0u32;
                for p in pos_iter {
                    let wp = full.transform_point3(Vec3::from_array(p));
                    if wp.is_finite() {
                        vertices.push(to_jvec3(wp));
                    } else {
                        vertices.push(JVec3::ZERO);
                    }
                    local_count += 1;
                }
                if local_count < 3 {
                    continue;
                }
                let raw_indices: Vec<u32> = if let Some(idx_iter) = reader.read_indices() {
                    idx_iter.into_u32().collect()
                } else {
                    (0..local_count).collect()
                };
                for tri in raw_indices.as_chunks::<3>().0 {
                    if tri[0] >= local_count || tri[1] >= local_count || tri[2] >= local_count {
                        continue;
                    }
                    let (i0, i1, i2) = if flip_winding {
                        (base + tri[0], base + tri[2], base + tri[1])
                    } else {
                        (base + tri[0], base + tri[1], base + tri[2])
                    };
                    triangles.push([i0, i1, i2]);
                }
            }
        }

        for child in node.children() {
            collect_node(&child, world, scale, buffers, vertices, triangles);
        }
    }

    if let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) {
        for root in scene.nodes() {
            collect_node(
                &root,
                Mat4::IDENTITY,
                scale,
                &buffers,
                &mut vertices,
                &mut triangles,
            );
        }
    }

    if triangles.is_empty() {
        return Err(PhysicsError::Jolt3D(format!(
            "trimesh '{}' contained no valid triangles",
            path.display()
        )));
    }
    let (shape, _dropped) = Shape::new_mesh(&vertices, &triangles).map_err(|e| {
        PhysicsError::Jolt3D(format!("trimesh build failed for {}: {e}", path.display()))
    })?;
    Ok(shape)
}
