//! Fixed-tick animation selection shared by headless and interactive simulations.
mod motion;
use super::*;
use kardyn_core::animation::{MachineDesc, MachineState};

pub(super) struct Machine {
    desc: MachineDesc,
    durations: BTreeMap<String, f32>,
}

impl SimCore {
    pub(super) fn bind_animation_machines(&mut self) -> Result<()> {
        for (entity, record) in self.scene.entities.iter().zip(&mut self.entities) {
            let Some(desc) = entity.animation.as_ref().and_then(|a| a.machine.as_deref()) else {
                continue;
            };
            desc.validate()
                .map_err(|e| anyhow::anyhow!("{}: {e}", entity.name))?;
            let path = record
                .mesh_path
                .as_ref()
                .with_context(|| format!("{} requires an animated mesh", entity.name))?;
            let (_, mesh) = self.assets.load_gltf(&self.base_dir.join(path))?;
            let mut durations = BTreeMap::new();
            for (name, state) in &desc.states {
                let duration = mesh.animation_duration(&state.clip).with_context(|| {
                    format!(
                        "{} state '{name}' requires a unique animation clip '{}' in {path}",
                        entity.name, state.clip
                    )
                })?;
                durations.insert(name.clone(), duration);
            }
            let initial = &desc.states[&desc.initial];
            let anim = record
                .animation
                .as_mut()
                .context("missing playback state")?;
            anim.clip = Some(initial.clip.clone());
            anim.speed = initial.speed;
            anim.looping = initial.looping;
            anim.machine = Some(Box::new(MachineState {
                state: desc.initial.clone(),
                parameters: desc.parameters.clone(),
                time_remainder: 0.,
            }));
            record.machine = Some(Box::new(Machine {
                desc: desc.clone(),
                durations,
            }));
        }
        Ok(())
    }
}

impl SimCore {
    pub(super) fn advance_animations(&mut self, dt: f32) -> Result<()> {
        for rec in &mut self.entities {
            let Some(anim) = &mut rec.animation else {
                continue;
            };
            if let Some(motion) = &mut anim.motion {
                motion.events.clear();
                motion.delta = [0.; 3];
            }
            if !anim.playing {
                continue;
            }
            rec.anim_epoch = rec.anim_epoch.wrapping_add(1);
            if let Some(machine) = &rec.machine {
                machine.select(anim);
            }
            let from = anim.time;
            let remainder = anim
                .machine
                .as_mut()
                .map(|m| &mut m.time_remainder)
                .or_else(|| anim.motion.as_mut().map(|m| &mut m.time_remainder));
            if let Some(remainder) = remainder {
                // Preserve the sub-ULP part so exact clip boundaries fire on time.
                let time = (f64::from(from)
                    + f64::from(*remainder)
                    + f64::from(dt) * f64::from(anim.speed))
                .min(f64::from(f32::MAX));
                anim.time = time as f32;
                *remainder = (time - f64::from(anim.time)) as f32;
            } else {
                anim.time += dt * anim.speed;
            }
            if anim.blend_duration > 0.
                && (anim.previous_state.is_some() || anim.previous_clip.is_some())
            {
                anim.blend_elapsed += dt;
                if anim.blend_elapsed >= anim.blend_duration {
                    anim.previous_state = None;
                    anim.previous_clip = None;
                    anim.blend_elapsed = 0.;
                    anim.blend_duration = 0.;
                }
            }
            if anim.motion.is_none() {
                continue;
            }
            let Some(mesh) = rec
                .mesh_path
                .as_ref()
                .and_then(|path| self.motion_meshes.get(path))
            else {
                continue;
            };
            let local = motion::sample(anim, from, mesh);
            if local == Vec3::ZERO || rec.parent.is_some() {
                continue;
            }
            let (start, rotation) = self
                .physics
                .body_state(rec.id)
                .map_or((rec.static_pos, rec.static_rot), |b| {
                    (b.position, b.rotation)
                });
            let delta = rotation * (local * rec.scale * Vec3::from_array(rec.render_size));
            anyhow::ensure!(
                (start + delta).is_finite(),
                "invalid root motion for {}",
                rec.name
            );
            let position = if rec.body_type == Some(BodyType::Kinematic) {
                self.physics
                    .move_character(rec.id, delta, CharacterMoveOptions::default())?
                    .position
            } else {
                start + delta
            };
            rec.local_pos = position;
            rec.static_pos = position;
            if let Some(motion) = &mut anim.motion {
                motion.delta = (position - start).to_array();
            }
        }
        Ok(())
    }
}

impl Machine {
    fn select(&self, anim: &mut AnimationState) {
        let Some(active) = &anim.machine else { return };
        let duration = self.durations[&active.state];
        let finished = !anim.looping && anim.time >= duration;
        let Some(rule) = self.desc.select(active, finished) else {
            return;
        };
        let next = &self.desc.states[&rule.to];
        let mut outgoing = std::mem::take(anim);
        anim.machine = outgoing.machine.take();
        anim.motion = outgoing.motion.take();
        anim.ik = std::mem::take(&mut outgoing.ik);
        if let Some(active) = &mut anim.machine {
            active.state.clone_from(&rule.to);
            active.time_remainder = 0.;
        }
        anim.clip = Some(next.clip.clone());
        anim.speed = next.speed;
        anim.looping = next.looping;
        if rule.sync_phase && outgoing.looping && next.looping && duration > 0. {
            let phase = outgoing.time.rem_euclid(duration) / duration;
            let next_duration = self.durations[&rule.to];
            anim.time = anim
                .motion
                .as_ref()
                .and_then(|m| {
                    motion::synced_time(
                        &m.spec,
                        outgoing.clip.as_deref()?,
                        &next.clip,
                        outgoing.time,
                        duration,
                        next_duration,
                    )
                })
                .unwrap_or(phase * next_duration);
        }
        blend_from(
            anim,
            outgoing,
            rule.blend_duration.unwrap_or(self.desc.blend_duration),
        );
    }
}

pub(super) fn blend_from(anim: &mut AnimationState, mut outgoing: AnimationState, duration: f32) {
    if duration <= 0. {
        anim.previous_state = None;
        anim.previous_clip = None;
        anim.blend_elapsed = 0.;
        anim.blend_duration = 0.;
        return;
    }
    // Only poses participate in fades. Cap history when input changes every tick.
    outgoing.machine = None;
    outgoing.ik.clear();
    let mut oldest = &mut outgoing;
    for _ in 1..6 {
        let Some(ref mut previous) = oldest.previous_state else {
            break;
        };
        oldest = previous;
    }
    if oldest.previous_state.is_some() {
        oldest.previous_state = None;
        oldest.previous_clip = None;
        oldest.blend_duration = 0.;
        oldest.blend_elapsed = 0.;
    }
    anim.previous_clip.clone_from(&outgoing.clip);
    anim.previous_time = outgoing.time;
    anim.previous_looping = outgoing.looping;
    anim.previous_state = Some(Box::new(outgoing));
    anim.blend_elapsed = 0.;
    anim.blend_duration = duration;
}

#[cfg(test)]
mod tests;
