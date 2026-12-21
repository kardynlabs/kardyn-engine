use super::*;
use kardyn_core::animation_motion::RootTrack;

impl LoadedMesh {
    fn motion_root(&self, name: &str) -> Option<usize> {
        let mut matches = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.name.as_deref() == Some(name));
        let (idx, _) = matches.next()?;
        (matches.next().is_none() && self.root_nodes.contains(&idx)).then_some(idx)
    }

    /// Root translation uses the same interpolation as the displayed pose.
    pub fn has_root_translation(&self, name: &str) -> bool {
        self.motion_root(name).is_some_and(|id| {
            self.animations.iter().any(|clip| {
                clip.channels.iter().any(|ch| {
                    ch.node_idx == id && matches!(ch.output, AnimChannelOutput::Translation(_))
                })
            })
        })
    }

    /// Sample the unwrapped displacement between two playback times, in mesh units.
    pub fn root_translation_delta(
        &self,
        root: &RootTrack,
        clip_name: &str,
        from: f32,
        to: f32,
        looping: bool,
    ) -> Option<Vec3> {
        let idx = self.motion_root(&root.node)?;
        let clip = self
            .animations
            .iter()
            .find(|a| a.name.as_deref() == Some(clip_name))?;
        let duration = clip.duration;
        if !from.is_finite() || !to.is_finite() || duration <= 1e-6 {
            return None;
        }
        let (channel, values) = clip.channels.iter().find_map(|ch| match &ch.output {
            AnimChannelOutput::Translation(v) if ch.node_idx == idx => Some((ch, v)),
            _ => None,
        })?;
        let sample = |time| sample_vec3(&channel.times, values, channel.interpolation, time);
        let mut delta = if looping {
            let cycles = |t: f32| (f64::from(t) / f64::from(duration)).floor();
            let wraps = (cycles(to) - cycles(from)) as f32;
            sample(to.rem_euclid(duration)) - sample(from.rem_euclid(duration))
                + (sample(duration) - sample(0.)) * wraps
        } else {
            sample(to.clamp(0., duration)) - sample(from.clamp(0., duration))
        };
        if !root.vertical {
            delta.y = 0.;
        }
        delta.is_finite().then_some(delta)
    }

    pub(super) fn strip_root_motion(&self, state: &AnimationState, locals: &mut [Mat4]) {
        let Some(root) = state.motion.as_ref().and_then(|m| m.spec.root.as_ref()) else {
            return;
        };
        let Some(idx) = self.motion_root(&root.node) else {
            return;
        };
        let origin = self.nodes[idx].rest_translation;
        let offset = &mut locals[idx].w_axis;
        offset.x = origin.x;
        offset.z = origin.z;
        if root.vertical {
            offset.y = origin.y;
        }
    }
}
