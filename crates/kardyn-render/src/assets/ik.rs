//! Solve after clip blending. Every consumer sees the same corrected asset-space matrices.
use super::*;
use kardyn_core::ik::{Chain, Constraint};

impl LoadedMesh {
    fn joints(&self, chain: &Chain) -> Option<[usize; 3]> {
        let unique = |name: &str| {
            let mut matches = self
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.name.as_deref() == Some(name));
            let (idx, _) = matches.next()?;
            matches.next().is_none().then_some(idx)
        };
        let a = unique(&chain.root)?;
        let b = unique(&chain.mid)?;
        let c = unique(&chain.tip)?;
        (self.nodes[a].children.contains(&b) && self.nodes[b].children.contains(&c))
            .then_some([a, b, c])
    }

    /// Validate the complete replacement, including bone names and rest lengths.
    pub fn accepts_ik(&self, chains: &[Chain]) -> bool {
        let mut used = std::collections::BTreeSet::new();
        chains.len() <= Chain::LIMIT
            && chains.iter().all(|chain| {
                chain.valid()
                    && self.joints(chain).is_some_and(|joints| {
                        joints.iter().all(|idx| used.insert(*idx))
                            && joints[1..].iter().all(|&idx| {
                                self.nodes[idx].rest_translation.length_squared() > 1e-12
                            })
                    })
            })
    }

    /// Tip locations before constraints. Sampling the corrected pose here would
    /// feed last tick's contact back into the next ground probe.
    pub fn uncorrected_tips(&self, state: &AnimationState) -> Vec<Option<Vec3>> {
        let locals = self.compute_pose_local_matrices(Some(state));
        let pose = compute_world_matrices(&self.nodes, &self.root_nodes, &locals);
        state
            .ik
            .iter()
            .map(|ik| {
                let [_, _, tip] = self.joints(&ik.chain)?;
                Some(pose[tip].w_axis.truncate())
            })
            .collect()
    }

    pub(super) fn apply_ik(&self, pose: &mut [Mat4], constraints: &[Constraint]) {
        for ik in constraints.iter().take(Chain::LIMIT) {
            let chain = &ik.chain;
            if chain.weight == 0. || !chain.valid() {
                continue;
            }
            let Some([a, b, c]) = self.joints(chain) else {
                continue;
            };
            let Some(target) = chain
                .target
                .or_else(|| ik.contact.as_ref().map(|hit| hit.target))
            else {
                continue;
            };
            let start = pose[a].w_axis.truncate();
            let middle = pose[b].w_axis.truncate();
            let end = pose[c].w_axis.truncate();
            let Some((elbow, goal)) = solve(start, middle, end, target.into(), chain.pole.into())
            else {
                continue;
            };
            let upper = rotation(middle - start, elbow - start);
            let lower = rotation(upper * (end - middle), goal - elbow);
            let weighted = |q: Quat| Quat::IDENTITY.slerp(q, chain.weight).normalize();
            let first = weighted(upper);
            let second = weighted(lower);
            let up = pose[c].y_axis.truncate();
            self.rotate_branch(pose, a, first);
            self.rotate_branch(pose, b, second);
            if let (Some(probe), Some(hit)) = (&chain.ground, &ik.contact) {
                // Preserve the animated ankle orientation unless the sole should
                // meet the terrain normal. Undo both inherited swings first.
                let tilt = if probe.align {
                    weighted(rotation(up, hit.normal.into()))
                } else {
                    Quat::IDENTITY
                };
                self.rotate_branch(pose, c, tilt * (second * first).conjugate());
            }
        }
    }

    fn rotate_branch(&self, pose: &mut [Mat4], joint: usize, rotation: Quat) {
        let pivot = pose[joint].w_axis.truncate();
        let delta = Mat4::from_rotation_translation(rotation, pivot - rotation * pivot);
        let mut pending = vec![joint];
        while let Some(i) = pending.pop() {
            pose[i] = delta * pose[i];
            pending.extend(self.nodes[i].children.iter().copied());
        }
    }
}

fn rotation(from: Vec3, to: Vec3) -> Quat {
    let (Some(a), Some(b)) = (from.try_normalize(), to.try_normalize()) else {
        return Quat::IDENTITY;
    };
    let axis = a.cross(b);
    if axis.length_squared() > 1e-12 {
        Quat::from_axis_angle(axis.normalize(), axis.length().atan2(a.dot(b)))
    } else {
        Quat::from_rotation_arc(a, b)
    }
}

/// Intersect the two joint spheres in the bend plane. Clamp unreachable targets
/// at both reach limits and pick a stable plane for straight or folded limbs.
fn solve(a: Vec3, b: Vec3, c: Vec3, target: Vec3, pole: Vec3) -> Option<(Vec3, Vec3)> {
    let upper = b.distance(a);
    let lower = c.distance(b);
    if !target.is_finite() || !upper.is_finite() || !lower.is_finite() || upper.min(lower) <= 1e-6 {
        return None;
    }
    let delta = target - a;
    let axis = delta
        .try_normalize()
        .or_else(|| (c - a).try_normalize())
        .unwrap_or_else(|| (b - a).normalize());
    let project = |v: Vec3| {
        let flat = v - v.dot(axis) * axis;
        if flat.length_squared() <= 1e-10 * v.length_squared() {
            None
        } else {
            flat.try_normalize()
        }
    };
    let bend = project(pole - a)
        .or_else(|| project(b - a))
        .unwrap_or_else(|| axis.any_orthonormal_vector());
    let distance = delta.length().clamp((upper - lower).abs(), upper + lower);
    let along = if distance == 0. {
        0.
    } else {
        (distance * distance + (upper - lower) * (upper + lower)) / (2. * distance)
    }
    .clamp(-upper, upper);
    let height = ((upper - along) * (upper + along)).sqrt();
    let elbow = a + axis * along + bend * height;
    let goal = a + axis * distance;
    (elbow.is_finite() && goal.is_finite()).then_some((elbow, goal))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arm() -> LoadedMesh {
        decode_gltf_file(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/animated-3d/assets/robot_arm.gltf"),
        )
        .unwrap()
    }

    fn pose(weight: f32, pole_z: f32) -> AnimationState {
        AnimationState {
            clip: Some("wave".into()),
            time: 0.25,
            ik: vec![Constraint {
                chain: Chain {
                    root: "BaseJoint".into(),
                    mid: "ShoulderJoint".into(),
                    tip: "ElbowJoint".into(),
                    pole: [0., 0., pole_z],
                    weight,
                    target: Some([1., 0.75, 0.]),
                    ground: None,
                },
                contact: None,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn skinned_vertices_joint_matrices_and_sockets_agree_after_ik() {
        let mesh = arm();
        assert!(mesh.supports_gpu_skinning());
        for weight in [0., 0.5, 1.] {
            for side in [-1., 1.] {
                let state = pose(weight, side);
                let joint = |name| mesh.evaluate_node_transform(name, Some(&state)).unwrap().0;
                let a = joint("BaseJoint");
                let b = joint("ShoulderJoint");
                let c = joint("ElbowJoint");
                assert!((a.distance(b) - 0.42).abs() < 1e-5);
                assert!((b.distance(c) - 1.3).abs() < 1e-5);
                if weight == 1. {
                    assert!(b.z * side > 0.);
                    assert!(c.distance(Vec3::new(1., 0.75, 0.)) < 1e-5, "{c:?}");
                }
                let cpu = mesh.evaluate(Some(&state));
                let gpu = mesh.compute_skin_matrices(Some(&state));
                assert!(!cpu.is_empty());
                assert_eq!(cpu.len(), mesh.skinned_sections.len());
                for (section, bind) in cpu.iter().zip(&mesh.skinned_sections) {
                    for (vertex, input) in section.vertices.iter().zip(&bind.vertices) {
                        let mut result = Vec3::ZERO;
                        for (joint, weight) in input.joints.into_iter().zip(input.weights) {
                            if weight == 0. {
                                continue;
                            }
                            let matrix =
                                Mat4::from_cols_array_2d(&gpu[bind.skin_idx][joint as usize]);
                            result += matrix.transform_point3(input.position.into()) * weight;
                        }
                        assert!(result.distance(vertex.position.into()) < 1e-5);
                    }
                }
            }
        }
    }

    #[test]
    fn unreachable_targets_and_collinear_poles_stay_finite_and_keep_bone_lengths() {
        let mut mesh = arm();
        mesh.animations.clear();
        let mut state = pose(1., 0.);
        assert!(!mesh.is_static(Some(&state)));
        for (goal, expected) in [(Vec3::ZERO, 0.88), (Vec3::NEG_Y * 100., 1.72)] {
            state.ik[0].chain.target = Some(goal.to_array());
            let tip = mesh
                .evaluate_node_transform("ElbowJoint", Some(&state))
                .unwrap()
                .0;
            assert!((tip.length() - expected).abs() < 1e-4, "{tip:?}");
        }
        let (knee, ankle) = solve(Vec3::ZERO, Vec3::Y, Vec3::Y * 2., Vec3::ZERO, Vec3::Z).unwrap();
        assert!(ankle.length() < 1e-5 && knee.distance(Vec3::Z) < 1e-5);
    }
}
