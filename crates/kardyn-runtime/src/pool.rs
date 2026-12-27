//! Scene-local fixed-capacity entity pools backed by real native spawn/despawn and reusable slots.

use super::*;
use kardyn_core::pool::{
    MAX_POOLS, MAX_TOTAL_POOL_CAPACITY, PoolAcquireSpec, PoolShape, PoolSpec, PoolStats,
    valid_pool_id,
};
use kardyn_script::pool::{Op, Reply};
use std::fmt::Write as _;

struct ResolvedTemplate {
    spec: PoolSpec,
    tags: Vec<String>,
    body_type: Option<BodyType>,
    collider: Option<ColliderDesc>,
    primitive: Option<RenderPrimitive>,
    render_size: [f32; 3],
    mesh_path: Option<String>,
    texture_path: Option<String>,
    normal_texture_path: Option<String>,
    metallic_roughness_texture_path: Option<String>,
    normal_scale: f32,
    uv_rect: [f32; 4],
    metallic: f32,
    roughness: f32,
    camera_space: bool,
    cast_shadow: bool,
    alpha_mode: Option<AlphaMode>,
    alpha_cutoff: f32,
    double_sided: bool,
}

struct PoolSlot {
    generation: u64,
    ever_used: bool,
    active: Option<EntityId>,
    recycled_record: Option<EntityRecord>,
    recycled_name_key: Option<String>,
}

struct PoolEntry {
    id: String,
    template: ResolvedTemplate,
    slots: Vec<PoolSlot>,
    free_slots: Vec<u32>,
    active_count: u32,
    peak_active: u32,
    acquires: u64,
    releases: u64,
    reused: u64,
    max_generation: u64,
}

#[derive(Clone, Copy)]
struct ActiveLease {
    pool_uid: u32,
    slot_idx: u32,
}

/// Scene-local entity pool table. Never persisted across save slots or scene transitions.
#[derive(Default)]
pub(crate) struct Pools {
    name_to_uid: BTreeMap<String, u32>,
    entries: HashMap<u32, PoolEntry>,
    active_by_id: HashMap<EntityId, ActiveLease>,
    next_uid: u32,
    total_capacity: usize,
    retired_gen_floor: u64,
}

impl Pools {
    /// Returns true if `id` is a live entity leased from any pool in the current scene.
    /// Pool entities are scene-local and ineligible for cross-scene persistence.
    #[inline]
    pub(crate) fn is_pooled(&self, id: EntityId) -> bool {
        !self.active_by_id.is_empty() && self.active_by_id.contains_key(&id)
    }

    pub(crate) fn pool_name_for(&self, id: EntityId) -> Option<&str> {
        let lease = self.active_by_id.get(&id)?;
        self.entries.get(&lease.pool_uid).map(|e| e.id.as_str())
    }

    pub(super) fn on_entity_despawned(
        &mut self,
        mut rec: EntityRecord,
        recycled_name_key: Option<String>,
    ) {
        if self.active_by_id.is_empty() {
            return;
        }
        let Some(lease) = self.active_by_id.remove(&rec.id) else {
            return;
        };
        let Some(entry) = self.entries.get_mut(&lease.pool_uid) else {
            return;
        };
        let Some(slot) = entry.slots.get_mut(lease.slot_idx as usize) else {
            return;
        };
        if slot.active != Some(rec.id) {
            return;
        }
        rec.animation = None;
        rec.machine = None;
        rec.anim_epoch = rec.anim_epoch.wrapping_add(1);
        rec.cached_bone_pose = None;
        rec.emitter_credit = 0.0;
        rec.trail_points.clear();
        if rec.trail_points.capacity() > 256 {
            rec.trail_points.shrink_to(256);
        }
        if let Some(combat) = &mut rec.combat {
            **combat = CombatState::default();
        }
        slot.active = None;
        slot.recycled_record = Some(rec);
        slot.recycled_name_key = recycled_name_key;
        entry.free_slots.push(lease.slot_idx);
        entry.active_count = entry.active_count.saturating_sub(1);
        entry.releases = entry.releases.saturating_add(1);
    }
}

fn build_slot_record(tpl: &ResolvedTemplate, name_capacity: usize) -> EntityRecord {
    let t = &tpl.spec.template;
    let transform = TransformDesc {
        position: t.position,
        rotation_deg: t.rotation_deg,
        scale: t.scale,
    };
    EntityRecord {
        source_index: None,
        combat: t.health.map(|hp| {
            Box::new(CombatState {
                health: Some(hp),
                ..Default::default()
            })
        }),
        emitter: t.emitter.clone(),
        emitter_credit: 0.0,
        trail: t.trail.clone(),
        trail_points: Vec::new(),
        id: EntityId::new(0, 0),
        name: String::with_capacity(name_capacity),
        tags: tpl.tags.clone(),
        parent: None,
        parent_bone: None,
        local_pos: transform.position_vec(),
        local_rot: transform.rotation_quat(),
        local_scale: transform.scale_vec(),
        static_pos: transform.position_vec(),
        static_rot: transform.rotation_quat(),
        scale: transform.scale_vec(),
        body_type: tpl.body_type,
        collider: tpl.collider.clone(),
        primitive: tpl.primitive,
        color: t.color,
        terrain: None,
        render_size: tpl.render_size,
        mesh_path: tpl.mesh_path.clone(),
        texture_path: tpl.texture_path.clone(),
        normal_texture_path: tpl.normal_texture_path.clone(),
        metallic_roughness_texture_path: tpl.metallic_roughness_texture_path.clone(),
        normal_scale: tpl.normal_scale,
        emissive: t.emissive,
        uv_rect: tpl.uv_rect,
        metallic: tpl.metallic,
        roughness: tpl.roughness,
        camera_space: tpl.camera_space,
        cast_shadow: tpl.cast_shadow,
        alpha_mode: tpl.alpha_mode,
        alpha_cutoff: tpl.alpha_cutoff,
        double_sided: tpl.double_sided,
        animation: None,
        machine: None,
        anim_epoch: 1,
        cached_bone_pose: None,
    }
}

fn reset_opt_string(slot: &mut Option<String>, value: Option<&str>) {
    match (slot, value) {
        (Some(existing), Some(v)) => {
            existing.clear();
            existing.push_str(v);
        }
        (dst, Some(v)) => *dst = Some(v.to_owned()),
        (dst, None) => *dst = None,
    }
}

impl SimCore {
    /// Returns true if `id` is a live pooled entity (scene-local and ineligible for persistence).
    #[inline]
    pub(crate) fn is_pooled_entity(&self, id: EntityId) -> bool {
        self.pools.is_pooled(id)
    }

    /// Incrementally remove `rec` at `idx` from indices without cloning remaining entity strings.
    pub(super) fn remove_entity_indices(
        &mut self,
        idx: usize,
        rec: &EntityRecord,
    ) -> Option<String> {
        self.id_to_idx.remove(&rec.id);
        let name_key = self.name_to_idx.remove_entry(&rec.name).map(|(k, _)| k);
        for (offset, moved) in self.entities[idx..].iter().enumerate() {
            let new_idx = idx + offset;
            self.id_to_idx.insert(moved.id, new_idx);
            if let Some(slot) = self.name_to_idx.get_mut(&moved.name) {
                *slot = new_idx;
            }
        }
        for tag in &rec.tags {
            if let Some(indices) = self.tag_index.get_mut(tag) {
                if indices.last() == Some(&idx) {
                    indices.pop();
                } else if let Ok(pos) = indices.binary_search(&idx) {
                    indices.remove(pos);
                } else if let Some(pos) = indices.iter().position(|&i| i == idx) {
                    indices.remove(pos);
                }
                if indices.is_empty() {
                    self.tag_index.remove(tag);
                }
            }
        }
        if idx < self.entities.len() {
            for indices in self.tag_index.values_mut() {
                for entry in indices.iter_mut() {
                    if *entry > idx {
                        *entry -= 1;
                    }
                }
            }
        }
        let had_children = self.has_children.get(idx).copied().unwrap_or(false);
        if self.hierarchy_order.is_empty()
            && !had_children
            && self.parent_idx.len() == self.entities.len() + 1
            && self.has_children.len() == self.entities.len() + 1
        {
            self.parent_idx.remove(idx);
            self.has_children.remove(idx);
        } else {
            self.rebuild_hierarchy();
        }
        name_key
    }

    pub(super) fn pool_request(&mut self, op: Op<'_>) -> Reply {
        match op {
            Op::Create { id, spec } => Reply::Success(self.pool_create(id, *spec)),
            Op::Acquire { pool, overrides } => Reply::Entity(self.pool_acquire(pool, overrides)),
            Op::Release { entity } => Reply::Success(self.pool_release(entity)),
            Op::ReleaseAll { pool } => Reply::Count(self.pool_release_all(pool)),
            Op::Destroy { pool } => Reply::Success(self.pool_destroy(pool)),
            Op::IsActive { entity } => Reply::Success(self.pool_is_active(entity)),
            Op::PoolOf { entity } => Reply::PoolName(self.pool_of(entity)),
            Op::Stats { pool } => Reply::Stats(self.pool_stats(pool)),
            Op::List => Reply::Names(self.pool_list()),
        }
    }

    fn resolve_pool_template(&self, spec: PoolSpec) -> Option<ResolvedTemplate> {
        let mode = self.scene.scene.mode;
        if !spec.validate(mode) {
            return None;
        }
        let t = &spec.template;
        let mesh_render = if let Some(source) = &t.mesh_source {
            let render = self
                .scene
                .entities
                .iter()
                .find(|entity| &entity.name == source)
                .and_then(|entity| entity.render.as_ref())
                .filter(|r| {
                    mode == PhysicsMode::Mode3D
                        && r.primitive == RenderPrimitive::Mesh
                        && r.mesh.is_some()
                })?;
            Some(render)
        } else {
            None
        };

        let (collider_shape, shape_prim, shape_size) = match t.resolved_shape(mode) {
            PoolShape::Box => {
                let he = t.half_extents.unwrap_or([0.5, 0.5, 0.5]);
                (
                    ColliderShape::Box { half_extents: he },
                    RenderPrimitive::Box,
                    he,
                )
            }
            PoolShape::Circle => {
                let r = t.radius.unwrap_or(0.4);
                (
                    ColliderShape::Circle { radius: r },
                    RenderPrimitive::Circle,
                    [r, r, r],
                )
            }
            PoolShape::Sphere => {
                let r = t.radius.unwrap_or(0.4);
                (
                    ColliderShape::Sphere { radius: r },
                    RenderPrimitive::Sphere,
                    [r, r, r],
                )
            }
            PoolShape::Capsule => {
                let r = t.radius.unwrap_or(0.35);
                let hh = t.half_height.unwrap_or(0.5);
                (
                    ColliderShape::Capsule {
                        radius: r,
                        half_height: hh,
                    },
                    RenderPrimitive::Capsule,
                    [r, hh, r],
                )
            }
        };

        let collider = t.body_type.map(|_| ColliderDesc {
            shape: collider_shape,
            is_sensor: t.is_sensor,
            layer: t.layer,
            mask: t.mask,
        });

        let (
            primitive,
            render_size,
            mesh_path,
            texture_path,
            normal_texture_path,
            metallic_roughness_texture_path,
            normal_scale,
            uv_rect,
            metallic,
            roughness,
            camera_space,
            cast_shadow,
            alpha_mode,
            alpha_cutoff,
            double_sided,
        ) = if let Some(r) = mesh_render {
            let cast_shadow = t
                .cast_shadow
                .unwrap_or_else(|| r.cast_shadow.unwrap_or(true))
                && !r.camera_space;
            (
                Some(RenderPrimitive::Mesh),
                r.size.unwrap_or([1.0, 1.0, 1.0]),
                r.mesh.clone(),
                r.texture.clone(),
                r.normal_texture.clone(),
                r.metallic_roughness_texture.clone(),
                r.normal_scale,
                r.atlas
                    .map(kardyn_core::SpriteAtlasDesc::uv_rect)
                    .unwrap_or([0.0, 0.0, 1.0, 1.0]),
                r.metallic,
                r.roughness,
                r.camera_space,
                cast_shadow,
                r.alpha_mode,
                r.alpha_cutoff,
                r.double_sided,
            )
        } else {
            (
                Some(shape_prim),
                shape_size,
                None,
                None,
                None,
                None,
                1.0,
                [0.0, 0.0, 1.0, 1.0],
                0.05,
                0.55,
                false,
                t.cast_shadow.unwrap_or(mode == PhysicsMode::Mode3D),
                None,
                0.5,
                false,
            )
        };

        let tags = dedup_tags(&t.tags);
        let body_type = t.body_type;
        Some(ResolvedTemplate {
            spec,
            tags,
            body_type,
            collider,
            primitive,
            render_size,
            mesh_path,
            texture_path,
            normal_texture_path,
            metallic_roughness_texture_path,
            normal_scale,
            uv_rect,
            metallic,
            roughness,
            camera_space,
            cast_shadow,
            alpha_mode,
            alpha_cutoff,
            double_sided,
        })
    }

    pub(super) fn pool_create(&mut self, id: String, spec: PoolSpec) -> bool {
        if !valid_pool_id(&id) {
            return false;
        }
        if let Some(&uid) = self.pools.name_to_uid.get(&id) {
            return self
                .pools
                .entries
                .get(&uid)
                .is_some_and(|existing| existing.template.spec == spec);
        }
        if self.pools.name_to_uid.len() >= MAX_POOLS {
            return false;
        }
        let cap_usize = spec.capacity as usize;
        if self.pools.total_capacity.saturating_add(cap_usize) > MAX_TOTAL_POOL_CAPACITY {
            return false;
        }
        let Some(resolved) = self.resolve_pool_template(spec) else {
            return false;
        };

        let capacity = resolved.spec.capacity;
        let prewarm = resolved.spec.prewarm;
        let base_gen = self.pools.retired_gen_floor;
        let name_cap = id.len() + 24;

        let mut slots = Vec::with_capacity(capacity as usize);
        for slot_idx in 0..capacity {
            let (recycled_record, recycled_name_key) = if slot_idx < prewarm {
                (
                    Some(build_slot_record(&resolved, name_cap)),
                    Some(String::with_capacity(name_cap)),
                )
            } else {
                (None, None)
            };
            slots.push(PoolSlot {
                generation: base_gen,
                ever_used: false,
                active: None,
                recycled_record,
                recycled_name_key,
            });
        }
        let free_slots: Vec<u32> = (0..capacity).rev().collect();

        let uid = self.pools.next_uid;
        self.pools.next_uid = self.pools.next_uid.wrapping_add(1);
        self.pools.total_capacity += capacity as usize;
        self.pools.name_to_uid.insert(id.clone(), uid);
        self.pools.entries.insert(
            uid,
            PoolEntry {
                id,
                template: resolved,
                slots,
                free_slots,
                active_count: 0,
                peak_active: 0,
                acquires: 0,
                releases: 0,
                reused: 0,
                max_generation: base_gen,
            },
        );
        true
    }

    pub(super) fn pool_acquire(
        &mut self,
        pool: &str,
        overrides: PoolAcquireSpec,
    ) -> Option<String> {
        if !overrides.validate() {
            return None;
        }
        let pool_uid = *self.pools.name_to_uid.get(pool)?;
        let (
            body_type,
            collider,
            effective_pos,
            effective_rot_deg,
            effective_scale,
            effective_color,
            effective_emissive,
            effective_health,
            effective_parent,
            effective_parent_bone,
            body_desc,
        ) = {
            let entry = self.pools.entries.get(&pool_uid)?;
            if entry.free_slots.is_empty() {
                return None;
            }
            let tpl = &entry.template;
            let t = &tpl.spec.template;
            let parent = match &overrides.parent {
                Some(p) => p.as_deref(),
                None => t.parent.as_deref(),
            };
            let parent_bone = match &overrides.parent_bone {
                Some(b) => b.as_deref(),
                None => {
                    if matches!(overrides.parent, Some(None)) {
                        None
                    } else {
                        t.parent_bone.as_deref()
                    }
                }
            };
            if let Some(parent_name) = parent
                && (tpl.body_type == Some(BodyType::Dynamic)
                    || !self.name_to_idx.contains_key(parent_name))
            {
                return None;
            }
            if let Some(bone) = parent_bone
                && (bone.trim().is_empty() || parent.is_none())
            {
                return None;
            }

            let pos = overrides.position.unwrap_or(t.position);
            let rot_deg = overrides.rotation_deg.unwrap_or(t.rotation_deg);
            let scale = overrides.scale.unwrap_or(t.scale);
            let lin_vel = overrides.linear_velocity.unwrap_or(t.linear_velocity);
            let ang_vel = overrides.angular_velocity.unwrap_or(t.angular_velocity);
            let color = overrides.color.unwrap_or(t.color);
            let emissive = overrides.emissive.unwrap_or(t.emissive);
            let health = overrides.health.unwrap_or(t.health);
            let body_desc = tpl.body_type.map(|bt| BodyDesc {
                body_type: bt,
                mass: t.mass,
                friction: t.friction,
                restitution: t.restitution.clamp(0.0, 2.0),
                linear_velocity: lin_vel,
                angular_velocity: ang_vel,
                linear_damping: t.linear_damping,
                angular_damping: t.angular_damping,
                gravity_scale: t.gravity_scale,
                fixed_rotation: t.fixed_rotation,
                ccd: t.ccd,
            });
            (
                tpl.body_type,
                tpl.collider.clone(),
                pos,
                rot_deg,
                scale,
                color,
                emissive,
                health,
                parent.map(str::to_owned),
                parent_bone.map(str::to_owned),
                body_desc,
            )
        };

        let entry = self.pools.entries.get_mut(&pool_uid)?;
        let slot_idx = entry.free_slots.pop()?;
        let next_gen = entry.slots[slot_idx as usize].generation.wrapping_add(1);
        let name_cap = entry.id.len() + 24;

        let mut rec = entry.slots[slot_idx as usize]
            .recycled_record
            .take()
            .unwrap_or_else(|| build_slot_record(&entry.template, name_cap));
        let mut name_key = entry.slots[slot_idx as usize]
            .recycled_name_key
            .take()
            .unwrap_or_else(|| String::with_capacity(name_cap));

        rec.name.clear();
        let _ = write!(&mut rec.name, "{}#{}v{}", entry.id, slot_idx, next_gen);

        if self.name_to_idx.contains_key(&rec.name) {
            entry.slots[slot_idx as usize].recycled_record = Some(rec);
            entry.slots[slot_idx as usize].recycled_name_key = Some(name_key);
            entry.free_slots.push(slot_idx);
            return None;
        }

        let transform = TransformDesc {
            position: effective_pos,
            rotation_deg: effective_rot_deg,
            scale: effective_scale,
        };

        let id = self.allocator.spawn();
        if let (Some(body), Some(col)) = (&body_desc, &collider)
            && self
                .physics
                .add_entity(id, rec.name.clone(), &transform, body, col)
                .is_err()
        {
            self.allocator.despawn(id);
            let entry = self.pools.entries.get_mut(&pool_uid)?;
            entry.slots[slot_idx as usize].recycled_record = Some(rec);
            entry.slots[slot_idx as usize].recycled_name_key = Some(name_key);
            entry.free_slots.push(slot_idx);
            return None;
        }

        let entry = self.pools.entries.get_mut(&pool_uid)?;
        let tpl = &entry.template;
        let t = &tpl.spec.template;

        rec.source_index = None;
        rec.id = id;
        if rec.tags != tpl.tags {
            rec.tags.clone_from(&tpl.tags);
        }
        match effective_health {
            Some(hp) => {
                if let Some(combat) = &mut rec.combat {
                    **combat = CombatState {
                        health: Some(hp),
                        ..Default::default()
                    };
                } else {
                    rec.combat = Some(Box::new(CombatState {
                        health: Some(hp),
                        ..Default::default()
                    }));
                }
            }
            None => rec.combat = None,
        }
        rec.emitter = t.emitter.clone();
        rec.emitter_credit = 0.0;
        rec.trail = t.trail.clone();
        rec.trail_points.clear();
        reset_opt_string(&mut rec.parent, effective_parent.as_deref());
        reset_opt_string(&mut rec.parent_bone, effective_parent_bone.as_deref());
        let pos_v = transform.position_vec();
        let rot_q = transform.rotation_quat();
        let scale_v = transform.scale_vec();
        rec.local_pos = pos_v;
        rec.local_rot = rot_q;
        rec.local_scale = scale_v;
        rec.static_pos = pos_v;
        rec.static_rot = rot_q;
        rec.scale = scale_v;
        rec.body_type = body_type;
        rec.collider = collider;
        rec.primitive = tpl.primitive;
        rec.color = effective_color;
        rec.render_size = tpl.render_size;
        rec.normal_scale = tpl.normal_scale;
        rec.emissive = effective_emissive;
        rec.uv_rect = tpl.uv_rect;
        rec.metallic = tpl.metallic;
        rec.roughness = tpl.roughness;
        rec.camera_space = tpl.camera_space;
        rec.cast_shadow = tpl.cast_shadow;
        rec.alpha_mode = tpl.alpha_mode;
        rec.alpha_cutoff = tpl.alpha_cutoff;
        rec.double_sided = tpl.double_sided;
        rec.animation = None;
        rec.machine = None;
        rec.anim_epoch = rec.anim_epoch.wrapping_add(1);
        rec.cached_bone_pose = None;

        name_key.clear();
        name_key.push_str(&rec.name);
        let result_name = rec.name.clone();

        let slot = &mut entry.slots[slot_idx as usize];
        let was_reused = slot.ever_used;
        slot.generation = next_gen;
        slot.ever_used = true;
        slot.active = Some(id);
        entry.max_generation = entry.max_generation.max(next_gen);
        entry.active_count += 1;
        entry.peak_active = entry.peak_active.max(entry.active_count);
        entry.acquires = entry.acquires.saturating_add(1);
        if was_reused {
            entry.reused = entry.reused.saturating_add(1);
        }

        self.pools
            .active_by_id
            .insert(id, ActiveLease { pool_uid, slot_idx });

        let idx = self.entities.len();
        self.id_to_idx.insert(id, idx);
        self.name_to_idx.insert(name_key, idx);
        for tag in &rec.tags {
            if let Some(list) = self.tag_index.get_mut(tag) {
                list.push(idx);
            } else {
                self.tag_index.insert(tag.clone(), vec![idx]);
            }
        }
        let has_parent = rec.parent.is_some();
        self.entities.push(rec);
        if has_parent {
            self.rebuild_hierarchy();
            self.sync_hierarchy_transforms();
        } else {
            self.parent_idx.push(None);
            self.has_children.push(false);
        }
        Some(result_name)
    }

    pub(super) fn pool_release(&mut self, entity: &str) -> bool {
        let Some(&idx) = self.name_to_idx.get(entity) else {
            return false;
        };
        let id = self.entities[idx].id;
        if !self.pools.is_pooled(id) {
            return false;
        }
        self.despawn_by_name(entity)
    }

    pub(super) fn pool_release_all(&mut self, pool: &str) -> u32 {
        let Some(&pool_uid) = self.pools.name_to_uid.get(pool) else {
            return 0;
        };
        let active_ids: Vec<EntityId> = match self.pools.entries.get(&pool_uid) {
            Some(entry) if entry.active_count > 0 => {
                entry.slots.iter().filter_map(|s| s.active).collect()
            }
            _ => return 0,
        };
        let mut released = 0u32;
        let mut name_buf = String::new();
        for id in active_ids {
            if let Some(&idx) = self.id_to_idx.get(&id) {
                name_buf.clear();
                name_buf.push_str(&self.entities[idx].name);
                if self.despawn_by_name(&name_buf) {
                    released += 1;
                }
            }
        }
        if let Some(entry) = self.pools.entries.get_mut(&pool_uid)
            && entry.active_count == 0
        {
            entry.free_slots.clear();
            entry.free_slots.extend((0..entry.slots.len() as u32).rev());
        }
        released
    }

    pub(super) fn pool_destroy(&mut self, pool: &str) -> bool {
        let Some(&pool_uid) = self.pools.name_to_uid.get(pool) else {
            return false;
        };
        self.pool_release_all(pool);
        self.pools.name_to_uid.remove(pool);
        if let Some(entry) = self.pools.entries.remove(&pool_uid) {
            self.pools.total_capacity = self.pools.total_capacity.saturating_sub(entry.slots.len());
            self.pools.retired_gen_floor = self.pools.retired_gen_floor.max(entry.max_generation);
        }
        true
    }

    pub(super) fn pool_is_active(&self, entity: &str) -> bool {
        self.name_to_idx
            .get(entity)
            .is_some_and(|&idx| self.pools.is_pooled(self.entities[idx].id))
    }

    pub(super) fn pool_of(&self, entity: &str) -> Option<String> {
        let &idx = self.name_to_idx.get(entity)?;
        self.pools
            .pool_name_for(self.entities[idx].id)
            .map(str::to_owned)
    }

    pub(super) fn pool_stats(&self, pool: &str) -> Option<PoolStats> {
        let &uid = self.pools.name_to_uid.get(pool)?;
        let entry = self.pools.entries.get(&uid)?;
        let capacity = entry.slots.len() as u32;
        Some(PoolStats {
            capacity,
            active: entry.active_count,
            available: capacity.saturating_sub(entry.active_count),
            peak_active: entry.peak_active,
            acquires: entry.acquires,
            releases: entry.releases,
            reused: entry.reused,
        })
    }

    pub(super) fn pool_list(&self) -> Vec<String> {
        self.pools.name_to_uid.keys().cloned().collect()
    }
}

impl Simulation {
    /// Returns true when `id` belongs to a live entity leased from a scene-local pool.
    /// Pooled entities are scene-local and ineligible for cross-scene persistence.
    pub fn is_pooled_entity(&self, id: EntityId) -> bool {
        self.core.borrow().is_pooled_entity(id)
    }

    pub fn create_pool(&mut self, id: impl Into<String>, spec: PoolSpec) -> bool {
        self.core.borrow_mut().pool_create(id.into(), spec)
    }

    pub fn acquire_pooled(&mut self, pool: &str, overrides: PoolAcquireSpec) -> Option<String> {
        self.core.borrow_mut().pool_acquire(pool, overrides)
    }

    pub fn release_pooled(&mut self, entity: &str) -> bool {
        self.core.borrow_mut().pool_release(entity)
    }

    pub fn release_all_pooled(&mut self, pool: &str) -> u32 {
        self.core.borrow_mut().pool_release_all(pool)
    }

    pub fn destroy_pool(&mut self, pool: &str) -> bool {
        self.core.borrow_mut().pool_destroy(pool)
    }

    pub fn pool_stats(&self, pool: &str) -> Option<PoolStats> {
        self.core.borrow().pool_stats(pool)
    }

    pub fn pool_of(&self, entity: &str) -> Option<String> {
        self.core.borrow().pool_of(entity)
    }

    pub fn list_pools(&self) -> Vec<String> {
        self.core.borrow().pool_list()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::pool::PoolTemplate;

    fn write_scene(dir: &Path, name: &str, mode: &str, extra_toml: &str, script: &str) -> PathBuf {
        let scene_path = dir.join("scene.toml");
        std::fs::write(
            &scene_path,
            format!(
                "[scene]\nname = \"{name}\"\nmode = \"{mode}\"\ngravity = [0.0, -9.81, 0.0]\nseed = 7\n[[scripts]]\npath = \"main.ts\"\n{extra_toml}\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("main.ts"), script).unwrap();
        scene_path
    }

    #[test]
    fn deterministic_2d_pool_lifecycle_collisions_reuse_and_template_reset() {
        let dir = tempfile::tempdir().unwrap();
        let scene = write_scene(
            dir.path(),
            "pool-2d",
            "2d",
            r#"
[[entities]]
name = "wall"
transform = { position = [3.0, 0.0, 0.0] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [0.5, 4.0, 0.5] }
"#,
            r#"
let firstShot: string | null = null;
let secondShot: string | null = null;
let hits = 0;

export function onInit(w: any): void {
  const ok = w.pools.create("shots", {
    capacity: 2,
    prewarm: 2,
    template: {
      tags: ["shot", "shot"],
      position: [0, 0, 0],
      bodyType: "dynamic",
      shape: "circle",
      radius: 0.25,
      gravityScale: 0,
      ccd: true,
      color: [1, 0.5, 0.1, 1],
      emissive: [0.2, 0.1, 0],
      health: 5,
      trail: { width: 0.1, lifetime: 0.5 },
    },
  });
  w.assert(ok, "create 2d pool");
  // Idempotent create with same spec preserves pool; conflicting spec fails.
  w.assert(w.pools.create("shots", {
    capacity: 2,
    prewarm: 2,
    template: {
      tags: ["shot", "shot"],
      position: [0, 0, 0],
      bodyType: "dynamic",
      shape: "circle",
      radius: 0.25,
      gravityScale: 0,
      ccd: true,
      color: [1, 0.5, 0.1, 1],
      emissive: [0.2, 0.1, 0],
      health: 5,
      trail: { width: 0.1, lifetime: 0.5 },
    },
  }), "idempotent create");
  w.assert(!w.pools.create("shots", { capacity: 3, template: {} }), "conflicting create rejected");
  w.assert(w.findByTag("shot").length === 0, "prewarm must not spawn live entities");
  w.assert(w.listEntities().length === 1, "only wall is live before acquire");

  firstShot = w.pools.acquire("shots", {
    position: [0, 0, 0],
    linearVelocity: [18, 0, 0],
    color: [0.1, 0.9, 0.2, 1],
  });
  w.assert(firstShot === "shots#0v1", "first slot handle");
  w.assert(w.pools.isActive(firstShot), "active after acquire");
  w.assert(w.pools.poolOf(firstShot) === "shots", "poolOf matches");
  w.assert(w.damage(firstShot, 3) === 3, "damage pooled entity");
  w.assert(w.combatState(firstShot).health === 2, "damaged health");
  w.assert(w.components.set(firstShot, "tag", "dirty"), "set component on pooled entity");
}

export function onCollision(w: any, ev: any): void {
  const shot = w.pools.poolOf(ev.entityA) === "shots" ? ev.entityA
    : (w.pools.poolOf(ev.entityB) === "shots" ? ev.entityB : null);
  if (shot) {
    hits += 1;
    w.assert(w.pools.release(shot), "release on hit");
    // Repeated release in same collision must fail cleanly.
    w.assert(!w.pools.release(shot), "repeated release rejected");
    w.assert(!w.pools.isActive(shot), "inactive after release");
    w.assert(w.getEntity(shot) === null, "despawned from world");
  }
}

export function onFixedUpdate(w: any): void {
  if (w.tick === 20) {
    w.assert(hits === 1, "expected 1 wall hit before tick 20");
    // Reuse slot 0 without overrides: every property must reset to template.
    secondShot = w.pools.acquire("shots");
    w.assert(secondShot === "shots#0v2", "slot 0 reused with incremented generation");
    // Stale release of generation 1 must fail and leave generation 2 alive.
    w.assert(!w.pools.release(firstShot), "stale release rejected");
    w.assert(w.pools.isActive(secondShot), "new occupant stays active");
    const ent = w.getEntity(secondShot);
    w.assert(ent !== null, "new occupant is live");
    w.assert(Math.abs(ent.position.x) < 1e-4 && Math.abs(ent.position.y) < 1e-4, "position reset");
    w.assert(Math.abs(ent.linearVelocity.x) < 1e-4, "velocity reset");
    w.assert(ent.tags.length === 1 && ent.tags[0] === "shot", "tags deduped and reset");
    w.assert(w.combatState(secondShot).health === 5, "health reset to template");
    w.assert(w.components.get(secondShot, "tag") === null, "components cleared across reuse");
    const st = w.pools.stats("shots");
    w.assert(st.capacity === 2 && st.active === 1 && st.available === 1, "counts");
    w.assert(st.acquires === 2 && st.releases === 1 && st.reused === 1, "reuse stats");
  }
}
"#,
        );

        let (snap, collisions, report) =
            Simulation::verify_determinism(&scene, 30, None, true).unwrap();
        assert!(
            report.deterministic,
            "2D pool diff: {:?}",
            report.first_diff
        );
        assert!(collisions >= 1, "expected real Box2D collision");
        let shot = snap
            .entities
            .iter()
            .find(|e| e.name == "shots#0v2")
            .expect("reused shot live in snapshot");
        assert_eq!(shot.color, [1.0, 0.5, 0.1, 1.0]);
        assert_eq!(shot.emissive, [0.2, 0.1, 0.0]);
        assert!(snap.trails.is_empty(), "old trail points cleared on reset");
    }

    #[test]
    fn deterministic_3d_pool_physics_mesh_source_parenting_and_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let gltf_src =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/gltf-3d/assets/crystal.glb");
        let glb_dst = dir.path().join("crystal.glb");
        std::fs::copy(&gltf_src, &glb_dst).unwrap();

        let scene = write_scene(
            dir.path(),
            "pool-3d",
            "3d",
            r#"
[[entities]]
name = "floor"
transform = { position = [0.0, 0.0, 0.0] }
body = { body_type = "static" }
collider = { shape = "plane", normal = [0.0, 1.0, 0.0], half_extent = 10.0 }

[[entities]]
name = "anchor"
transform = { position = [2.0, 1.0, -1.0] }

[[entities]]
name = "crate_tpl"
render = { hidden = true, primitive = "mesh", mesh = "crystal.glb", size = [0.5, 0.5, 0.5], metallic = 0.4, roughness = 0.3 }
"#,
            r#"
let crates: string[] = [];
let badge: string | null = null;

export function onInit(w: any): void {
  w.assert(w.pools.create("crates", {
    capacity: 2,
    template: {
      meshSource: "crate_tpl",
      tags: ["crate"],
      bodyType: "dynamic",
      shape: "box",
      halfExtents: [0.25, 0.25, 0.25],
      mass: 2.0,
      color: [0.8, 0.6, 0.4, 1],
    },
  }), "create 3d mesh pool");

  w.assert(w.pools.create("badges", {
    capacity: 1,
    template: {
      shape: "sphere",
      radius: 0.2,
      parent: "anchor",
      position: [0, 1, 0],
    },
  }), "create 3d parented visual pool");

  const a = w.pools.acquire("crates", { position: [0, 3, 0] });
  const b = w.pools.acquire("crates", { position: [1, 4, 0] });
  const overflow = w.pools.acquire("crates", { position: [2, 5, 0] });
  w.assert(a === "crates#0v1" && b === "crates#1v1", "acquired two");
  w.assert(overflow === null, "capacity limit enforced");
  crates = [a, b];

  badge = w.pools.acquire("badges");
  w.assert(badge === "badges#0v1", "parented visual acquired");
  const be = w.getEntity(badge);
  w.assert(Math.abs(be.position.x - 2) < 1e-4 && Math.abs(be.position.y - 2) < 1e-4, "inherited parent transform");
}

export function onFixedUpdate(w: any): void {
  if (w.tick === 15) {
    // Releasing via releaseAll frees both slots and removes physics bodies cleanly.
    const released = w.pools.releaseAll("crates");
    w.assert(released === 2, "released all active crates");
    w.assert(w.pools.releaseAll("crates") === 0, "second releaseAll is zero");
    // Re-acquiring starts back at slot 0 with incremented generation.
    const c = w.pools.acquire("crates", { position: [-1, 2, 0] });
    w.assert(c === "crates#0v2", "reused slot 0");
    w.assert(!w.pools.release(crates[0]), "stale gen1 rejected");
    w.assert(w.pools.stats("crates").peakActive === 2, "peak tracked");
    w.assert(w.pools.stats("crates").reused === 1, "reuse tracked");
  }
  if (w.tick === 20) {
    // Acquire parented entity with parent: null override detaches from template parent.
    w.assert(w.pools.release(badge), "release badge");
    const freeBadge = w.pools.acquire("badges", { parent: null, position: [5, 0, 0] });
    w.assert(freeBadge === "badges#0v2", "badge reused");
    const e = w.getEntity(freeBadge);
    w.assert(Math.abs(e.position.x - 5) < 1e-4 && Math.abs(e.position.y) < 1e-4, "override detached parent");
  }
}
"#,
        );

        let (snap, _, report) = Simulation::verify_determinism(&scene, 40, None, true).unwrap();
        assert!(
            report.deterministic,
            "3D pool diff: {:?}",
            report.first_diff
        );
        let c = snap
            .entities
            .iter()
            .find(|e| e.name == "crates#0v2")
            .expect("reused 3D crate live");
        assert_eq!(c.primitive, Some(RenderPrimitive::Mesh));
        assert_eq!(c.mesh_path.as_deref(), Some("crystal.glb"));
        assert_eq!(c.render_size, [0.5, 0.5, 0.5]);
        assert!(c.position[1] < 2.0, "3D crate fell under real Jolt gravity");
    }

    #[test]
    fn slot_reuse_clears_abilities_effects_animation_and_enforces_total_budget() {
        let dir = tempfile::tempdir().unwrap();
        let scene = write_scene(
            dir.path(),
            "pool-reset-deep",
            "3d",
            "",
            r#"
export function onInit(w: any): void {
  w.assert(w.pools.create("drones", {
    capacity: 1,
    prewarm: 1,
    template: {
      tags: ["drone"],
      bodyType: "kinematic",
      shape: "capsule",
      radius: 0.3,
      halfHeight: 0.4,
      isSensor: true,
      health: 10,
      emitter: { rate: 10, lifetime: 0.5, enabled: true },
    },
  }), "create drones");

  const first = w.pools.acquire("drones", { position: [3, 2, -1], health: 4 });
  w.assert(first === "drones#0v1", "first drone");
  w.assert(w.abilities.define(first, "zap", { cooldownTicks: 5, damage: 1 }), "define ability");
  w.assert(w.abilities.apply(first, { id: "shield", durationTicks: 10, modifiers: { meleeArmor: 3 } }), "apply effect");
  w.assert(w.abilities.modifier(first, "meleeArmor") === 3, "modifier active");
  w.assert(w.setAnimation(first, { clip: "hover", playing: true, speed: 2 }), "set animation");
  w.assert(w.setEmitter(first, null), "disable emitter on lease 1");
  w.assert(w.pools.release(first), "release lease 1");

  const second = w.pools.acquire("drones");
  w.assert(second === "drones#0v2", "second drone");
  w.assert(w.combatState(second).health === 10, "template health restored");
  w.assert(w.abilities.cooldown(second, "zap") === null, "learned ability cleared");
  w.assert(w.abilities.status(second, "shield") === null, "status effect cleared");
  w.assert(w.abilities.modifier(second, "meleeArmor") === 0, "modifier cleared");
  const ent = w.getEntity(second);
  w.assert(ent.position.x === 0 && ent.position.y === 0 && ent.position.z === 0, "position reset");
}
"#,
        );

        let mut sim = Simulation::from_scene_file_with_options(&scene, true, None).unwrap();
        sim.step_ticks(10).unwrap();
        let snap = sim.snapshot();
        let drone = snap
            .entities
            .iter()
            .find(|e| e.name == "drones#0v2")
            .unwrap();
        assert!(drone.animation.is_none(), "animation reset on reuse");
        assert!(
            !snap.particles.is_empty(),
            "template emitter restored after lease 1 disabled it"
        );

        // Enforce scene-wide total capacity budget (8192) and free budget on destroy.
        assert!(sim.create_pool(
            "big1",
            PoolSpec {
                capacity: 4096,
                prewarm: 0,
                template: PoolTemplate::default(),
            }
        ));
        assert!(sim.create_pool(
            "big2",
            PoolSpec {
                capacity: 4095,
                prewarm: 0,
                template: PoolTemplate::default(),
            }
        ));
        assert!(!sim.create_pool(
            "overflow",
            PoolSpec {
                capacity: 1,
                prewarm: 0,
                template: PoolTemplate::default(),
            }
        ));
        assert!(sim.destroy_pool("big2"));
        assert!(sim.create_pool(
            "fits_now",
            PoolSpec {
                capacity: 10,
                prewarm: 0,
                template: PoolTemplate::default(),
            }
        ));
    }

    #[test]
    fn cleanup_direct_despawn_destroy_and_cross_destroy_stale_protection() {
        let dir = tempfile::tempdir().unwrap();
        let scene = write_scene(
            dir.path(),
            "pool-cleanup",
            "2d",
            "[[entities]]\nname = \"player\"\n",
            "export function onInit() {}",
        );
        let mut sim = Simulation::from_scene_file_with_options(&scene, true, None).unwrap();

        let spec = PoolSpec {
            capacity: 2,
            prewarm: 1,
            template: PoolTemplate {
                body_type: Some(BodyType::Dynamic),
                shape: Some(PoolShape::Circle),
                radius: Some(0.3),
                tags: vec!["orb".into()],
                ..Default::default()
            },
        };
        assert!(sim.create_pool("orbs", spec.clone()));
        assert_eq!(sim.core.borrow().physics.body_count(), 0);

        let a = sim
            .acquire_pooled("orbs", PoolAcquireSpec::default())
            .unwrap();
        let b = sim
            .acquire_pooled("orbs", PoolAcquireSpec::default())
            .unwrap();
        assert_eq!(sim.core.borrow().physics.body_count(), 2);

        // Non-pooled entities cannot be released via pool API.
        assert!(!sim.release_pooled("player"));
        assert!(sim.core.borrow().get_entity("player").is_some());

        // Direct despawnEntity still frees the pool slot cleanly and prevents double-release.
        assert!(sim.despawn_entity(&a));
        assert!(!sim.release_pooled(&a));
        assert_eq!(sim.core.borrow().physics.body_count(), 1);
        let st = sim.pool_stats("orbs").unwrap();
        assert_eq!((st.active, st.available, st.releases), (1, 1, 1));

        // Destroy removes remaining active entities, physics bodies, and pool entry.
        assert!(sim.destroy_pool("orbs"));
        assert!(!sim.destroy_pool("orbs"));
        assert_eq!(sim.core.borrow().physics.body_count(), 0);
        assert!(sim.pool_stats("orbs").is_none());
        assert!(sim.list_pools().is_empty());
        assert!(!sim.release_pooled(&b));

        // Recreating the same pool name issues generations strictly above prior leases,
        // so stale names from before destroy cannot release new occupants.
        assert!(sim.create_pool("orbs", spec));
        let fresh = sim
            .acquire_pooled("orbs", PoolAcquireSpec::default())
            .unwrap();
        assert_ne!(fresh, a);
        assert_ne!(fresh, b);
        assert!(!sim.release_pooled(&a));
        assert!(!sim.release_pooled(&b));
        assert!(sim.pool_of(&fresh).as_deref() == Some("orbs"));
    }

    #[test]
    fn pooled_entities_are_scene_local_ineligible_for_persistence_and_checked_by_entity_id() {
        let dir = tempfile::tempdir().unwrap();
        let scene_a = dir.path().join("a.toml");
        let scene_b = dir.path().join("b.toml");
        std::fs::write(
            &scene_a,
            r#"
[scene]
name = "a"
mode = "2d"
scenes = ["b.toml"]
[[entities]]
name = "hero"
"#,
        )
        .unwrap();
        std::fs::write(
            &scene_b,
            r#"
[scene]
name = "b"
mode = "2d"
[[entities]]
name = "marker"
"#,
        )
        .unwrap();

        let mut sim = Simulation::from_scene_file_with_options(&scene_a, true, None).unwrap();
        let hero_id = sim
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "hero")
            .unwrap()
            .id;
        assert!(!sim.is_pooled_entity(hero_id));
        assert!(sim.set_persistent("hero", true));

        assert!(sim.create_pool(
            "bolts",
            PoolSpec {
                capacity: 2,
                prewarm: 0,
                template: PoolTemplate {
                    body_type: Some(BodyType::Kinematic),
                    ..Default::default()
                },
            },
        ));
        let bolt = sim
            .acquire_pooled("bolts", PoolAcquireSpec::default())
            .unwrap();
        let bolt_id = sim
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == bolt)
            .unwrap()
            .id;

        // Live pooled entity reports true by EntityId and is rejected by set_persistent.
        assert!(sim.is_pooled_entity(bolt_id));
        assert!(!sim.set_persistent(&bolt, true));

        // Releasing clears EntityId membership; recycling that slot in EntityAllocator
        // for a regular spawnEntity must NOT inherit pooled status.
        assert!(sim.release_pooled(&bolt));
        assert!(!sim.is_pooled_entity(bolt_id));
        assert!(sim.spawn_entity(SpawnEntitySpec {
            mesh_source: None,
            name: "regular_spawn".into(),
            tags: Vec::new(),
            position: [0.0; 3],
            rotation_deg: [0.0; 3],
            body_type: None,
            mass: 1.0,
            friction: 0.5,
            restitution: 0.2,
            fixed_rotation: false,
            ccd: false,
            shape: None,
            half_extents: None,
            radius: None,
            half_height: None,
            layer: 1,
            mask: u32::MAX,
            color: [1.0; 4],
            linear_velocity: [0.0; 3],
            parent: None,
            parent_bone: None,
        }));
        let regular_id = sim
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "regular_spawn")
            .unwrap()
            .id;
        assert_eq!(regular_id.index, bolt_id.index);
        assert_ne!(regular_id.generation, bolt_id.generation);
        assert!(!sim.is_pooled_entity(regular_id));

        // Re-acquire before scene transition: pools and pooled entities stay scene-local.
        let bolt2 = sim
            .acquire_pooled("bolts", PoolAcquireSpec::default())
            .unwrap();
        assert!(sim.load_scene("b.toml"));
        sim.step_once().unwrap();
        assert!(sim.list_pools().is_empty());
        assert!(sim.pool_stats("bolts").is_none());
        let snap_b = sim.snapshot();
        assert!(snap_b.entities.iter().any(|e| e.name == "hero"));
        assert!(!snap_b.entities.iter().any(|e| e.name == bolt2));
    }

    #[test]
    fn failure_cases_invalid_inputs_name_collisions_and_reload_preservation() {
        let dir = tempfile::tempdir().unwrap();
        let scene = write_scene(
            dir.path(),
            "pool-failures",
            "2d",
            "[[entities]]\nname = \"taken#0v1\"\n",
            r#"
export function onInit(w: any): void {
  // Invalid create calls must return false cleanly without throwing.
  w.assert(!w.pools.create("", { capacity: 1, template: {} }), "empty id");
  w.assert(!w.pools.create("bad#id", { capacity: 1, template: {} }), "hash id");
  w.assert(!w.pools.create("zero", { capacity: 0, template: {} }), "zero capacity");
  w.assert(!w.pools.create("pre", { capacity: 2, prewarm: 3, template: {} }), "prewarm > cap");
  w.assert(!w.pools.create("bad3d", { capacity: 1, template: { shape: "sphere" } }), "3d shape in 2d");
  w.assert(!w.pools.create("nan", { capacity: 1, template: { radius: NaN } }), "NaN radius");
  w.assert(!w.pools.create("unknown", { capacity: 1, extra: true, template: {} }), "unknown field");
  w.assert(!w.pools.create(123 as any, { capacity: 1, template: {} }), "non-string id");
  w.assert(!w.pools.create("badspec", null as any), "null spec");

  // Unknown pool and malformed acquire/release inputs fail safely.
  w.assert(w.pools.acquire("missing") === null, "missing pool acquire");
  w.assert(w.pools.stats("missing") === null, "missing pool stats");
  w.assert(!w.pools.release("missing"), "missing release");
  w.assert(!w.pools.release(null as any), "null release");
  w.assert(!w.pools.isActive(undefined as any), "undefined isActive");
  w.assert(w.pools.poolOf(42 as any) === null, "non-string poolOf");
  w.assert(w.pools.releaseAll("missing") === 0, "missing releaseAll");
  w.assert(!w.pools.destroy("missing"), "missing destroy");

  // Name collision with an existing scene entity must refuse to clobber it.
  w.assert(w.pools.create("taken", { capacity: 1, template: {} }), "create taken pool");
  w.assert(w.pools.acquire("taken") === null, "refuses to clobber existing entity");
  w.assert(w.pools.stats("taken").active === 0, "slot not leaked on collision");

  // Valid pool rejects malformed acquire overrides without consuming a slot.
  w.assert(w.pools.create("ok", { capacity: 1, template: {} }), "create ok pool");
  w.assert(w.pools.acquire("ok", { position: [NaN, 0, 0] }) === null, "NaN pos");
  w.assert(w.pools.acquire("ok", { scale: [1, -1, 1] }) === null, "negative scale");
  w.assert(w.pools.acquire("ok", { parent: "missing_parent" }) === null, "missing parent");
  w.assert(w.pools.acquire("ok", { health: -1 }) === null, "negative health");
  w.assert(w.pools.acquire("ok", { health: 1.5 }) === null, "fractional health");
  w.assert(w.pools.acquire("ok", { bogus: 1 } as any) === null, "unknown override field");
  w.assert(w.pools.stats("ok").active === 0 && w.pools.stats("ok").acquires === 0, "no slot lost");

  // Valid acquire still succeeds after all failures.
  const e = w.pools.acquire("ok", { position: [1, 2, 0] });
  w.assert(e === "ok#0v1", "acquire after rejected calls");
}
"#,
        );

        let mut sim = Simulation::from_scene_file_with_options(&scene, true, None).unwrap();
        assert_eq!(sim.list_pools(), vec!["ok", "taken"]);
        assert_eq!(sim.pool_stats("ok").unwrap().active, 1);

        // Failed script reload preserves live pools and entities untouched.
        let script_path = dir.path().join("main.ts");
        std::fs::write(&script_path, "export function onFixedUpdate( {").unwrap();
        assert!(sim.reload_scripts().is_err());
        assert_eq!(sim.pool_stats("ok").unwrap().active, 1);

        // Successful script reload preserves live pools and allows releasing prior leases.
        std::fs::write(
            &script_path,
            r#"
export function onFixedUpdate(w: any): void {
  w.assert(w.pools.isActive("ok#0v1"), "active across reload");
  w.assert(w.pools.release("ok#0v1"), "release after reload");
  w.assert(w.pools.stats("ok").active === 0, "stats updated after reload");
}
"#,
        )
        .unwrap();
        sim.reload_scripts().unwrap();
        sim.step_once().unwrap();
        assert_eq!(sim.pool_stats("ok").unwrap().active, 0);
        assert_eq!(sim.pool_stats("ok").unwrap().releases, 1);
    }

    #[test]
    fn high_churn_reuse_keeps_entity_and_physics_counts_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let scene = write_scene(
            dir.path(),
            "pool-churn",
            "3d",
            "",
            r#"
const live: string[] = [];
export function onInit(w: any): void {
  w.assert(w.pools.create("bolts", {
    capacity: 16,
    prewarm: 16,
    template: {
      tags: ["bolt"],
      bodyType: "dynamic",
      shape: "sphere",
      radius: 0.2,
      gravityScale: 0,
    },
  }), "create churn pool");
}
export function onFixedUpdate(w: any): void {
  // Release oldest half and re-acquire every tick.
  while (live.length > 8) {
    const oldest = live.shift()!;
    w.assert(w.pools.release(oldest), "release oldest");
  }
  while (live.length < 16) {
    const next = w.pools.acquire("bolts", {
      position: [live.length * 0.5, 1, 0],
      linearVelocity: [0, 0, -5],
    });
    w.assert(next !== null, "acquire within capacity");
    live.push(next);
  }
  w.assert(w.pools.acquire("bolts") === null, "capped at 16");
}
"#,
        );

        let mut sim = Simulation::from_scene_file_with_options(&scene, true, None).unwrap();
        sim.step_ticks(60).unwrap();
        let st = sim.pool_stats("bolts").unwrap();
        assert_eq!(st.capacity, 16);
        assert_eq!(st.active, 16);
        assert_eq!(st.available, 0);
        assert_eq!(st.peak_active, 16);
        // Tick 1 acquires 16; ticks 2..=60 each release 8 and re-acquire 8 => 16 + 59*8 = 488.
        assert_eq!(st.acquires, 488);
        assert_eq!(st.releases, 472);
        assert_eq!(st.reused, 472);
        assert_eq!(sim.core.borrow().entities.len(), 16);
        assert_eq!(sim.core.borrow().physics.body_count(), 16);
        // EntityAllocator reused the same 16 generational slots instead of growing unboundedly.
        assert_eq!(sim.core.borrow().allocator.len(), 16);
    }
}
