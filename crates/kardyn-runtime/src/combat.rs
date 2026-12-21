//! Resolve all contact queries before applying damage, allowing simultaneous hits.
use super::*;
use kardyn_core::combat::{MeleeHit, MeleeSpec, Swing, TargetArc};
use kardyn_script::SpatialQuery;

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

    pub(super) fn targets(&self, actor: &EntityRecord, arc: &TargetArc) -> Vec<String> {
        let Some(dir) = self.arc_direction(actor, arc) else {
            return Vec::new();
        };
        let origin = self
            .physics
            .body_state(actor.id)
            .map_or(actor.static_pos, |b| b.position);
        let mut names = self.perceive(SpatialQuery {
            origin: origin.to_array(),
            radius: Some(arc.range),
            direction: Some(dir.to_array()),
            half_angle_deg: Some(arc.half_angle_deg),
            layers: Some(arc.layers),
            occluders: Some(arc.occluders),
            exclude: Some(actor.name.clone()),
            target: None,
        });
        if let Some(tag) = &arc.tag {
            names.retain(|name| self.entities[self.name_to_idx[name]].tags.contains(tag));
        }
        names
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
        for index in 0..self.entities.len() {
            let Some(state) = self.entities[index].combat.as_mut() else {
                continue;
            };
            state.hits.clear();
            let Some(mut swing) = state.swing.take() else {
                continue;
            };
            if swing.phase() == "active" {
                let bonus = state.abilities.modifier("meleeDamage");
                let actor = &self.entities[index];
                let spec = &swing.spec;
                for name in self.targets(actor, &spec.hitbox) {
                    let target = self.name_to_idx[&name];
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
            if push > 0. {
                self.knock_back(actor, target, push);
            }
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

    fn knock_back(&mut self, actor: usize, target: usize, speed: f32) {
        let source = &self.entities[actor];
        let origin = self
            .physics
            .body_state(source.id)
            .map_or(source.static_pos, |b| b.position);
        let victim = &mut self.entities[target];
        if victim.parent.is_some() || victim.collider.as_ref().is_some_and(|c| c.is_sensor) {
            return;
        }
        let Some(body) = self.physics.body_state(victim.id) else {
            return;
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
            }
            Some(BodyType::Kinematic) => {
                let state = victim.combat.as_mut().unwrap();
                state.recoil = (Vec3::from(state.recoil) + velocity).to_array();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
