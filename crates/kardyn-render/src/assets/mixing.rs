//! Sample a phase-synchronized blend tree, then apply masked local-space overrides.
use super::*;
use kardyn_core::mixing::{AnimationLayer, AnimationMix};

type LocalPose = (Vec<Vec3>, Vec<Quat>, Vec<Vec3>, Vec<bool>);

fn sample_time(clip: &GltfAnimation, time: f32, looping: bool) -> f32 {
    if clip.duration <= 1e-6 || !time.is_finite() {
        0.0
    } else if looping {
        time.rem_euclid(clip.duration)
    } else {
        time.clamp(0.0, clip.duration)
    }
}

impl LoadedMesh {
    fn mix_clip(&self, name: &str) -> Option<&GltfAnimation> {
        let mut matches = self
            .animations
            .iter()
            .filter(|c| c.name.as_deref() == Some(name));
        let clip = matches.next()?;
        (matches.next().is_none() && !clip.channels.is_empty()).then_some(clip)
    }

    fn layer_mask(&self, layer: &AnimationLayer) -> Option<Vec<bool>> {
        let mut mask = vec![false; self.nodes.len()];
        let mut pending = vec![];
        for bone in &layer.bones {
            let mut matches = self
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.name.as_deref() == Some(bone));
            pending.push(matches.next()?.0);
            if matches.next().is_some() {
                return None;
            }
        }
        while let Some(i) = pending.pop() {
            if std::mem::replace(mask.get_mut(i)?, true) {
                continue;
            }
            if layer.descendants {
                pending.extend_from_slice(&self.nodes[i].children);
            }
        }
        Some(mask)
    }

    /// Reject ambiguous names and layers which cannot affect any selected channel.
    pub fn supports_animation_mix(&self, base: Option<&str>, mix: &AnimationMix) -> bool {
        let base = match base {
            Some(name) => self.mix_clip(name),
            None => self.animations.first(),
        };
        let Some(base) = base else { return false };
        mix.valid()
            && mix.tree.as_ref().is_none_or(|tree| {
                base.duration > 1e-6 && tree.points.iter().all(|p| self.mix_clip(&p.clip).is_some())
            })
            && mix.layers.iter().all(|layer| {
                let Some(clip) = self.mix_clip(&layer.clip) else {
                    return false;
                };
                let Some(mask) = self.layer_mask(layer) else {
                    return false;
                };
                clip.channels
                    .iter()
                    .any(|ch| mask.get(ch.node_idx) == Some(&true))
            })
    }

    pub(super) fn sample_clip(&self, c: &GltfAnimation, time: f32, looping: bool) -> LocalPose {
        let st = sample_time(c, time, looping);
        let mut translations: Vec<Vec3> = self.nodes.iter().map(|n| n.rest_translation).collect();
        let mut rotations: Vec<Quat> = self.nodes.iter().map(|n| n.rest_rotation).collect();
        let mut scales: Vec<Vec3> = self.nodes.iter().map(|n| n.rest_scale).collect();
        let mut modified = vec![false; self.nodes.len()];
        for ch in &c.channels {
            if ch.node_idx >= self.nodes.len() {
                continue;
            }
            modified[ch.node_idx] = true;
            match &ch.output {
                AnimChannelOutput::Translation(vals) => {
                    translations[ch.node_idx] = sample_vec3(&ch.times, vals, ch.interpolation, st);
                }
                AnimChannelOutput::Scale(vals) => {
                    scales[ch.node_idx] = sample_vec3(&ch.times, vals, ch.interpolation, st);
                }
                AnimChannelOutput::Rotation(vals) => {
                    rotations[ch.node_idx] = sample_quat(&ch.times, vals, ch.interpolation, st);
                }
            }
        }
        (translations, rotations, scales, modified)
    }

    pub(super) fn mixed_pose(
        &self,
        state: &AnimationState,
        base: &GltfAnimation,
    ) -> Option<LocalPose> {
        let mix = state.mix.as_deref().filter(|mix| mix.valid())?;
        let (mut positions, mut rotations, mut scales, mut modified) = if let Some(tree) = &mix.tree
        {
            if base.duration <= 1e-6 {
                return None;
            }
            let phase = sample_time(base, state.time, state.looping) / base.duration;
            let (left, right, weight) = tree.bracket()?;
            let sample = |name| {
                let clip = self.mix_clip(name)?;
                Some(self.sample_clip(clip, phase * clip.duration, false))
            };
            let mut pose = sample(left)?;
            if weight > 0. {
                let (p, r, s, changed) = sample(right)?;
                for i in 0..self.nodes.len() {
                    if pose.3[i] || changed[i] {
                        pose.0[i] = pose.0[i].lerp(p[i], weight);
                        pose.1[i] = pose.1[i].slerp(r[i], weight);
                        pose.2[i] = pose.2[i].lerp(s[i], weight);
                        pose.3[i] = true;
                    }
                }
            }
            pose
        } else {
            self.sample_clip(base, state.time, state.looping)
        };
        for layer in &mix.layers {
            let w = layer.weight;
            if w == 0. {
                continue;
            }
            let clip = self.mix_clip(&layer.clip)?;
            let mask = self.layer_mask(layer)?;
            let t = sample_time(clip, state.time * layer.speed + layer.offset, layer.looping);
            // A rotation-only clip must leave the underlying scale and translation untouched.
            for ch in &clip.channels {
                let i = ch.node_idx;
                if !*mask.get(i)? {
                    continue;
                }
                modified[i] = true;
                match &ch.output {
                    AnimChannelOutput::Translation(vals) => {
                        positions[i] =
                            positions[i].lerp(sample_vec3(&ch.times, vals, ch.interpolation, t), w);
                    }
                    AnimChannelOutput::Scale(vals) => {
                        scales[i] =
                            scales[i].lerp(sample_vec3(&ch.times, vals, ch.interpolation, t), w);
                    }
                    AnimChannelOutput::Rotation(vals) => {
                        rotations[i] = rotations[i]
                            .slerp(sample_quat(&ch.times, vals, ch.interpolation, t), w);
                    }
                }
            }
        }
        Some((positions, rotations, scales, modified))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::mixing::{BlendPoint, BlendTree};

    fn fixture() -> LoadedMesh {
        let dir = std::env::temp_dir().join(format!("kardyn_mix_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = super::super::tests::write_skinned_test_gltf(&dir, "arm");
        let mut mesh = decode_gltf_file(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        mesh.nodes[1].name = Some("base".into());
        mesh.nodes[2].name = Some("arm".into());
        let mut slow = mesh.animations[0].clone();
        slow.name = Some("slow".into());
        slow.duration = 2.;
        slow.channels[0].times[1] = 2.;
        let translate = |x| GltfAnimChannel {
            node_idx: 1,
            interpolation: AnimInterpolation::Linear,
            times: vec![0.],
            output: AnimChannelOutput::Translation(vec![Vec3::X * x]),
        };
        slow.channels.push(translate(2.));
        mesh.animations.push(slow);
        mesh.animations.push(GltfAnimation {
            name: Some("rest".into()),
            duration: 1.,
            channels: vec![translate(0.)],
        });
        mesh.animations.push(GltfAnimation {
            name: Some("reach".into()),
            duration: 1.,
            channels: vec![translate(6.)],
        });
        mesh
    }

    fn check_tip(mesh: &LoadedMesh, anim: &AnimationState, x: f32, angle: f32) {
        let mut target = Vec3::new(x, 1., 0.);
        target += Quat::from_rotation_z(angle.to_radians()) * Vec3::Y;
        let cpu = Vec3::from_array(mesh.evaluate(Some(anim))[0].vertices[2].position);
        let palettes = mesh.compute_skin_matrices(Some(anim));
        let gpu = Mat4::from_cols_array_2d(&palettes[0][1]).transform_point3(Vec3::Y * 2.);
        let (p, r, s) = mesh.evaluate_node_transform("arm", Some(anim)).unwrap();
        let socket = p + r * (s * Vec3::Y);
        for tip in [cpu, gpu, socket] {
            assert!(
                tip.distance(target) < 1e-5,
                "expected {target:?}, got {tip:?}"
            );
        }
    }

    #[test]
    fn synchronized_tree_and_ordered_masks_share_cpu_gpu_and_socket_pose() {
        let mut mesh = fixture();
        let mut anim = AnimationState {
            clip: Some("wave".into()),
            time: 0.5,
            looping: false,
            mix: Some(Box::new(AnimationMix {
                tree: Some(BlendTree {
                    value: 0.,
                    points: [(0., "rest"), (1., "slow"), (3., "reach")]
                        .map(|(at, clip)| BlendPoint {
                            at,
                            clip: clip.into(),
                        })
                        .into(),
                }),
                layers: vec![],
            })),
            ..Default::default()
        };
        assert!(mesh.supports_animation_mix(Some("wave"), anim.mix.as_ref().unwrap()));
        // At half phase the two-second clip is one second in, with a 45 degree bend.
        for (value, x, angle) in [
            (-2., 0., 0.),
            (0.5, 1., 22.5),
            (1., 2., 45.),
            (2., 4., 22.5),
            (5., 6., 0.),
        ] {
            anim.mix.as_mut().unwrap().tree.as_mut().unwrap().value = value;
            check_tip(&mesh, &anim, x, angle);
        }
        let layer = AnimationLayer {
            clip: "slow".into(),
            bones: vec!["arm".into()],
            descendants: false,
            weight: 0.5,
            offset: 2.,
            speed: 0.,
            looping: false,
        };
        anim.mix.as_mut().unwrap().layers.push(layer.clone());
        // The root translation channel is masked out and only the elbow rotates.
        check_tip(&mesh, &anim, 6., 45.);
        let mut override_base = layer.clone();
        override_base.bones = vec!["base".into()];
        anim.mix.as_mut().unwrap().layers.push(override_base);
        check_tip(&mesh, &anim, 4., 45.);
        anim.mix.as_mut().unwrap().layers[1].descendants = true;
        check_tip(&mesh, &anim, 4., 67.5);
        let fade = AnimationState {
            clip: Some("rest".into()),
            previous_state: Some(Box::new(anim.clone())),
            blend_duration: 1.,
            blend_elapsed: 0.5,
            ..Default::default()
        };
        check_tip(&mesh, &fade, 2., 33.75);
        mesh.nodes[0].name = Some("arm".into());
        assert!(!mesh.supports_animation_mix(Some("wave"), anim.mix.as_ref().unwrap()));
    }
}
