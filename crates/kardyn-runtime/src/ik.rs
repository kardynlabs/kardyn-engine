//! Ground probes are simulation work. The renderer only reads the recorded contact.
use super::*;
use kardyn_core::ik::{Chain, Constraint, Contact};

impl Simulation {
    /// Replace the actor's model-space IK chains. An empty list clears all chains.
    pub fn set_ik(&mut self, name: &str, chains: Vec<Chain>) -> bool {
        self.core.borrow_mut().replace_ik(name, chains)
    }
}

impl SimCore {
    pub(super) fn replace_ik(&mut self, name: &str, chains: Vec<Chain>) -> bool {
        if self.physics.mode() != PhysicsMode::Mode3D || chains.len() > Chain::LIMIT {
            return false;
        }
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let actor = &mut self.entities[idx];
        let Some(mesh) = &actor.mesh_path else {
            return false;
        };
        if chains.is_empty() {
            if let Some(anim) = &mut actor.animation {
                anim.ik.clear();
            }
        } else {
            let Ok((_, loaded)) = self.assets.load_gltf(&self.base_dir.join(mesh)) else {
                return false;
            };
            if !loaded.accepts_ik(&chains) {
                return false;
            }
            let anim = actor.animation.get_or_insert_with(|| AnimationState {
                playing: false,
                ..Default::default()
            });
            anim.ik = chains
                .into_iter()
                .map(|chain| {
                    let contact = anim
                        .ik
                        .iter()
                        .find(|prior| prior.chain == chain)
                        .and_then(|prior| prior.contact.clone());
                    Constraint { chain, contact }
                })
                .collect();
        }
        self.entities[idx].anim_epoch = self.entities[idx].anim_epoch.wrapping_add(1);
        self.maybe_sync_hierarchy_for(idx);
        true
    }

    pub(super) fn sample_grounding(&mut self) {
        let has_probe = |actor: &EntityRecord| {
            actor.animation.as_ref().is_some_and(|anim| {
                anim.ik
                    .iter()
                    .any(|ik| ik.chain.ground.is_some() && ik.chain.weight > 0.)
            })
        };
        // A rig may itself be parented to a moving gameplay collider.
        if self
            .entities
            .iter()
            .any(|actor| actor.parent.is_some() && has_probe(actor))
        {
            self.sync_hierarchy_transforms();
        }
        for idx in 0..self.entities.len() {
            let actor = &self.entities[idx];
            if !has_probe(actor) {
                continue;
            }
            let Some(mesh) = &actor.mesh_path else {
                continue;
            };
            let anim = actor.animation.as_ref().unwrap();
            let tips = self
                .assets
                .load_gltf(&self.base_dir.join(mesh))
                .ok()
                .map(|(_, mesh)| mesh.uncorrected_tips(anim))
                .unwrap_or_default();
            let (position, rotation) = self
                .physics
                .body_state(actor.id)
                .map_or((actor.static_pos, actor.static_rot), |s| {
                    (s.position, s.rotation)
                });
            let scale = actor.scale * Vec3::from_array(actor.render_size);
            let actor_id = actor.id;
            let contacts: Vec<_> = anim
                .ik
                .iter()
                .enumerate()
                .map(|(i, ik)| {
                    let probe = ik.chain.ground.as_ref()?;
                    if ik.chain.weight == 0. || scale.abs().min_element() < 1e-6 {
                        return None;
                    }
                    let tip = tips.get(i).copied().flatten()?;
                    let origin = position + rotation * (tip * scale) + Vec3::Y * probe.above;
                    let hit = self
                        .physics
                        .raycast_all(
                            origin,
                            Vec3::NEG_Y,
                            probe.above + probe.below,
                            Some(actor_id),
                        )
                        .ok()?
                        .into_iter()
                        .map(|span| span.entry)
                        .find(|hit| {
                            hit.normal[1] > 0.0
                                && self
                                    .id_to_idx
                                    .get(&hit.entity)
                                    .and_then(|&j| self.entities[j].collider.as_ref())
                                    .is_some_and(|collider| collider.layer & probe.layers != 0)
                        })?;
                    let normal = Vec3::from_array(hit.normal).try_normalize()?;
                    let sole = Vec3::from_array(hit.point) + normal * probe.offset;
                    let point = (rotation.conjugate() * (sole - position)) / scale;
                    // Transform the normal by the transpose of the model's linear part.
                    let up = (scale * (rotation.conjugate() * normal)).try_normalize()?;
                    point.is_finite().then_some(Contact {
                        target: point.to_array(),
                        normal: up.to_array(),
                    })
                })
                .collect();
            let anim = self.entities[idx].animation.as_mut().unwrap();
            for (ik, contact) in anim.ik.iter_mut().zip(contacts) {
                ik.contact = contact;
            }
            self.entities[idx].anim_epoch = self.entities[idx].anim_epoch.wrapping_add(1);
        }
    }
}
