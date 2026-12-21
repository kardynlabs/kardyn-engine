//! Fixed-tick animation selection shared by headless and interactive simulations.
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
            }));
            record.machine = Some(Box::new(Machine {
                desc: desc.clone(),
                durations,
            }));
        }
        Ok(())
    }
}

impl Machine {
    pub(super) fn select(&self, anim: &mut AnimationState) {
        let Some(active) = &anim.machine else { return };
        let duration = self.durations[&active.state];
        let finished = !anim.looping && anim.time + 1e-6 >= duration;
        let Some(rule) = self.desc.select(active, finished) else {
            return;
        };
        let next = &self.desc.states[&rule.to];
        let mut outgoing = std::mem::take(anim);
        anim.machine = outgoing.machine.take();
        if let Some(active) = &mut anim.machine {
            active.state.clone_from(&rule.to);
        }
        anim.clip = Some(next.clip.clone());
        anim.speed = next.speed;
        anim.looping = next.looping;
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
