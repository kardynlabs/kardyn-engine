//! Forward lighting bins. Two 64-bit masks per vec4 keep the entire frame
//! uniform under 16 KiB, including the light records and projected decals.
use super::{GpuPointLight, Mat4, Vec3};

const X: usize = 16;
const Y: usize = 8;
const Z: usize = 8;
pub(super) const CELLS: usize = X * Y * Z;
pub(super) type Masks = [[u32; 4]; CELLS / 2];

fn slice(depth: f32) -> usize {
    (depth.max(0.5).log2() + 1.).clamp(0., (Z - 1) as f32) as usize
}

// Bound the projected view-space cube around a light sphere. Cover one extra
// pixel for rasterization at tile boundaries. A light crossing the eye plane
// cannot be bounded by projecting just its front corners.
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

pub(super) fn build(
    lights: &[GpuPointLight],
    vp: Mat4,
    proj: Mat4,
    size: [u32; 2],
    reference: bool,
) -> Masks {
    let mut masks = [[0; 4]; CELLS / 2];
    if reference {
        let bits = u64::MAX
            .checked_shr((64 - lights.len()) as u32)
            .unwrap_or(0);
        masks.fill([
            bits as u32,
            (bits >> 32) as u32,
            bits as u32,
            (bits >> 32) as u32,
        ]);
        return masks;
    }
    for (i, light) in lights.iter().enumerate() {
        let p = vp * Vec3::from_slice(&light.pos_range).extend(1.);
        let r = light.pos_range[3].max(0.001) + 0.0001;
        let (near, far) = (p.w - r, p.w + r);
        if far <= 0. {
            continue;
        }
        let xs = tiles(p.x, r * proj.x_axis.x, near, far, X, size[0]);
        let ys = tiles(-p.y, r * proj.y_axis.y, near, far, Y, size[1]);
        for z in slice(near)..=slice(far) {
            for y in ys.clone() {
                for x in xs.clone() {
                    let cell = (z * Y + y) * X + x;
                    masks[cell / 2][(cell % 2) * 2 + i / 32] |= 1 << (i % 32);
                }
            }
        }
    }
    masks
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;

    #[test]
    fn masks_cover_both_words_and_conservative_depth_boundaries() {
        assert!(std::mem::size_of::<crate::MainUniforms>() <= 16384);
        let proj = crate::perspective_rh(1.2, 1.5, 0.1, 200.);
        let mut lights = [GpuPointLight::zeroed(); 64];
        for light in &mut lights {
            light.pos_range = [0., 0., 3., 0.5];
        }
        for i in [0, 31, 32, 63] {
            lights[i].pos_range = [0., 0., -8., 0.5];
        }
        let masks = build(&lights, proj, proj, [800, 600], false);
        for z in [3, 4] {
            for y in [3, 4] {
                for x in [7, 8] {
                    let c = (z * Y + y) * X + x;
                    assert_eq!(masks[c / 2][c % 2 * 2..c % 2 * 2 + 2], [0x80000001; 2]);
                }
            }
        }
        assert_eq!(masks[0], [0; 4]);
        assert_eq!(
            build(&lights, proj, proj, [800, 600], true)[0],
            [u32::MAX; 4]
        );
        lights[0].pos_range = [0., 0., 0., 1.];
        assert_eq!(
            build(&lights, proj, proj, [800, 600], false)[0],
            [1, 0, 1, 0]
        );
    }
}
