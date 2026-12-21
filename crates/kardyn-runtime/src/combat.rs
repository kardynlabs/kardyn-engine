//! Resolve all contact queries before applying damage, allowing simultaneous hits.
use super::*;
use kardyn_core::combat::{MeleeHit, MeleeSpec, Swing, TargetArc};

impl SimCore {
    pub(super) fn arc_direction(&self, actor: &EntityRecord, arc: &TargetArc) -> Option<Vec3> {
        if !(0.0..=10000.).contains(&arc.range)
            || arc.range == 0.
            || !(0.0..=180.).contains(&arc.half_angle_deg)
            || arc.tag.as_ref().is_some_and(|tag| tag.trim().is_empty())
        {
            return None;
        }
        let flat = self.physics.mode() == PhysicsMode::Mode2D;
        let mut dir = arc.direction.map(Vec3::from_array).unwrap_or_else(|| {
            let rot = self
                .physics
                .body_state(actor.id)
                .map_or(actor.static_rot, |b| b.rotation);
            rot * if flat { Vec3::X } else { Vec3::NEG_Z }
        });
        if flat {
            dir.z = 0.;
        }
        dir.try_normalize()
    }

    fn target_indices(
        &self,
        actor: &EntityRecord,
        arc: &TargetArc,
        mut accept: impl FnMut(&EntityRecord) -> bool,
    ) -> Vec<usize> {
        let Some(dir) = self.arc_direction(actor, arc) else {
            return Vec::new();
        };
        let origin = self
            .physics
            .body_state(actor.id)
            .map_or(actor.static_pos, |b| b.position);
        let center = self.planar(origin);
        if !center.is_finite() {
            return Vec::new();
        }
        let radius = arc.range;
        let radius_sq = radius * radius;
        let cosine = arc.half_angle_deg.to_radians().cos();
        let mut hits = Vec::new();
        // Primitive shapes contain their origin. Meshes and hulls may be offset,
        // so tagged queries still need the backend overlap test for those shapes.
        let mut overlaps = None;
        let consider = |idx: usize| {
            let rec = &self.entities[idx];
            let collider = rec
                .collider
                .as_ref()
                .filter(|c| c.layer & arc.layers != 0)?;
            if rec.id == actor.id || !accept(rec) {
                return None;
            }
            let point = self.planar(self.physics.body_state(rec.id)?.position);
            let offset = point - center;
            let distance = offset.length_squared();
            if !distance.is_finite()
                || distance > radius_sq
                || offset.dot(dir) < (cosine - 1e-6) * distance.sqrt()
            {
                return None;
            }
            if arc.tag.is_some()
                && matches!(
                    collider.shape,
                    ColliderShape::ConvexHull { .. }
                        | ColliderShape::TriMesh { .. }
                        | ColliderShape::Heightfield { .. }
                )
            {
                let ids = overlaps.get_or_insert_with(|| {
                    self.physics
                        .overlap_sphere(center, radius)
                        .unwrap_or_default()
                });
                ids.binary_search(&rec.id).ok()?;
            }
            self.clear_segment(
                center,
                point,
                Some(&actor.name),
                Some(rec.id),
                arc.occluders,
            )
            .then_some((distance, idx))
        };
        if let Some(tag) = &arc.tag {
            if let Some(tagged) = self.tag_index.get(tag) {
                hits.extend(tagged.iter().copied().filter_map(consider));
            }
        } else if let Ok(ids) = self.physics.overlap_sphere(center, radius) {
            hits.extend(
                ids.iter()
                    .filter_map(|id| self.id_to_idx.get(id).copied())
                    .filter_map(consider),
            );
        }
        hits.sort_unstable_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| self.entities[a.1].name.cmp(&self.entities[b.1].name))
        });
        hits.into_iter().map(|(_, idx)| idx).collect()
    }

    pub(super) fn targets(&self, actor: &EntityRecord, arc: &TargetArc) -> Vec<String> {
        self.target_indices(actor, arc, |_| true)
            .into_iter()
            .map(|idx| self.entities[idx].name.clone())
            .collect()
    }

    pub(super) fn valid_attack(&self, actor: &EntityRecord, spec: &MeleeSpec) -> bool {
        spec.damage > 0
            && spec.active_ticks > 0
            && (0.0..=10000.).contains(&spec.knockback)
            && self.arc_direction(actor, &spec.hitbox).is_some()
    }

    pub(super) fn begin_swing(&mut self, name: &str, spec: MeleeSpec) -> bool {
        let Some(&index) = self.name_to_idx.get(name) else {
            return false;
        };
        if !self.valid_attack(&self.entities[index], &spec)
            || self.menu.as_ref().is_some_and(|m| m.paused())
        {
            return false;
        }
        let state = self.entities[index]
            .combat
            .get_or_insert_with(Default::default);
        if state.health == Some(0) || state.swing.is_some() {
            return false;
        }
        state.swing = Some(Swing {
            spec,
            elapsed: 0,
            struck: BTreeSet::new(),
        });
        true
    }

    pub(super) fn step_combat(&mut self, dt: f32) {
        let mut impacts = Vec::new();
        let mut has_recoil = false;
        for index in 0..self.entities.len() {
            let Some(state) = self.entities[index].combat.as_mut() else {
                continue;
            };
            state.hits.clear();
            if state.recoil != [0.; 3] {
                has_recoil = true;
            }
            let Some(mut swing) = state.swing.take() else {
                continue;
            };
            if swing.phase() == "active" {
                let bonus = state.abilities.modifier("meleeDamage");
                let actor = &self.entities[index];
                let spec = &swing.spec;
                let struck = &swing.struck;
                let targets = self.target_indices(actor, &spec.hitbox, |other| {
                    other
                        .combat
                        .as_deref()
                        .is_some_and(|d| d.health.unwrap_or(0) > 0)
                        && !struck.contains(&other.id)
                });
                for target in targets {
                    let other = &self.entities[target];
                    let Some(defender) = other.combat.as_deref() else {
                        continue;
                    };
                    if defender.health.unwrap_or(0) == 0 || !swing.struck.insert(other.id) {
                        continue;
                    }
                    let armor = defender.abilities.modifier("meleeArmor");
                    let amount = i64::from(spec.damage) + i64::from(bonus) - i64::from(armor);
                    impacts.push((
                        index,
                        target,
                        amount.clamp(0, u32::MAX.into()) as u32,
                        spec.knockback,
                    ));
                }
            }
            swing.elapsed += 1;
            if swing.phase() != "idle" {
                self.entities[index].combat.as_mut().unwrap().swing = Some(swing);
            }
        }

        for (actor, target, amount, push) in impacts {
            let victim = &mut self.entities[target];
            let Some(state) = victim.combat.as_mut() else {
                continue;
            };
            let Some(damage) = state.damage(amount).filter(|d| *d > 0) else {
                continue;
            };
            let hit = MeleeHit {
                target: victim.name.clone(),
                damage,
                remaining: state.health.unwrap_or(0),
            };
            if hit.remaining == 0 {
                self.navigation.defeat_npc(victim.id);
            }
            self.entities[actor].combat.as_mut().unwrap().hits.push(hit);
            if push > 0. && self.knock_back(actor, target, push) {
                has_recoil = true;
            }
        }

        if !has_recoil {
            return;
        }
        let decay = (-12. * dt).exp();
        for index in 0..self.entities.len() {
            let entity = &mut self.entities[index];
            let Some(state) = entity.combat.as_mut() else {
                continue;
            };
            if state.recoil == [0.; 3] {
                continue;
            }
            let velocity = Vec3::from(state.recoil);
            let name = entity.name.clone();
            let motion = self.move_character(
                &name,
                (velocity * ((1. - decay) / 12.)).to_array(),
                CharacterMoveOptionsSpec {
                    step_height: 0.,
                    ..Default::default()
                },
            );
            let next = velocity * decay;
            self.entities[index].combat.as_mut().unwrap().recoil =
                if motion.is_none_or(|m| m.hit_wall) || next.length_squared() < 0.0001 {
                    [0.; 3]
                } else {
                    next.to_array()
                };
        }
    }

    fn knock_back(&mut self, actor: usize, target: usize, speed: f32) -> bool {
        let source = &self.entities[actor];
        let origin = self
            .physics
            .body_state(source.id)
            .map_or(source.static_pos, |b| b.position);
        let victim = &mut self.entities[target];
        if victim.parent.is_some() || victim.collider.as_ref().is_some_and(|c| c.is_sensor) {
            return false;
        }
        let Some(body) = self.physics.body_state(victim.id) else {
            return false;
        };
        let mut offset = body.position - origin;
        match self.physics.mode() {
            PhysicsMode::Mode2D => offset.z = 0.,
            PhysicsMode::Mode3D => offset.y = 0.,
        }
        let velocity = offset.normalize_or_zero() * speed;
        match victim.body_type {
            Some(BodyType::Dynamic) => {
                if let Err(e) = self
                    .physics
                    .set_linear_velocity(victim.id, body.linear_velocity + velocity)
                {
                    self.push_log(format!("knockback failed: {e}"));
                }
                false
            }
            Some(BodyType::Kinematic) => {
                let state = victim.combat.as_mut().unwrap();
                state.recoil = (Vec3::from(state.recoil) + velocity).to_array();
                state.recoil != [0.; 3]
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;
