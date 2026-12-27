//! A solid box face and the four planes through its edges and the eye
//! delimit a volume hidden from the camera. Only reject entire bounding
//! spheres inside one such volume. Shadows have independent visibility.
use super::{AlphaMode, Quat, RenderPrimitive, Vec3, WorldSnapshot};

pub(super) struct Occluder {
    normal: Vec3,
    distance: f32,
    sides: [Vec3; 4],
    #[cfg(test)]
    weight: f32,
}

struct FaceCandidate {
    center: Vec3,
    u: Vec3,
    v: Vec3,
    normal: Vec3,
    distance: f32,
    weight: f32,
}

impl Occluder {
    fn from_candidate(c: FaceCandidate) -> Self {
        let corners = [
            c.center - c.u - c.v,
            c.center + c.u - c.v,
            c.center + c.u + c.v,
            c.center - c.u + c.v,
        ];
        let sides =
            std::array::from_fn(|i| corners[i].cross(corners[(i + 1) % 4]).normalize_or_zero());
        Self {
            normal: c.normal,
            distance: c.distance,
            sides,
            #[cfg(test)]
            weight: c.weight,
        }
    }

    #[cfg(test)]
    fn face(center: Vec3, u: Vec3, v: Vec3, forward: Vec3) -> Option<Self> {
        let normal = u.cross(v).try_normalize()?;
        let distance = center.dot(normal);
        let depth = center.dot(forward);
        let extent = u.dot(forward).abs() + v.dot(forward).abs();
        // Reject edge-on or clipped faces, including the near plane.
        if distance <= 0.001 || depth - extent <= 0.101 || depth + extent >= 199.99 {
            return None;
        }
        let weight = u.length() * v.length() * distance / center.length().powi(3);
        Some(Self::from_candidate(FaceCandidate {
            center,
            u,
            v,
            normal,
            distance,
            weight,
        }))
    }

    pub(super) fn hides(&self, offset: Vec3, radius: f32) -> bool {
        let margin = radius + 0.001 + 0.0001 * offset.length();
        self.normal.dot(offset) > self.distance + margin
            && self.sides.iter().all(|plane| plane.dot(offset) > margin)
    }
}

const MAX_OCCLUDERS: usize = 12;
const MIN_OCCLUDER_WEIGHT: f32 = 0.001;

pub(super) fn collect_into(
    scene: &WorldSnapshot,
    eye: Vec3,
    forward: Vec3,
    out: &mut Vec<Occluder>,
) {
    collect_entities_into(&scene.entities, eye, forward, out);
}

fn collect_entities_into(
    entities: &[kardyn_core::EntitySnapshot],
    eye: Vec3,
    forward: Vec3,
    out: &mut Vec<Occluder>,
) {
    out.clear();
    let mut top: Vec<FaceCandidate> = Vec::with_capacity(MAX_OCCLUDERS);
    let mut min_weight = MIN_OCCLUDER_WEIGHT;

    for e in entities {
        if e.primitive != Some(RenderPrimitive::Box)
            || e.camera_space
            || e.color[3] < 1.
            || e.texture_path.is_some()
            || e.roughness < 0.01
            || e.alpha_mode.unwrap_or(AlphaMode::Opaque) != AlphaMode::Opaque
        {
            continue;
        }
        let half = (Vec3::from_array(e.render_size) * Vec3::from_array(e.scale)).abs();
        let h_min = half.min_element();
        if h_min <= 0. {
            continue;
        }
        let offset = Vec3::from_array(e.position) - eye;
        let offset_len_sq = offset.length_squared();
        let h_max = half.max_element();
        // Triangle inequality bound: |center| >= |offset| - h_max, and distance <= |center|,
        // so face weight = area * distance / |center|^3 <= max_area / (|offset| - h_max)^2.
        let offset_len = offset_len_sq.sqrt();
        if offset_len > h_max + 0.001 {
            let min_center_dist = offset_len - h_max;
            let max_area = (half.x * half.y).max(half.y * half.z).max(half.z * half.x);
            if max_area <= min_weight * min_center_dist * min_center_dist {
                continue;
            }
        }
        if offset.dot(forward) + half.length() < 0.1 {
            continue;
        }
        let rot = Quat::from_array(e.rotation).normalize();
        let unit_axes = [rot * Vec3::X, rot * Vec3::Y, rot * Vec3::Z];
        let half_arr = [half.x, half.y, half.z];
        let axes = [
            unit_axes[0] * half.x,
            unit_axes[1] * half.y,
            unit_axes[2] * half.z,
        ];
        for i in 0..3 {
            let i1 = (i + 1) % 3;
            let i2 = (i + 2) % 3;
            let sign = axes[i].dot(offset).signum();
            let center = offset - sign * axes[i];
            let normal = sign * unit_axes[i];
            let distance = center.dot(normal);
            if distance <= 0.001 {
                continue;
            }
            let u = sign * axes[i1];
            let v = axes[i2];
            let depth = center.dot(forward);
            let extent = u.dot(forward).abs() + v.dot(forward).abs();
            if depth - extent <= 0.101 || depth + extent >= 199.99 {
                continue;
            }
            let center_len = center.length();
            let weight =
                half_arr[i1] * half_arr[i2] * distance / (center_len * center_len * center_len);
            if weight <= min_weight {
                continue;
            }
            let cand = FaceCandidate {
                center,
                u,
                v,
                normal,
                distance,
                weight,
            };
            if top.len() < MAX_OCCLUDERS {
                top.push(cand);
                if top.len() == MAX_OCCLUDERS {
                    top.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight));
                    min_weight = top[MAX_OCCLUDERS - 1].weight.max(MIN_OCCLUDER_WEIGHT);
                }
            } else {
                let pos = top
                    .binary_search_by(|probe| cand.weight.total_cmp(&probe.weight))
                    .unwrap_or_else(|idx| idx);
                if pos < MAX_OCCLUDERS {
                    top.pop();
                    top.insert(pos, cand);
                    min_weight = top[MAX_OCCLUDERS - 1].weight.max(MIN_OCCLUDER_WEIGHT);
                }
            }
        }
    }
    if top.len() > 1 && top.len() < MAX_OCCLUDERS {
        top.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight));
    }
    out.extend(top.into_iter().map(Occluder::from_candidate));
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::{EntityId, EntitySnapshot};

    #[test]
    fn only_fully_hidden_bounds_are_rejected() {
        let wall = Occluder::face(Vec3::Z * 4., Vec3::X, Vec3::Y, Vec3::Z).unwrap();
        assert!(wall.hides(Vec3::Z * 8., 0.5));
        assert!(!wall.hides(Vec3::Z * 3., 0.5));
        assert!(!wall.hides(Vec3::Z * 4.4, 0.5));
        assert!(!wall.hides(Vec3::new(1.7, 0., 8.), 0.5));
        assert!(Occluder::face(Vec3::Z * 0.05, Vec3::X, Vec3::Y, Vec3::Z).is_none());
    }

    #[test]
    fn bounded_top_k_matches_full_face_scan_on_mixed_boxes() {
        let mut entities = Vec::new();
        // Add 200 tiny distant boxes plus 20 varied rotated walls.
        for i in 0..220usize {
            let large = i >= 200;
            let k = i.saturating_sub(200) as f32;
            let pos = if large {
                [(k % 5.0 - 2.0) * 3.0, 0.5, 4.0 + (k / 5.0).floor() * 3.5]
            } else {
                [
                    ((i % 20) as f32 - 10.0) * 2.0,
                    0.0,
                    50.0 + (i / 20) as f32 * 2.0,
                ]
            };
            let size = if large {
                [1.8, 2.2, 0.4]
            } else {
                [0.35, 0.35, 0.35]
            };
            let rot = Quat::from_euler(glam::EulerRot::YXZ, k * 0.37, k * 0.19, 0.0);
            entities.push(EntitySnapshot {
                npc: None,
                combat: None,
                id: EntityId::new(i as u32, 1),
                name: format!("b{i}"),
                tags: vec![],
                position: pos,
                rotation: rot.to_array(),
                scale: [1.0, 1.0, 1.0],
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                heightfield: None,
                terrain: None,
                primitive: Some(RenderPrimitive::Box),
                color: [1.0; 4],
                render_size: size,
                mesh_path: None,
                texture_path: None,
                normal_texture_path: None,
                metallic_roughness_texture_path: None,
                normal_scale: 1.0,
                emissive: [0.0; 3],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                metallic: 0.0,
                roughness: 0.5,
                camera_space: false,
                cast_shadow: false,
                alpha_mode: None,
                alpha_cutoff: 0.5,
                double_sided: false,
                animation: None,
            });
        }
        let eye = Vec3::ZERO;
        let forward = Vec3::Z;
        let mut fast = Vec::new();
        collect_entities_into(&entities, eye, forward, &mut fast);

        // Reference full scan.
        let mut reference = Vec::new();
        for e in &entities {
            let half = (Vec3::from_array(e.render_size) * Vec3::from_array(e.scale)).abs();
            let offset = Vec3::from_array(e.position) - eye;
            let rot = Quat::from_array(e.rotation).normalize();
            let axes = [
                rot * Vec3::X * half.x,
                rot * Vec3::Y * half.y,
                rot * Vec3::Z * half.z,
            ];
            for i in 0..3 {
                let sign = axes[i].dot(offset).signum();
                if let Some(face) = Occluder::face(
                    offset - sign * axes[i],
                    sign * axes[(i + 1) % 3],
                    axes[(i + 2) % 3],
                    forward,
                ) && face.weight > MIN_OCCLUDER_WEIGHT
                {
                    reference.push(face);
                }
            }
        }
        reference.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight));
        reference.truncate(MAX_OCCLUDERS);

        assert_eq!(fast.len(), reference.len());
        assert_eq!(fast.len(), MAX_OCCLUDERS);
        for (a, b) in fast.iter().zip(&reference) {
            assert!((a.weight - b.weight).abs() < 1e-5);
            assert!((a.distance - b.distance).abs() < 1e-5);
            assert!(a.normal.distance(b.normal) < 1e-5);
            for (sa, sb) in a.sides.iter().zip(&b.sides) {
                assert!(sa.distance(*sb) < 1e-5);
            }
        }
    }
}
