//! Forward lighting bins (`32 x 16 x 24` = 12,288 cells, 64-bit mask per cell)
//! stored in a read-only storage buffer so the main frame uniform stays compact.
use super::{GpuPointLight, Mat4, Vec3};

pub(super) const X: usize = 32;
pub(super) const Y: usize = 16;
pub(super) const Z: usize = 24;
pub(super) const CELLS: usize = X * Y * Z;

fn z_bounds(z: usize) -> (f32, f32) {
    let lo = if z == 0 {
        0.0
    } else {
        2.0f32.powf((z as f32 - 3.0) / 3.0)
    };
    let hi = if z + 1 >= Z {
        f32::INFINITY
    } else {
        2.0f32.powf((z as f32 - 2.0) / 3.0)
    };
    (lo, hi)
}

fn slice(depth: f32) -> usize {
    if depth <= 0.5 {
        return 0;
    }
    (3.0 * depth.log2() + 3.0).clamp(0.0, (Z - 1) as f32) as usize
}

// Bound the projected view-space cube around a light sphere for non-perspective
// projections. Cover one extra pixel for rasterization at tile boundaries.
fn tiles(
    c: f32,
    radius: f32,
    near: f32,
    far: f32,
    count: usize,
    pixels: u32,
) -> std::ops::Range<usize> {
    if near <= 0.0 {
        return 0..count;
    }
    let lo = ((c - radius) / near).min((c - radius) / far) - 2. / pixels as f32;
    let hi = ((c + radius) / near).max((c + radius) / far) + 2. / pixels as f32;
    let tile = |v: f32| (v * 0.5 + 0.5).clamp(0., 1.) * count as f32;
    tile(lo).floor() as usize..tile(hi).ceil() as usize
}

fn light_bounding_sphere(light: &GpuPointLight) -> (Vec3, f32) {
    let pos = Vec3::from_slice(&light.pos_range);
    let r_raw = light.pos_range[3].max(0.001);
    // Match the fragment shader's `atten > 0.0001` cutoff:
    // (1 - d/r)^2 / (1 + 0.22 * d^2) = c => d = r * (1 - c) / (1 + sqrt(c + k * (1 - c)))
    // where c = 0.0001 and k = 0.000022 * r^2.
    const CUTOFF: f32 = 0.0001;
    let k = 0.22 * CUTOFF * r_raw * r_raw;
    let r = r_raw * ((1.0 - CUTOFF) / (1.0 + (CUTOFF + k * (1.0 - CUTOFF)).sqrt())) + 0.002;
    let cos_outer = light.spot_dir_cos[3];
    if cos_outer > 0.0 && cos_outer < 1.0 {
        let dir = Vec3::from_slice(&light.spot_dir_cos).normalize_or_zero();
        if dir.length_squared() > 0.5 {
            if cos_outer > std::f32::consts::FRAC_1_SQRT_2 {
                let d = r / (2.0 * cos_outer);
                return (pos + dir * d, d + 0.001);
            }
            let sin_outer = (1.0 - cos_outer * cos_outer).max(0.0).sqrt();
            return (pos + dir * (r * cos_outer), r * sin_outer + 0.001);
        }
    }
    (pos, r)
}

pub(super) fn build_into(
    masks: &mut [[u32; 2]],
    lights: &[GpuPointLight],
    vp: Mat4,
    proj: Mat4,
    size: [u32; 2],
    reference: bool,
) {
    debug_assert_eq!(masks.len(), CELLS);
    masks.fill([0, 0]);
    let lights = &lights[..lights.len().min(64)];
    if lights.is_empty() {
        return;
    }
    if reference {
        let bits = u64::MAX
            .checked_shr((64 - lights.len()) as u32)
            .unwrap_or(0);
        masks.fill([bits as u32, (bits >> 32) as u32]);
        return;
    }

    // For standard right-handed perspective projections (including Y-flipped planar
    // mirror views), `view = proj.inverse() * vp` maps world space into view space
    // while preserving clip coordinates (`proj * view == vp`). Testing each light
    // sphere against per-tile frustum side planes and per-slice clamped AABBs avoids
    // flooding all tiles whenever a nearby light crosses `z <= 0`.
    let fx = proj.x_axis.x;
    let fy = proj.y_axis.y;
    let is_perspective = (proj.z_axis.w + 1.0).abs() < 1e-5
        && proj.z_axis.x.abs() < 1e-5
        && proj.z_axis.y.abs() < 1e-5
        && proj.w_axis.w.abs() < 1e-5
        && fx > 1e-6
        && fy > 1e-6
        && proj.determinant().abs() > 1e-12;
    if is_perspective {
        let view = proj.inverse() * vp;
        let max_scale = view
            .x_axis
            .truncate()
            .length()
            .max(view.y_axis.truncate().length())
            .max(view.z_axis.truncate().length());
        if view.is_finite() && max_scale.is_finite() && max_scale > 1e-6 {
            let tan_x = 1.0 / fx;
            let tan_y = 1.0 / fy;
            let eps_x = 2.0 / size[0].max(1) as f32;
            let eps_y = 2.0 / size[1].max(1) as f32;

            let mut x_lo = [0.0f32; X];
            let mut x_hi = [0.0f32; X];
            let mut x_lo_inv = [0.0f32; X];
            let mut x_hi_inv = [0.0f32; X];
            for x in 0..X {
                let lo = (-1.0 + 2.0 * x as f32 / X as f32 - eps_x) * tan_x;
                let hi = (-1.0 + 2.0 * (x + 1) as f32 / X as f32 + eps_x) * tan_x;
                x_lo[x] = lo;
                x_hi[x] = hi;
                x_lo_inv[x] = 1.0 / (1.0 + lo * lo).sqrt();
                x_hi_inv[x] = 1.0 / (1.0 + hi * hi).sqrt();
            }

            let mut y_lo = [0.0f32; Y];
            let mut y_hi = [0.0f32; Y];
            let mut y_lo_inv = [0.0f32; Y];
            let mut y_hi_inv = [0.0f32; Y];
            for y in 0..Y {
                let lo = (1.0 - 2.0 * (y + 1) as f32 / Y as f32 - eps_y) * tan_y;
                let hi = (1.0 - 2.0 * y as f32 / Y as f32 + eps_y) * tan_y;
                y_lo[y] = lo;
                y_hi[y] = hi;
                y_lo_inv[y] = 1.0 / (1.0 + lo * lo).sqrt();
                y_hi_inv[y] = 1.0 / (1.0 + hi * hi).sqrt();
            }

            let z_table: [(f32, f32); Z] = std::array::from_fn(z_bounds);

            for (i, light) in lights.iter().enumerate() {
                let (center_w, r_world) = light_bounding_sphere(light);
                let v = view.transform_point3(center_w);
                let vx = v.x;
                let vy = v.y;
                let vz = -v.z;
                let r = r_world * max_scale;
                if vz + r <= 0.0 {
                    continue;
                }
                let r2 = r * r;
                let word = i / 32;
                let bit = 1u32 << (i % 32);

                let mut x_mask = 0u32;
                for x in 0..X {
                    if (vx - x_lo[x] * vz) * x_lo_inv[x] >= -r
                        && (x_hi[x] * vz - vx) * x_hi_inv[x] >= -r
                    {
                        x_mask |= 1u32 << x;
                    }
                }
                if x_mask == 0 {
                    continue;
                }

                let mut y_mask = 0u16;
                for y in 0..Y {
                    if (vy - y_lo[y] * vz) * y_lo_inv[y] >= -r
                        && (y_hi[y] * vz - vy) * y_hi_inv[y] >= -r
                    {
                        y_mask |= 1u16 << y;
                    }
                }
                if y_mask == 0 {
                    continue;
                }

                let z_start = slice(vz - r);
                let z_end = slice(vz + r);
                for (z, &(z0, z1)) in z_table.iter().enumerate().take(z_end + 1).skip(z_start) {
                    let dz = (z0 - vz).max(0.0).max(vz - z1);
                    if dz > r {
                        continue;
                    }
                    let z0_c = z0.max((vz - r).max(0.0));
                    let z1_c = z1.min(vz + r);
                    if z1_c < z0_c {
                        continue;
                    }
                    let rem_yz = r2 - dz * dz;
                    let mut ym = y_mask;
                    while ym != 0 {
                        let y = ym.trailing_zeros() as usize;
                        ym &= ym - 1;
                        let ymin = (y_lo[y] * z0_c).min(y_lo[y] * z1_c);
                        let ymax = (y_hi[y] * z0_c).max(y_hi[y] * z1_c);
                        let dy = (ymin - vy).max(0.0).max(vy - ymax);
                        let dy2 = dy * dy;
                        if dy2 > rem_yz {
                            continue;
                        }
                        let rem_x = rem_yz - dy2;
                        let row_base = (z * Y + y) * X;
                        let mut xm = x_mask;
                        while xm != 0 {
                            let x = xm.trailing_zeros() as usize;
                            xm &= xm - 1;
                            let xmin = (x_lo[x] * z0_c).min(x_lo[x] * z1_c);
                            let xmax = (x_hi[x] * z0_c).max(x_hi[x] * z1_c);
                            let dx = (xmin - vx).max(0.0).max(vx - xmax);
                            if dx * dx <= rem_x {
                                masks[row_base + x][word] |= bit;
                            }
                        }
                    }
                }
            }
            return;
        }
    }

    for (i, light) in lights.iter().enumerate() {
        let (center_w, r) = light_bounding_sphere(light);
        let p = vp * center_w.extend(1.);
        let (near, far) = (p.w - r, p.w + r);
        if far <= 0. {
            continue;
        }
        let xs = tiles(p.x, r * proj.x_axis.x, near, far, X, size[0]);
        let ys = tiles(-p.y, r * proj.y_axis.y, near, far, Y, size[1]);
        let word = i / 32;
        let bit = 1u32 << (i % 32);
        for z in slice(near)..=slice(far) {
            for y in ys.clone() {
                let row_base = (z * Y + y) * X;
                for x in xs.clone() {
                    masks[row_base + x][word] |= bit;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;

    fn build_vec(
        lights: &[GpuPointLight],
        vp: Mat4,
        proj: Mat4,
        size: [u32; 2],
        reference: bool,
    ) -> Vec<[u32; 2]> {
        let mut masks = vec![[0, 0]; CELLS];
        build_into(&mut masks, lights, vp, proj, size, reference);
        masks
    }

    #[test]
    fn masks_cover_both_words_and_conservative_depth_boundaries() {
        assert!(std::mem::size_of::<crate::MainUniforms>() <= 16384);
        let proj = crate::perspective_rh(1.2, 1.5, 0.1, 200.);
        let mut lights = [GpuPointLight::zeroed(); 64];
        for light in &mut lights {
            light.pos_range = [0., 0., 3., 0.5];
            light.spot_dir_cos = [0., -1., 0., -2.];
        }
        for i in [0, 31, 32, 63] {
            lights[i].pos_range = [0., 0., -8., 0.5];
        }
        let masks = build_vec(&lights, proj, proj, [800, 600], false);
        // z = 8 sits on the exact boundary between slice 11 (<8) and slice 12 (>=8).
        for z in [11, 12] {
            for y in [7, 8] {
                for x in [15, 16] {
                    let c = (z * Y + y) * X + x;
                    assert_eq!(masks[c], [0x80000001; 2]);
                }
            }
        }
        assert_eq!(masks[0], [0, 0]);
        assert_eq!(
            build_vec(&lights, proj, proj, [800, 600], true)[0],
            [u32::MAX, u32::MAX]
        );
        lights[0].pos_range = [0., 0., 0., 1.];
        assert_eq!(build_vec(&lights, proj, proj, [800, 600], false)[0], [1, 0]);
    }

    #[test]
    fn near_eye_off_axis_light_does_not_flood_opposite_tiles() {
        let proj = crate::perspective_rh(0.6, 1.5, 0.1, 200.);
        let mut light = GpuPointLight::zeroed();
        // Light crosses near plane (z = -2, range = 6 -> near = -4 <= 0) but sits to the far right (x = 5).
        light.pos_range = [5.0, 0.0, -2.0, 6.0];
        light.spot_dir_cos = [0., -1., 0., -2.];
        let masks = build_vec(&[light], proj, proj, [1280, 720], false);
        // Far-left column (x = 0) at mid-depth slice 10 (~5..6.3m) is well outside range 6m.
        let far_left = (10 * Y + 8) * X;
        assert_eq!(masks[far_left], [0, 0]);
        // Rightmost column (x = 31) at slice 6 (~2..2.5m) is directly illuminated.
        let near_right = (6 * Y + 8) * X + (X - 1);
        assert_eq!(masks[near_right], [1, 0]);
    }

    #[test]
    fn spotlight_cone_and_attenuation_cutoff_tighten_bounds() {
        let mut spot = GpuPointLight::zeroed();
        spot.pos_range = [0.0, 5.0, -10.0, 20.0];
        // Narrow downward spotlight (half-angle ~25 deg, cos > sqrt(2)/2).
        spot.spot_dir_cos = [0.0, -1.0, 0.0, 0.9];
        let (center, radius) = light_bounding_sphere(&spot);
        assert!(center.y < 5.0, "spot sphere center shifts along cone axis");
        assert!(
            radius < 12.0,
            "narrow cone bounding sphere should be well below raw range 20, got {radius}"
        );
        // Verify every point on the effective attenuation boundary still lies inside the sphere.
        let mut point = GpuPointLight::zeroed();
        point.pos_range = [0.0, 0.0, 0.0, 50.0];
        point.spot_dir_cos = [0.0, -1.0, 0.0, -2.0];
        let (_, r_eff) = light_bounding_sphere(&point);
        assert!(r_eff < 42.0 && r_eff > 40.0, "unexpected r_eff={r_eff}");
        let d_just_outside = r_eff;
        let falloff = (1.0 - d_just_outside / 50.0).max(0.0);
        let atten = (falloff * falloff) / (1.0 + 0.22 * d_just_outside * d_just_outside);
        assert!(
            atten <= 0.0001,
            "attenuation outside r_eff must be <= 0.0001, got {atten}"
        );
    }

    #[test]
    fn mirrored_view_projection_culls_correctly() {
        let proj = crate::perspective_rh(1.0, 1.5, 0.1, 200.);
        let view = Mat4::from_translation(Vec3::new(0.0, -2.0, -10.0));
        let reflect_y = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let mirror_vp = proj * view * reflect_y;
        let mut light = GpuPointLight::zeroed();
        // World light at (0, 2, 0) reflects across y=0 to (0, -2, 0) in mirrored camera space.
        light.pos_range = [0.0, 2.0, 0.0, 2.0];
        light.spot_dir_cos = [0.0, -1.0, 0.0, -2.0];
        let masks = build_vec(&[light], mirror_vp, proj, [960, 640], false);
        let total: u32 = masks.iter().map(|m| m[0].count_ones()).sum();
        assert!(total > 0 && total < (CELLS as u32) / 4);
    }

    #[test]
    fn build_into_clamps_excess_lights_and_matches_flipped_mirror_tiles() {
        let proj = crate::perspective_rh(1.0, 1.5, 0.1, 200.);
        let mut lights = vec![GpuPointLight::zeroed(); 70];
        for light in &mut lights {
            light.pos_range = [0.0, 0.0, -5.0, 2.0];
            light.spot_dir_cos = [0.0, -1.0, 0.0, -2.0];
        }
        let ref_masks = build_vec(&lights, proj, proj, [640, 480], true);
        assert_eq!(ref_masks[0], [u32::MAX, u32::MAX]);
        let normal_masks = build_vec(&lights, proj, proj, [640, 480], false);
        assert!(normal_masks.iter().any(|&m| m == [u32::MAX, u32::MAX]));

        // Verify off-center perspective safely falls back and keeps visible lights.
        let mut off_center = proj;
        off_center.z_axis.x = 0.25;
        let oc_masks = build_vec(&lights[..1], off_center, off_center, [640, 480], false);
        assert!(oc_masks.iter().any(|&m| m[0] & 1 != 0));

        // Verify the exact renderer planar-reflection matrix (outer + inner Y flip)
        // assigns a light above y = 0 to the same tile and slice the fragment shader reads.
        let view = Mat4::from_translation(Vec3::new(0.0, -2.0, -5.0));
        let flip = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let mirror_vp = flip * (proj * view) * flip;
        let mut mirror_light = GpuPointLight::zeroed();
        mirror_light.pos_range = [0.0, 3.0, -5.0, 1.5];
        mirror_light.spot_dir_cos = [0.0, -1.0, 0.0, -2.0];
        let size = [640u32, 480u32];
        let masks = build_vec(&[mirror_light], mirror_vp, proj, size, false);
        let clip = mirror_vp * Vec3::new(0.0, 3.0, -5.0).extend(1.0);
        let ndc = clip.truncate() / clip.w;
        let frag_x = (0.5 + 0.5 * ndc.x) * size[0] as f32;
        let frag_y = (0.5 - 0.5 * ndc.y) * size[1] as f32;
        let tile_x = ((frag_x * X as f32 / size[0] as f32) as usize).min(X - 1);
        let tile_y = ((frag_y * Y as f32 / size[1] as f32) as usize).min(Y - 1);
        let slice_idx = ((3.0 - 3.0 * (1.0 / clip.w).log2()).clamp(0.0, (Z - 1) as f32)) as usize;
        let cell = (slice_idx * Y + tile_y) * X + tile_x;
        assert_eq!(masks[cell], [1, 0]);
    }
}
