//! Bake world-space terrain styling into the shared heightfield mesh.
use crate::{MeshSection, assets::normal_matrix_from_mat4};
use glam::{Mat4, Vec3};
use kardyn_core::terrain::{TerrainBand, TerrainDesc};

fn blend(base: Vec3, bands: &[TerrainBand], value: f32) -> Vec3 {
    let Some(first) = bands.first() else {
        return base;
    };
    let mut left = first;
    for right in &bands[1..] {
        if value <= right.at {
            // Use f64 for differences between opposite extreme finite elevations.
            let t = ((value as f64 - left.at as f64) / (right.at as f64 - left.at as f64))
                .clamp(0.0, 1.0) as f32;
            let color = Vec3::from_array(left.color).lerp(Vec3::from_array(right.color), t);
            return base.lerp(color, left.strength + t * (right.strength - left.strength));
        }
        left = right;
    }
    base.lerp(Vec3::from_array(left.color), left.strength)
}

pub(super) fn apply(section: &mut MeshSection, style: &TerrainDesc, model: Mat4) {
    let normals = normal_matrix_from_mat4(model);
    let orientation = model.determinant().signum();
    for v in &mut section.vertices {
        let world = model.transform_point3(Vec3::from_array(v.position));
        let n = (normals * Vec3::from_array(v.normal)).normalize_or(Vec3::Y);
        if let Some([x, z]) = style.tile_size {
            v.uv = [world.x / x, world.z / z];
            // Positive U runs along increasing world X at constant Z. Store the
            // tangent in local space for the instanced normal mapping shader.
            if n.y.abs() > 1e-6 {
                let up = n.y.signum();
                let t = normals.transpose() * (n.cross(Vec3::Z) * up);
                v.tangent = t.normalize_or(Vec3::X).extend(-up * orientation).to_array();
            }
        }
        let base = Vec3::new(v.color[0], v.color[1], v.color[2]);
        let mut rgb = blend(base, &style.heights, world.y);
        if !style.slopes.is_empty() {
            let slope = n.y.abs().min(1.0).acos().to_degrees();
            rgb = blend(rgb, &style.slopes, slope);
        }
        v.color = rgb.extend(v.color[3]).to_array();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn heightfield_world_scale_rotation_and_band_interpolation() {
        let grid = kardyn_core::ColliderShape::Heightfield {
            rows: 2,
            cols: 2,
            scale: [1.0; 3],
            heights: vec![0.0, 1.0, 0.0, 1.0],
        };
        let mut mesh =
            crate::mesh::build_heightfield_mesh(&grid, [0.0, 1.0, 0.0, 0.7], [0.0; 2]).unwrap();
        let band = |at, color, strength| TerrainBand {
            at,
            color,
            strength,
        };
        let style = TerrainDesc {
            tile_size: Some([2.0, 4.0]),
            heights: vec![
                band(2.0, [1.0, 0.0, 0.0], 1.0),
                band(4.0, [0.0, 1.0, 0.0], 1.0),
            ],
            slopes: vec![
                band(0.0, [0.0, 0.0, 1.0], 0.0),
                band(90.0, [0.0, 0.0, 1.0], 1.0),
            ],
        };
        // X stretch halves the grade of this 45 degree ramp.
        let model = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 1.0, 4.0),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(8.0, 3.0, 12.0),
        );
        apply(&mut mesh, &style, model);
        let a = &mesh.vertices[0];
        let b = &mesh.vertices[1];
        let rock = 0.5_f32.atan().to_degrees() / 90.0;
        assert!((a.color[0] - (1.0 - rock) * 0.5).abs() < 1e-5);
        assert!((b.color[1] - (1.0 - rock)).abs() < 1e-5);
        assert!((a.color[2] - rock).abs() < 1e-5);
        assert_eq!(a.color[3], 0.7);
        assert!((a.uv[0] - 3.0).abs() < 1e-5 && (a.uv[1] - 3.25).abs() < 1e-5);
        let t = model
            .transform_vector3(Vec3::from_slice(&a.tangent))
            .normalize();
        assert!(t.dot(Vec3::X) > 0.9999);
        assert_eq!(a.tangent[3], -1.0);
    }
}
