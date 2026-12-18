//! A solid box face and the four planes through its edges and the eye
//! delimit a volume hidden from the camera. Only reject entire bounding
//! spheres inside one such volume. Shadows have independent visibility.
use super::{AlphaMode, Quat, RenderPrimitive, Vec3, WorldSnapshot};

pub(super) struct Occluder {
    normal: Vec3,
    distance: f32,
    sides: [Vec3; 4],
    weight: f32,
}

impl Occluder {
    fn face(center: Vec3, u: Vec3, v: Vec3, forward: Vec3) -> Option<Self> {
        let normal = u.cross(v).try_normalize()?;
        let distance = center.dot(normal);
        let depth = center.dot(forward);
        let extent = u.dot(forward).abs() + v.dot(forward).abs();
        // Reject edge-on or clipped faces, including the near plane.
        if distance <= 0.001 || depth - extent <= 0.101 || depth + extent >= 199.99 {
            return None;
        }
        let corners = [
            center - u - v,
            center + u - v,
            center + u + v,
            center - u + v,
        ];
        let sides =
            std::array::from_fn(|i| corners[i].cross(corners[(i + 1) % 4]).normalize_or_zero());
        let weight = u.length() * v.length() * distance / center.length().powi(3);
        Some(Self {
            normal,
            distance,
            sides,
            weight,
        })
    }

    pub(super) fn hides(&self, offset: Vec3, radius: f32) -> bool {
        let margin = radius + 0.001 + 0.0001 * offset.length();
        self.normal.dot(offset) > self.distance + margin
            && self.sides.iter().all(|plane| plane.dot(offset) > margin)
    }
}

pub(super) fn collect(scene: &WorldSnapshot, eye: Vec3, forward: Vec3) -> Vec<Occluder> {
    let mut faces = Vec::new();
    for e in &scene.entities {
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
        let offset = Vec3::from_array(e.position) - eye;
        if half.min_element() <= 0. || offset.dot(forward) + half.length() < 0.1 {
            continue;
        }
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
            ) && face.weight > 0.001
            {
                faces.push(face);
            }
        }
    }
    // Bound per-section cost even in rooms made of many small boxes.
    faces.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight));
    faces.truncate(12);
    faces
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fully_hidden_bounds_are_rejected() {
        let wall = Occluder::face(Vec3::Z * 4., Vec3::X, Vec3::Y, Vec3::Z).unwrap();
        assert!(wall.hides(Vec3::Z * 8., 0.5));
        assert!(!wall.hides(Vec3::Z * 3., 0.5));
        assert!(!wall.hides(Vec3::Z * 4.4, 0.5));
        assert!(!wall.hides(Vec3::new(1.7, 0., 8.), 0.5));
        assert!(Occluder::face(Vec3::Z * 0.05, Vec3::X, Vec3::Y, Vec3::Z).is_none());
    }
}
