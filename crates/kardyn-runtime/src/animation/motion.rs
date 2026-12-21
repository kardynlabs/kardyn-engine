use super::*;
use kardyn_core::animation_motion::{AnimationEvent, Cue, MotionSpec, MotionState};
use kardyn_render::LoadedMesh;

const MAX_CUES: usize = 256;

fn valid_label(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}

fn validate(spec: &mut MotionSpec, mesh: &LoadedMesh) -> bool {
    if spec.clips.len() > 64 || (spec.root.is_none() && spec.clips.is_empty()) {
        return false;
    }
    if let Some(root) = &spec.root
        && (!valid_label(&root.node) || !mesh.has_root_translation(&root.node))
    {
        return false;
    }
    let mut count = 0;
    for (name, track) in &mut spec.clips {
        let Some(duration) = mesh.animation_duration(name).filter(|&d| d > 1e-6) else {
            return false;
        };
        count += track.events.len() + track.markers.len();
        if count > MAX_CUES
            || !valid_label(name)
            || track
                .events
                .iter()
                .any(|c| !valid_label(&c.name) || !(c.time > 0. && c.time <= duration))
        {
            return false;
        }
        track.events.sort_by(|a, b| a.time.total_cmp(&b.time));
        track.markers.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut names = BTreeSet::new();
        let mut last = -1.;
        for cue in &track.markers {
            if !valid_label(&cue.name)
                || !names.insert(&cue.name)
                || !(0.0..duration).contains(&cue.time)
                || cue.time <= last
            {
                return false;
            }
            last = cue.time;
        }
    }
    true
}

impl Simulation {
    /// Install validated clip tracks, or pass None to disable motion and cues.
    pub fn set_animation_motion(&mut self, name: &str, spec: Option<MotionSpec>) -> bool {
        self.core.borrow_mut().configure_motion(name, spec)
    }

    /// Return a detached copy of the events crossed on the last animation step.
    pub fn animation_events(&self, name: &str) -> Vec<AnimationEvent> {
        self.core.borrow().animation_events(name)
    }

    /// Actual world-space displacement after the character sweep.
    pub fn root_motion(&self, name: &str) -> Option<[f32; 3]> {
        self.core.borrow().root_motion(name)
    }
}

impl SimCore {
    pub(crate) fn configure_motion(&mut self, name: &str, spec: Option<MotionSpec>) -> bool {
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let rec = &mut self.entities[idx];
        let Some(anim) = &mut rec.animation else {
            return false;
        };
        let Some(mut spec) = spec else {
            anim.motion = None;
            return true;
        };
        if spec.root.is_some()
            && (self.scene.scene.mode != PhysicsMode::Mode3D
                || rec.parent.is_some()
                || !matches!(rec.body_type, None | Some(BodyType::Kinematic))
                || (rec.body_type.is_some() && rec.collider.is_none())
                || rec.collider.as_ref().is_some_and(|c| {
                    c.is_sensor
                        || matches!(
                            c.shape,
                            ColliderShape::Plane { .. }
                                | ColliderShape::TriMesh { .. }
                                | ColliderShape::Heightfield { .. }
                        )
                }))
        {
            return false;
        }
        let Some(path) = &rec.mesh_path else {
            return false;
        };
        let Ok((_, mesh)) = self.assets.load_gltf(&self.base_dir.join(path)) else {
            return false;
        };
        if !validate(&mut spec, &mesh) {
            return false;
        }
        if anim
            .clip
            .as_ref()
            .is_some_and(|clip| mesh.animation_duration(clip).is_none())
        {
            return false;
        }
        if anim.clip.is_none() {
            let Some(first) = mesh
                .animation_names()
                .into_iter()
                .next()
                .filter(|n| mesh.animation_duration(n).is_some())
            else {
                return false;
            };
            anim.clip = Some(first);
        }
        self.motion_meshes.insert(path.clone(), mesh);
        anim.motion = Some(Box::new(MotionState {
            spec,
            ..Default::default()
        }));
        true
    }

    pub(crate) fn motion_state(&self, name: &str) -> Option<&MotionState> {
        self.entities[*self.name_to_idx.get(name)?]
            .animation
            .as_ref()?
            .motion
            .as_deref()
    }
}

/// Match the two markers surrounding the outgoing pose. A partial or differently
/// ordered pair falls back to the normalized phase selected by the machine.
pub(super) fn synced_time(
    spec: &MotionSpec,
    source: &str,
    target: &str,
    time: f32,
    from_len: f32,
    to_len: f32,
) -> Option<f32> {
    let a = &spec.clips.get(source)?.markers;
    let b = &spec.clips.get(target)?.markers;
    if a.len() < 2 || b.len() < 2 {
        return None;
    }
    let t = time.rem_euclid(from_len);
    let next = a.partition_point(|m| m.time <= t) % a.len();
    let start = &a[(next + a.len() - 1) % a.len()];
    let end = &a[next];
    let i = b.iter().position(|m| m.name == start.name)?;
    let following = &b[(i + 1) % b.len()];
    if following.name != end.name {
        return None;
    }
    let fraction =
        (t - start.time).rem_euclid(from_len) / (end.time - start.time).rem_euclid(from_len);
    let interval = (following.time - b[i].time).rem_euclid(to_len);
    Some((b[i].time + interval * fraction).rem_euclid(to_len))
}

fn events_between(
    out: &mut Vec<AnimationEvent>,
    cues: &[Cue],
    name: &str,
    from: f32,
    to: f32,
    duration: f32,
    looping: bool,
) {
    if cues.is_empty() || to <= from {
        return;
    }
    let mut start = if looping {
        from.rem_euclid(duration)
    } else {
        from
    };
    let mut remaining = f64::from(to) - f64::from(from);
    // A large speed can cross many cycles. Bound work and preserve chronological order.
    loop {
        let span = f64::from(duration) - f64::from(start);
        let end = (f64::from(start) + remaining).min(f64::from(duration));
        for cue in cues
            .iter()
            .filter(|c| c.time > start && f64::from(c.time) <= end)
        {
            out.push(AnimationEvent {
                clip: name.to_owned(),
                cue: cue.clone(),
            });
            if out.len() == MAX_CUES {
                return;
            }
        }
        if !looping || remaining <= span {
            break;
        }
        remaining -= span;
        start = 0.;
    }
}

pub(super) fn sample(anim: &mut AnimationState, from: f32, mesh: &LoadedMesh) -> Vec3 {
    let Some(motion) = &mut anim.motion else {
        return Vec3::ZERO;
    };
    let Some(name) = anim.clip.as_deref() else {
        return Vec3::ZERO;
    };
    let Some(duration) = mesh.animation_duration(name).filter(|&d| d > 1e-6) else {
        return Vec3::ZERO;
    };
    if let Some(track) = motion.spec.clips.get(name) {
        events_between(
            &mut motion.events,
            &track.events,
            name,
            from,
            anim.time,
            duration,
            anim.looping,
        );
    }
    motion
        .spec
        .root
        .as_ref()
        .and_then(|root| mesh.root_translation_delta(root, name, from, anim.time, anim.looping))
        .unwrap_or(Vec3::ZERO)
}

#[cfg(test)]
mod tests;
