//! Headless and windowed `wgpu` renderer with directional PCF shadows, PBR shading,
//! 4x MSAA, textured 2D sprites/tilemaps, glTF 3D meshes, and persistent GPU buffers.

pub mod assets;
mod clusters;
mod compressed;
pub mod font;
pub mod gamepad;
mod occlusion;
use compressed::MaterialImage;
mod lod;
pub mod mesh;
pub mod mobile;
pub mod profiler;
pub mod quality;
pub mod shader_cache;
pub mod streaming;
mod terrain;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod window;

use bytemuck::{Pod, Zeroable};
use font::{FontAtlas, HudVertex, build_hud_geometry};
use glam::{Mat4, Quat, Vec3};
use kardyn_core::{AlphaMode, CameraDesc, PhysicsMode, RenderPrimitive, WorldSnapshot};
use mesh::{MaterialKey, MeshBatch, SkinnedVertex, Vertex};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use wgpu::util::DeviceExt;

pub use assets::{AssetCache, LoadedMesh, MeshSection, RgbaImage, SkinnedMeshSection};
pub use profiler::{
    CpuFrameTimings, FrameProfile, GpuFrameTimings, GpuPassTiming, GpuTimestampCapabilities,
};
pub use quality::{AntiAliasing, QualityPreset, QualitySettings};
pub use shader_cache::{ShaderCacheDiagnostics, ShaderCacheStatus, ShaderCacheStoreStats};
pub use streaming::{
    AssetStreamState, AssetStreamer, PrefetchReport, StreamAssetKind, StreamConfig,
    StreamErrorRecord, StreamPollReport, StreamPrefetcher, StreamStatus, StreamSubmit,
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use window::{
    WindowConfig, WindowHost, append_entity_inspector, run_windowed, run_windowed_with_quality,
};

const ENV_MIP_LEVELS: u32 = 5;
const CSM_NEAR_EXTENT: f32 = 12.0;
const CSM_FAR_EXTENT: f32 = 46.0;
const CSM_NEAR_SPLIT_DIST: f32 = 16.0;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("no suitable wgpu adapter found: {0}")]
    NoAdapter(String),
    #[error("failed to create wgpu device: {0}")]
    Device(String),
    #[error("failed to read back rendered frame: {0}")]
    Readback(String),
    #[error("failed to write PNG {path}: {source}")]
    PngIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("PNG encoding error: {0}")]
    PngEncode(#[from] png::EncodingError),
    #[error("failed to read asset {path}: {source}")]
    AssetIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to decode asset: {0}")]
    AssetDecode(String),
    #[error("invalid render dimensions {0}x{1}")]
    InvalidDimensions(u32, u32),
    #[error("window error: {0}")]
    Window(String),
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ShadowUniforms {
    light_view_proj: [[f32; 4]; 4],
}

const MAX_POINT_LIGHTS: usize = kardyn_core::PointLightDesc::LIMIT;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GpuPointLight {
    pos_range: [f32; 4],
    color_intensity: [f32; 4],
    spot_dir_cos: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DebugVertex {
    position: [f32; 3],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MainUniforms {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    light_view_proj_near: [[f32; 4]; 4],
    light_view_proj_far: [[f32; 4]; 4],
    spot_view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    environment: [f32; 4],
    light_dir: [f32; 4],
    light_color: [f32; 4],
    mode_flags: [f32; 4],
    fog_color: [f32; 4],
    fog_params: [f32; 4],
    probe_center: [f32; 4],
    probe_extent: [f32; 4],
    point_lights: [GpuPointLight; MAX_POINT_LIGHTS],
    decals: [[[f32; 4]; 3]; kardyn_core::scene::Decal::LIMIT],
    cluster_scale: [f32; 4],
    mirror_center: [f32; 4],
    mirror_extent: [f32; 4],
    mirror_clock: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SsaoUniforms {
    proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    sun: [f32; 4],
    strength: [f32; 4],
    params: [f32; 4], // full_w, full_h, radius, world_min
}

/// Six normalized view-frustum planes extracted via Gribb-Hartmann from a view-projection matrix.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frustum {
    planes: [glam::Vec4; 6],
}

impl Frustum {
    pub fn from_view_proj(vp: Mat4) -> Self {
        Self::from_view_proj_subrect(vp, -1.0, 1.0, -1.0, 1.0)
    }

    pub fn from_view_proj_subrect(vp: Mat4, x0: f32, x1: f32, y0: f32, y1: f32) -> Self {
        let r0 = vp.row(0);
        let r1 = vp.row(1);
        let r2 = vp.row(2);
        let r3 = vp.row(3);
        let raw = [
            r0 - r3 * x0, // left:   x >= x0 * w
            r3 * x1 - r0, // right:  x <= x1 * w
            r1 - r3 * y0, // bottom: y >= y0 * w
            r3 * y1 - r1, // top:    y <= y1 * w
            r2,           // near (WebGPU z in [0, 1])
            r3 - r2,      // far
        ];
        let mut planes = [glam::Vec4::ZERO; 6];
        for (dst, p) in planes.iter_mut().zip(raw) {
            let len = Vec3::new(p.x, p.y, p.z).length();
            *dst = if len > 1e-6 { p / len } else { p };
        }
        Self { planes }
    }

    pub fn intersects_sphere(&self, center: Vec3, radius: f32) -> bool {
        for p in &self.planes {
            let dist = p.x * center.x + p.y * center.y + p.z * center.z + p.w;
            if dist < -radius {
                return false;
            }
        }
        true
    }

    pub fn intersects_aabb(&self, center: Vec3, half: Vec3) -> bool {
        for p in &self.planes {
            let n = p.truncate();
            if n.dot(center) + p.w + n.abs().dot(half) < 0.0 {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, Copy)]
struct PlanarCapture {
    /// Scissor rect in capture-target texels: `[x, y, width, height]`.
    scissor: [u32; 4],
    /// Tightened reflected frustum covering the padded scissor rect.
    frustum: Frustum,
    /// Horizontal reflection plane height (`plane.center[1]`).
    plane_y: f32,
    /// Receiver volume center and half extents in world space.
    center: Vec3,
    half_extents: Vec3,
}

impl PlanarCapture {
    fn intersects_aabb(&self, center: Vec3, half: Vec3) -> bool {
        center.y + half.y > self.plane_y && self.frustum.intersects_aabb(center, half)
    }

    fn intersects_sphere(&self, center: Vec3, radius: f32) -> bool {
        center.y + radius > self.plane_y && self.frustum.intersects_sphere(center, radius)
    }

    fn needs_clip(&self, center: Vec3, half: Vec3) -> bool {
        if center.y - half.y <= self.plane_y {
            return true;
        }
        let dx = (center.x - self.center.x).abs();
        let dy = (center.y - self.center.y).abs();
        let dz = (center.z - self.center.z).abs();
        dx <= half.x + self.half_extents.x
            && dy <= half.y + self.half_extents.y
            && dz <= half.z + self.half_extents.z
    }
}

/// Project world-space AABBs into compact shadow-map texel scissor rects with conservative
/// padding so cached static shadow layers restore only the footprints dirtied by dynamic casters.
fn shadow_dirty_rects_for_aabbs(
    vp: Mat4,
    shadow_map_size: u32,
    aabbs: &[(Vec3, Vec3)],
) -> Vec<[u32; 4]> {
    if aabbs.is_empty() || shadow_map_size == 0 {
        return Vec::new();
    }
    let full = [0, 0, shadow_map_size, shadow_map_size];
    let size_f = shadow_map_size as f32;
    let mut rects: Vec<[u32; 4]> = Vec::new();
    for &(center, half) in aabbs {
        let mut min_u = f32::INFINITY;
        let mut max_u = f32::NEG_INFINITY;
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        for i in 0..8 {
            let sx = if i & 1 != 0 { 1.0 } else { -1.0 };
            let sy = if i & 2 != 0 { 1.0 } else { -1.0 };
            let sz = if i & 4 != 0 { 1.0 } else { -1.0 };
            let p = center + Vec3::new(sx * half.x, sy * half.y, sz * half.z);
            let clip = vp * p.extend(1.0);
            if !clip.is_finite() || clip.w <= 1e-4 {
                return vec![full];
            }
            let u = 0.5 + 0.5 * (clip.x / clip.w);
            let v = 0.5 - 0.5 * (clip.y / clip.w);
            min_u = min_u.min(u);
            max_u = max_u.max(u);
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        if !min_u.is_finite() || max_u <= 0.0 || min_u >= 1.0 || max_v <= 0.0 || min_v >= 1.0 {
            continue;
        }
        let x0 = ((min_u.clamp(0.0, 1.0) * size_f).floor() as u32).saturating_sub(4);
        let y0 = ((min_v.clamp(0.0, 1.0) * size_f).floor() as u32).saturating_sub(4);
        let x1 = (((max_u.clamp(0.0, 1.0) * size_f).ceil() as u32).saturating_add(4))
            .min(shadow_map_size);
        let y1 = (((max_v.clamp(0.0, 1.0) * size_f).ceil() as u32).saturating_add(4))
            .min(shadow_map_size);
        let rect = [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)];
        if rect[2] == 0 || rect[3] == 0 {
            continue;
        }
        // Merge overlapping or adjacent rects to keep scissor restore draws minimal.
        let mut merged = false;
        for existing in &mut rects {
            let ex0 = existing[0];
            let ey0 = existing[1];
            let ex1 = ex0 + existing[2];
            let ey1 = ey0 + existing[3];
            let rx0 = rect[0];
            let ry0 = rect[1];
            let rx1 = rx0 + rect[2];
            let ry1 = ry0 + rect[3];
            if rx0 <= ex1 + 8 && rx1 + 8 >= ex0 && ry0 <= ey1 + 8 && ry1 + 8 >= ey0 {
                let nx0 = ex0.min(rx0);
                let ny0 = ey0.min(ry0);
                let nx1 = ex1.max(rx1);
                let ny1 = ey1.max(ry1);
                *existing = [nx0, ny0, nx1 - nx0, ny1 - ny0];
                merged = true;
                break;
            }
        }
        if !merged {
            rects.push(rect);
        }
    }
    rects
}

/// Transform a local-space AABB `(center, half)` by an affine matrix into a tight world-space AABB.
fn world_aabb(model: Mat4, local_center: Vec3, local_half: Vec3) -> (Vec3, Vec3) {
    let center = model.transform_point3(local_center);
    let half = model.x_axis.truncate().abs() * local_half.x
        + model.y_axis.truncate().abs() * local_half.y
        + model.z_axis.truncate().abs() * local_half.z;
    (center, half)
}

/// Project a bounded horizontal reflection volume into clip space via exact 6-face
/// Sutherland-Hodgman clipping, returning the conservative padded capture scissor rect
/// and matching tightened reflection sub-frustum.
fn compute_planar_capture(
    plane: kardyn_core::PlanarReflection,
    camera_pos: Vec3,
    view_proj: Mat4,
    inv_view_proj: Mat4,
    mirror_vp: Mat4,
    capture_size: (u32, u32),
) -> Option<PlanarCapture> {
    let (cw, ch) = capture_size;
    let center = Vec3::from_array(plane.center);
    let half = Vec3::from_array(plane.half_extents);
    if !plane.strength.is_finite()
        || plane.strength <= 0.0
        || !plane.ripple.is_finite()
        || !center.is_finite()
        || !half.is_finite()
        || half.min_element() < 0.0
        || cw == 0
        || ch == 0
        || camera_pos.y <= plane.center[1] + plane.half_extents[1]
    {
        return None;
    }
    let corners: [glam::Vec4; 8] = std::array::from_fn(|i| {
        let sx = if i & 1 != 0 { 1.0 } else { -1.0 };
        let sy = if i & 2 != 0 { 1.0 } else { -1.0 };
        let sz = if i & 4 != 0 { 1.0 } else { -1.0 };
        let p = center + Vec3::new(sx * half.x, sy * half.y, sz * half.z);
        view_proj * p.extend(1.0)
    });
    const FACES: [[usize; 4]; 6] = [
        [0, 1, 3, 2],
        [4, 6, 7, 5],
        [0, 2, 6, 4],
        [1, 5, 7, 3],
        [0, 4, 5, 1],
        [2, 3, 7, 6],
    ];
    let eval_plane = |plane_idx: usize, v: glam::Vec4| -> f32 {
        match plane_idx {
            0 => v.x + v.w, // left
            1 => v.w - v.x, // right
            2 => v.y + v.w, // bottom
            3 => v.w - v.y, // top
            4 => v.z,       // near (WebGPU z >= 0)
            _ => v.w - v.z, // far  (WebGPU z <= w)
        }
    };

    let mut min_nx = f32::INFINITY;
    let mut max_nx = f32::NEG_INFINITY;
    let mut min_ny = f32::INFINITY;
    let mut max_ny = f32::NEG_INFINITY;

    let mut poly = [glam::Vec4::ZERO; 12];
    let mut next = [glam::Vec4::ZERO; 12];
    for face in FACES {
        let mut len = 4usize;
        for (dst, &idx) in poly[..4].iter_mut().zip(&face) {
            *dst = corners[idx];
        }
        for plane_idx in 0..6 {
            if len == 0 {
                break;
            }
            let mut next_len = 0usize;
            for i in 0..len {
                let a = poly[i];
                let b = poly[(i + 1) % len];
                let da = eval_plane(plane_idx, a);
                let db = eval_plane(plane_idx, b);
                let in_a = da >= 0.0;
                let in_b = db >= 0.0;
                if in_a && next_len < next.len() {
                    next[next_len] = a;
                    next_len += 1;
                }
                if in_a != in_b && next_len < next.len() {
                    let denom = da - db;
                    let t = if denom.abs() > 1e-12 {
                        (da / denom).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    next[next_len] = a + (b - a) * t;
                    next_len += 1;
                }
            }
            poly[..next_len].copy_from_slice(&next[..next_len]);
            len = next_len;
        }
        for &v in &poly[..len] {
            if v.w > 1e-6 {
                let nx = (v.x / v.w).clamp(-1.0, 1.0);
                let ny = (v.y / v.w).clamp(-1.0, 1.0);
                min_nx = min_nx.min(nx);
                max_nx = max_nx.max(nx);
                min_ny = min_ny.min(ny);
                max_ny = max_ny.max(ny);
            }
        }
    }

    if !min_nx.is_finite() {
        // Fallback: if the entire view frustum lies strictly inside the receiver box,
        // no box face intersects the frustum, so probe the near-plane center.
        let near_world = inv_view_proj * glam::Vec4::new(0.0, 0.0, 0.0, 1.0);
        if near_world.w.abs() > 1e-6 {
            let p = near_world.truncate() / near_world.w;
            if (p - center).abs().cmple(half).all() {
                min_nx = -1.0;
                max_nx = 1.0;
                min_ny = -1.0;
                max_ny = 1.0;
            } else {
                return None;
            }
        } else {
            return None;
        }
    }

    // Main-pass screen UV is (0.5 + 0.5*nx, 0.5 - 0.5*ny), and the receiver reads
    // capture UV (u, 1 - v) + drift = (0.5 + 0.5*nx, 0.5 + 0.5*ny) + drift.
    // Max drift per axis is |sin + 25*n.xz| * |ripple| <= 26 * |ripple|.
    // Add 2 capture texels for bilinear footprint and subpixel edge coverage.
    let ripple = plane.ripple.abs();
    let pad_u = 26.0 * ripple + 2.0 / cw as f32;
    let pad_v = 26.0 * ripple + 2.0 / ch as f32;
    let u0 = (0.5 + 0.5 * min_nx - pad_u).clamp(0.0, 1.0);
    let u1 = (0.5 + 0.5 * max_nx + pad_u).clamp(0.0, 1.0);
    let v0 = (0.5 + 0.5 * min_ny - pad_v).clamp(0.0, 1.0);
    let v1 = (0.5 + 0.5 * max_ny + pad_v).clamp(0.0, 1.0);
    let x0 = (u0 * cw as f32).floor().clamp(0.0, cw as f32) as u32;
    let y0 = (v0 * ch as f32).floor().clamp(0.0, ch as f32) as u32;
    let x1 = (u1 * cw as f32).ceil().clamp(0.0, cw as f32) as u32;
    let y1 = (v1 * ch as f32).ceil().clamp(0.0, ch as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }

    let mx0 = 2.0 * (x0 as f32 / cw as f32) - 1.0;
    let mx1 = 2.0 * (x1 as f32 / cw as f32) - 1.0;
    let my0 = 1.0 - 2.0 * (y1 as f32 / ch as f32);
    let my1 = 1.0 - 2.0 * (y0 as f32 / ch as f32);
    Some(PlanarCapture {
        scissor: [x0, y0, x1 - x0, y1 - y0],
        frustum: Frustum::from_view_proj_subrect(mirror_vp, mx0, mx1, my0, my1),
        plane_y: plane.center[1],
        center,
        half_extents: half,
    })
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PostUniforms {
    params0: [f32; 4], // exposure, bloom_intensity, bloom_threshold, tonemap
    params1: [f32; 4], // blur_dir_x, blur_dir_y, 0, 0
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialUniforms {
    emissive_and_normal_scale: [f32; 4],
    alpha_params: [f32; 4], // alpha_cutoff, alpha_mode (0/1/2), double_sided, camera_space
    pbr_factors: [f32; 4],  // metallic_scale, roughness_scale, has_normal_tex, has_mr_tex
    tex_flags: [f32; 4],    // has_albedo_tex, has_emissive_tex, 0, 0
}

const PRIM_BOX_KEY: &str = "__prim_box";
const PRIM_SPHERE_KEY: &str = "__prim_sphere";
const MAX_MATERIAL_BGS: usize = 2048;

#[derive(Default)]
struct SceneBuildScratch {
    opaque_batch_pool: Vec<MeshBatch>,
    instanced_vec_pool: Vec<Vec<(Visibility, InstanceRaw)>>,
    occluders: Vec<occlusion::Occluder>,
    debug_verts: Vec<DebugVertex>,
    skinned_instances: Vec<SkinnedInstanceRaw>,
}

impl SceneBuildScratch {
    fn take_batch(&mut self, material_key: MaterialKey, cast_shadow: bool) -> MeshBatch {
        if let Some(mut b) = self.opaque_batch_pool.pop() {
            b.material_key = material_key;
            b.cast_shadow = cast_shadow;
            b.vertices.clear();
            b.indices.clear();
            b
        } else {
            MeshBatch::new(material_key, cast_shadow)
        }
    }

    fn recycle_batch(&mut self, mut batch: MeshBatch) {
        if self.opaque_batch_pool.len() >= 64 {
            return;
        }
        batch.vertices.clear();
        batch.indices.clear();
        if batch.vertices.capacity() > 131_072 {
            batch.vertices.shrink_to(131_072);
        }
        if batch.indices.capacity() > 262_144 {
            batch.indices.shrink_to(262_144);
        }
        batch.material_key = MaterialKey::default();
        self.opaque_batch_pool.push(batch);
    }

    fn take_instance_vec(&mut self) -> Vec<(Visibility, InstanceRaw)> {
        if let Some(mut v) = self.instanced_vec_pool.pop() {
            v.clear();
            v
        } else {
            Vec::new()
        }
    }

    fn recycle_instance_vec(&mut self, mut v: Vec<(Visibility, InstanceRaw)>) {
        if self.instanced_vec_pool.len() >= 128 {
            return;
        }
        v.clear();
        if v.capacity() > 65_536 {
            v.shrink_to(65_536);
        }
        self.instanced_vec_pool.push(v);
    }
}

/// Grow-only persistent GPU vertex/index buffer slot reused across frames.
struct DynamicBatchBuffer {
    vb: wgpu::Buffer,
    vb_cap: u64,
    ib: wgpu::Buffer,
    ib_cap: u64,
}

impl DynamicBatchBuffer {
    fn new(device: &wgpu::Device, vb_size: u64, ib_size: u64) -> Self {
        let vb_cap = vb_size.max(4096).next_power_of_two();
        let ib_cap = ib_size.max(2048).next_power_of_two();
        let vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-dynamic-vb"),
            size: vb_cap,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-dynamic-ib"),
            size: ib_cap,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            vb,
            vb_cap,
            ib,
            ib_cap,
        }
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, vbytes: &[u8], ibytes: &[u8]) {
        if vbytes.len() as u64 > self.vb_cap {
            self.vb_cap = (vbytes.len() as u64).next_power_of_two();
            self.vb = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kardyn-dynamic-vb"),
                size: self.vb_cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if ibytes.len() as u64 > self.ib_cap {
            self.ib_cap = (ibytes.len() as u64).next_power_of_two();
            self.ib = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kardyn-dynamic-ib"),
                size: self.ib_cap,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        queue.write_buffer(&self.vb, 0, vbytes);
        queue.write_buffer(&self.ib, 0, ibytes);
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    tint: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct SkinnedInstanceRaw {
    model: [[f32; 4]; 4],
    tint: [f32; 4],
    joint_offset: u32,
    _pad: [u32; 3],
}

struct StaticGpuMesh {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    index_count: u32,
    index_format: wgpu::IndexFormat,
}

impl StaticGpuMesh {
    fn upload(device: &wgpu::Device, label: &str, vertices: &[u8], indices: &[u32]) -> Self {
        let upload = |contents, usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let vb = upload(vertices, wgpu::BufferUsages::VERTEX);
        let (ib, index_format) = if indices.iter().all(|&i| u16::try_from(i).is_ok()) {
            let small: Vec<u16> = indices.iter().map(|&i| i as u16).collect();
            (
                upload(bytemuck::cast_slice(&small), wgpu::BufferUsages::INDEX),
                wgpu::IndexFormat::Uint16,
            )
        } else {
            (
                upload(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX),
                wgpu::IndexFormat::Uint32,
            )
        };
        Self {
            vb,
            ib,
            index_count: indices.len() as u32,
            index_format,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaskVertex {
    position: [f32; 3],
    uv: [f32; 2],
    alpha: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SkinnedShadowVertex {
    position: [f32; 3],
    joints: [u32; 4],
    weights: [f32; 4],
}

fn optimize_mesh_buffers<V: Pod + Zeroable>(
    vertices: &[V],
    indices: &[u32],
    reorder_triangles: bool,
) -> (Vec<V>, Vec<u32>) {
    let mut opt_indices = indices.to_vec();
    if opt_indices.len() < 3 || !opt_indices.len().is_multiple_of(3) || vertices.is_empty() {
        return (vertices.to_vec(), opt_indices);
    }
    if reorder_triangles {
        let mut vcache_indices = vec![0u32; opt_indices.len()];
        if meshoptimizer::optimize_vertex_cache(
            &mut vcache_indices,
            &opt_indices,
            opt_indices.len(),
            vertices.len(),
        )
        .is_ok()
        {
            opt_indices = vcache_indices;
        }
    }
    let mut opt_vertices = vec![V::zeroed(); vertices.len()];
    let index_count = opt_indices.len();
    if let Ok(unique) = meshoptimizer::optimize_vertex_fetch(
        bytemuck::cast_slice_mut(&mut opt_vertices),
        &mut opt_indices,
        index_count,
        bytemuck::cast_slice(vertices),
        vertices.len(),
        std::mem::size_of::<V>(),
    ) {
        opt_vertices.truncate(unique);
        return (opt_vertices, opt_indices);
    }
    (vertices.to_vec(), opt_indices)
}

// Depth passes need only positions. Weld the vertices split by UV seams,
// tangent frames and hard normals once, when uploading a rigid section.
fn shadow_geometry(section: &MeshSection) -> (Vec<[f32; 3]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut remap = HashMap::new();
    let indices: Vec<u32> = section
        .indices
        .iter()
        .map(|&i| {
            let p = section.vertices[i as usize].position;
            *remap.entry(p.map(f32::to_bits)).or_insert_with(|| {
                positions.push(p);
                (positions.len() - 1) as u32
            })
        })
        .collect();
    (positions, indices)
}

fn mask_geometry(section: &MeshSection) -> (Vec<MaskVertex>, Vec<u32>) {
    let mut verts = Vec::new();
    let mut remap = HashMap::new();
    let indices: Vec<u32> = section
        .indices
        .iter()
        .map(|&i| {
            let v = section.vertices[i as usize];
            let key = (
                v.position.map(f32::to_bits),
                v.uv.map(f32::to_bits),
                v.color[3].to_bits(),
            );
            *remap.entry(key).or_insert_with(|| {
                verts.push(MaskVertex {
                    position: v.position,
                    uv: v.uv,
                    alpha: v.color[3],
                });
                (verts.len() - 1) as u32
            })
        })
        .collect();
    optimize_mesh_buffers(&verts, &indices, true)
}

fn skinned_shadow_geometry(
    section: &assets::SkinnedMeshSection,
) -> (Vec<SkinnedShadowVertex>, Vec<u32>) {
    let mut verts = Vec::new();
    let mut remap = HashMap::new();
    let indices: Vec<u32> = section
        .indices
        .iter()
        .map(|&i| {
            let v = section.vertices[i as usize];
            let key = (
                v.position.map(f32::to_bits),
                v.joints,
                v.weights.map(f32::to_bits),
            );
            *remap.entry(key).or_insert_with(|| {
                verts.push(SkinnedShadowVertex {
                    position: v.position,
                    joints: v.joints,
                    weights: v.weights,
                });
                (verts.len() - 1) as u32
            })
        })
        .collect();
    optimize_mesh_buffers(&verts, &indices, true)
}

// Ordered opaque-first so Early-Z solids populate depth before alpha-masked foliage.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SurfaceKind {
    Solid,
    TwoSidedSolid,
    General,
}

type RigidKey = (String, usize, bool);

struct RigidGpuMesh {
    surface: StaticGpuMesh,
    shadow: StaticGpuMesh,
    mask: Option<StaticGpuMesh>,
}

impl RigidGpuMesh {
    fn upload(device: &wgpu::Device, section: &MeshSection) -> Self {
        let (raw_positions, raw_indices) = shadow_geometry(section);
        let (positions, indices) = optimize_mesh_buffers(&raw_positions, &raw_indices, true);
        // Preserve original triangle order on rigid surface meshes to avoid coplanar
        // tie-breaking changes, while still linearizing vertex fetches.
        let (surf_verts, surf_indices) =
            optimize_mesh_buffers(&section.vertices, &section.indices, false);
        let mask = (section.alpha_mode == AlphaMode::Mask).then(|| {
            let (mask_verts, mask_indices) = mask_geometry(section);
            StaticGpuMesh::upload(
                device,
                "kardyn-depth-mask",
                bytemuck::cast_slice(&mask_verts),
                &mask_indices,
            )
        });
        Self {
            surface: StaticGpuMesh::upload(
                device,
                "kardyn-surface",
                bytemuck::cast_slice(&surf_verts),
                &surf_indices,
            ),
            shadow: StaticGpuMesh::upload(
                device,
                "kardyn-depth",
                bytemuck::cast_slice(&positions),
                &indices,
            ),
            mask,
        }
    }
}

struct SkinnedGpuMesh {
    surface: StaticGpuMesh,
    shadow: StaticGpuMesh,
}

impl SkinnedGpuMesh {
    fn upload(device: &wgpu::Device, section: &assets::SkinnedMeshSection) -> Self {
        let (surf_verts, surf_indices) =
            optimize_mesh_buffers(&section.vertices, &section.indices, true);
        let (shad_verts, shad_indices) = skinned_shadow_geometry(section);
        Self {
            surface: StaticGpuMesh::upload(
                device,
                "kardyn-skinned",
                bytemuck::cast_slice(&surf_verts),
                &surf_indices,
            ),
            shadow: StaticGpuMesh::upload(
                device,
                "kardyn-skinned-depth",
                bytemuck::cast_slice(&shad_verts),
                &shad_indices,
            ),
        }
    }
}

struct CaptureColorPipelines {
    main: wgpu::RenderPipeline,
    solid_clip: wgpu::RenderPipeline,
    solid_noclip: wgpu::RenderPipeline,
    two_sided_clip: wgpu::RenderPipeline,
    two_sided_noclip: wgpu::RenderPipeline,
    general_clip: wgpu::RenderPipeline,
    general_noclip: wgpu::RenderPipeline,
    skinned: wgpu::RenderPipeline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EnvCacheKey {
    Default,
    Procedural([u32; 3], [u32; 3]),
    File(String, u64),
}

/// Shared GPU pipeline, persistent uniform & vertex buffers, 3-layer CSM + spotlight shadow array,
/// equirectangular prefiltered IBL skybox, SSAO, MSAA targets, retained static + GPU-skinned mesh
/// caches, and canonical-path texture cache.
pub(crate) struct RenderCore {
    instance_stats: InstanceStats,
    reference_mode: bool,
    instance_scratch: Vec<InstanceRaw>,
    previous_instances: Vec<InstanceRaw>,
    scene_scratch: SceneBuildScratch,
    samples: u32,
    shadow_signatures: [Option<u64>; 3],
    shadow_static_signatures: [Option<u64>; 3],
    shadow_prev_rigid_signatures: [Option<u64>; 3],
    shadow_dirty_rects: [Vec<[u32; 4]>; 3],
    shadow_static_tex: Option<wgpu::Texture>,
    shadow_static_layer_views: Option<[wgpu::TextureView; 3]>,
    shadow_static_restore_bgs: Option<[wgpu::BindGroup; 3]>,
    shadow_restore_bgl: wgpu::BindGroupLayout,
    shadow_restore_pipeline: wgpu::RenderPipeline,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    shadow_pipeline: wgpu::RenderPipeline,
    instanced_shadow_pipeline: wgpu::RenderPipeline,
    instanced_solid_shadow_pipeline: wgpu::RenderPipeline,
    skinned_shadow_pipeline: wgpu::RenderPipeline,
    shadow_array_view: wgpu::TextureView,
    shadow_layer_views: [wgpu::TextureView; 3],
    shadow_sampler: wgpu::Sampler,
    shadow_ubufs: [wgpu::Buffer; 3],
    shadow_bgs: [wgpu::BindGroup; 3],
    main_pipeline: wgpu::RenderPipeline,
    main_hdr_pipeline: wgpu::RenderPipeline,
    transparent_main_pipeline: wgpu::RenderPipeline,
    transparent_hdr_pipeline: wgpu::RenderPipeline,
    instanced_main_pipeline: wgpu::RenderPipeline,
    instanced_hdr_pipeline: wgpu::RenderPipeline,
    solid_hdr_pipeline: wgpu::RenderPipeline,
    solid_pipeline: wgpu::RenderPipeline,
    two_sided_hdr_pipeline: wgpu::RenderPipeline,
    two_sided_pipeline: wgpu::RenderPipeline,
    capture_direct: CaptureColorPipelines,
    capture_prepass: CaptureColorPipelines,
    depth_main_pipeline: wgpu::RenderPipeline,
    depth_solid_pipeline: wgpu::RenderPipeline,
    depth_two_sided_pipeline: wgpu::RenderPipeline,
    depth_mask_pipeline: wgpu::RenderPipeline,
    depth_mask_surface_pipeline: wgpu::RenderPipeline,
    depth_skinned_pipeline: wgpu::RenderPipeline,
    depth_skinned_mask_pipeline: wgpu::RenderPipeline,
    depth_capture_solid_noclip_pipeline: wgpu::RenderPipeline,
    depth_capture_two_sided_noclip_pipeline: wgpu::RenderPipeline,
    depth_capture_solid_clip_pipeline: wgpu::RenderPipeline,
    depth_capture_two_sided_clip_pipeline: wgpu::RenderPipeline,
    depth_capture_mask_pipeline: wgpu::RenderPipeline,
    depth_capture_mask_noclip_pipeline: wgpu::RenderPipeline,
    depth_capture_mask_noclip_surface_pipeline: wgpu::RenderPipeline,
    depth_capture_main_pipeline: wgpu::RenderPipeline,
    depth_capture_skinned_pipeline: wgpu::RenderPipeline,
    instanced_transparent_main_pipeline: wgpu::RenderPipeline,
    instanced_transparent_hdr_pipeline: wgpu::RenderPipeline,
    skinned_main_pipeline: wgpu::RenderPipeline,
    skinned_solid_hdr_pipeline: wgpu::RenderPipeline,
    skinned_hdr_pipeline: wgpu::RenderPipeline,
    skinned_transparent_main_pipeline: wgpu::RenderPipeline,
    skinned_transparent_hdr_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    sky_hdr_pipeline: wgpu::RenderPipeline,
    sky_capture_hdr_pipeline: wgpu::RenderPipeline,
    debug_pipeline: wgpu::RenderPipeline,
    debug_hdr_pipeline: wgpu::RenderPipeline,
    hud_pipeline: wgpu::RenderPipeline,
    hud_final_pipeline: wgpu::RenderPipeline,
    hud_atlas_bgl: wgpu::BindGroupLayout,
    hud_atlas_sampler: wgpu::Sampler,
    hud_atlas_bg: wgpu::BindGroup,
    hud_atlas_tex: wgpu::Texture,
    font_stamp: Option<assets::AssetStamp>,
    font_atlas: FontAtlas,
    ssao_bgl: wgpu::BindGroupLayout,
    ssao_pipeline: wgpu::RenderPipeline,
    ssao_depth_resolve_bgl: Option<wgpu::BindGroupLayout>,
    ssao_depth_resolve_pipeline: Option<wgpu::RenderPipeline>,
    ssao_ubuf: wgpu::Buffer,
    post_bgl: wgpu::BindGroupLayout,
    post_sampler: wgpu::Sampler,
    post_bright_pipeline: wgpu::RenderPipeline,
    post_blur_pipeline: wgpu::RenderPipeline,
    ao_blur: wgpu::RenderPipeline,
    post_composite_pipeline: wgpu::RenderPipeline,
    post_ubuf_extract: wgpu::Buffer,
    post_ubuf_blur_h: wgpu::Buffer,
    post_ubuf_blur_v: wgpu::Buffer,
    post_ubuf_comp: wgpu::Buffer,
    main_frame_bgl: wgpu::BindGroupLayout,
    main_ubuf: wgpu::Buffer,
    cluster_buf: wgpu::Buffer,
    cluster_scratch: Vec<[u32; 2]>,
    mirror: Option<MirrorTargets>,
    default_main_frame_bg: wgpu::BindGroup,
    main_frame_bg: wgpu::BindGroup,
    env_sampler: wgpu::Sampler,
    default_env_view: wgpu::TextureView,
    env_view: wgpu::TextureView,
    env_cache_key: EnvCacheKey,
    skin_bgl: wgpu::BindGroupLayout,
    joint_buf: wgpu::Buffer,
    joint_cap: u64,
    skin_bg: wgpu::BindGroup,
    material_bgl: wgpu::BindGroupLayout,
    albedo_sampler: wgpu::Sampler,
    pbr_sampler: wgpu::Sampler,
    white_albedo_view: wgpu::TextureView,
    flat_normal_view: wgpu::TextureView,
    white_mr_view: wgpu::TextureView,
    default_material_bg: wgpu::BindGroup,
    gpu_srgb_textures: HashMap<String, (u64, wgpu::TextureView)>,
    gpu_linear_textures: HashMap<String, (u64, wgpu::TextureView)>,
    material_bgs: HashMap<MaterialKey, (u64, wgpu::BindGroup)>,
    static_meshes: HashMap<RigidKey, (u64, RigidGpuMesh)>,
    static_skinned_meshes: HashMap<(String, usize), (u64, SkinnedGpuMesh)>,
    cached_heightfields: std::collections::HashSet<String>,
    instance_buf: wgpu::Buffer,
    instance_cap: u64,
    skinned_instance_buf: wgpu::Buffer,
    skinned_instance_cap: u64,
    batch_pool: Vec<DynamicBatchBuffer>,
    debug_buf: DynamicBatchBuffer,
    hud_buf: DynamicBatchBuffer,
    assets: AssetCache,
    streamer: Option<AssetStreamer>,
    #[cfg(test)]
    gpu_texture_upload_failures: usize,
    pub color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    quality: QualitySettings,
    resample_ubuf: wgpu::Buffer,
    msaa_color_view: Option<wgpu::TextureView>,
    msaa_depth_view: Option<wgpu::TextureView>,
    hdr_msaa_view: Option<wgpu::TextureView>,
    hdr_resolve_view: Option<wgpu::TextureView>,
    scaled_color_view: Option<wgpu::TextureView>,
    bloom_a_view: Option<wgpu::TextureView>,
    bloom_b_view: Option<wgpu::TextureView>,
    ssao_a_view: Option<wgpu::TextureView>,
    ssao_b_view: Option<wgpu::TextureView>,
    ssao_depth_view: Option<wgpu::TextureView>,
    ssao_depth_resolve_bg: Option<wgpu::BindGroup>,
    ssao_bg: Option<wgpu::BindGroup>,
    post_bg_extract: Option<wgpu::BindGroup>,
    post_bg_blur_h: Option<wgpu::BindGroup>,
    post_bg_blur_v: Option<wgpu::BindGroup>,
    post_bg_ssao_h: Option<wgpu::BindGroup>,
    post_bg_ssao_v: Option<wgpu::BindGroup>,
    post_bg_comp: Option<wgpu::BindGroup>,
    post_bg_resample: Option<wgpu::BindGroup>,
    ssao_cleared_white: bool,
    bloom_cleared_black: bool,
    cached_size: (u32, u32),
    profiler: profiler::RenderProfiler,
    pub(crate) shader_cache_diagnostics: ShaderCacheDiagnostics,
}

impl RenderCore {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        color_format: wgpu::TextureFormat,
    ) -> Self {
        Self::with_quality(device, queue, color_format, QualitySettings::core_default())
    }

    pub fn with_quality(
        device: wgpu::Device,
        queue: wgpu::Queue,
        color_format: wgpu::TextureFormat,
        quality: QualitySettings,
    ) -> Self {
        let mut quality = quality.sanitized();
        let max_tex_dim = device.limits().max_texture_dimension_2d.max(1);
        quality.shadow_map_size = quality.shadow_map_size.min(max_tex_dim);
        // Select once per device. Pipelines and targets must agree for every pass.
        let samples = quality.sample_count();
        let shadow_map_size = quality.shadow_map_size;
        let depth_format = wgpu::TextureFormat::Depth32Float;

        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-shadow-array"),
            size: wgpu::Extent3d {
                width: shadow_map_size,
                height: shadow_map_size,
                depth_or_array_layers: 3,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let shadow_array_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("kardyn-shadow-array-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(3),
            ..Default::default()
        });
        let shadow_layer_views = std::array::from_fn(|layer| {
            shadow_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("kardyn-shadow-layer-view"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer as u32,
                array_layer_count: Some(1),
                ..Default::default()
            })
        });

        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kardyn-shadow-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        let albedo_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kardyn-albedo-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let pbr_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kardyn-pbr-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let env_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kardyn-env-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-shadow-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let shadow_restore_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("kardyn-shadow-restore-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });

        let skin_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-skin-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let main_frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-main-frame-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-material-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 56,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let shadow_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            }],
        };

        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 9,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 10,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let shadow_instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 9,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let skinned_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SkinnedVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 56,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 72,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Uint32x4,
                },
                wgpu::VertexAttribute {
                    offset: 88,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let skinned_shadow_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SkinnedShadowVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Uint32x4,
                },
                wgpu::VertexAttribute {
                    offset: 28,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let skinned_instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SkinnedInstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 9,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 10,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 11,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 12,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 80,
                    shader_location: 13,
                    format: wgpu::VertexFormat::Uint32,
                },
            ],
        };

        let skinned_shadow_instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SkinnedInstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 9,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 10,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 11,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 80,
                    shader_location: 13,
                    format: wgpu::VertexFormat::Uint32,
                },
            ],
        };

        let shader_cache = shader_cache::PipelineCacheSession::begin(&device);

        let shadow_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-shadow-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("shadow.wgsl").into()),
            },
        );
        let skinned_shadow_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-skinned-shadow-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("skinned_shadow.wgsl").into()),
            },
        );

        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("kardyn-shadow-layout"),
                bind_group_layouts: &[Some(&shadow_bgl)],
                immediate_size: 0,
            });
        let shadow_restore_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("kardyn-shadow-restore-layout"),
                bind_group_layouts: &[Some(&shadow_restore_bgl)],
                immediate_size: 0,
            });
        let shadow_restore_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-shadow-restore-pipeline"),
                layout: Some(&shadow_restore_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_shadow_restore"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_shadow_restore"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        let skinned_shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("kardyn-skinned-shadow-layout"),
                bind_group_layouts: &[Some(&shadow_bgl), Some(&skin_bgl)],
                immediate_size: 0,
            });

        let shadow_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-shadow-pipeline"),
                layout: Some(&shadow_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_shadow"),
                    buffers: &[Some(shadow_vertex_layout.clone())],
                    compilation_options: Default::default(),
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );

        let make_instanced_shadow = |label: &str, cull_mode: Option<wgpu::Face>| {
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&shadow_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shadow_shader,
                        entry_point: Some("vs_shadow_instanced"),
                        buffers: &[
                            Some(wgpu::VertexBufferLayout {
                                array_stride: std::mem::size_of::<[f32; 3]>() as u64,
                                ..shadow_vertex_layout.clone()
                            }),
                            Some(shadow_instance_layout.clone()),
                        ],
                        compilation_options: Default::default(),
                    },
                    fragment: None,
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState {
                            constant: 2,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        },
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let instanced_shadow_pipeline =
            make_instanced_shadow("kardyn-instanced-shadow-pipeline", None);
        let instanced_solid_shadow_pipeline = make_instanced_shadow(
            "kardyn-instanced-solid-shadow-pipeline",
            Some(wgpu::Face::Back),
        );

        let skinned_shadow_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-skinned-shadow-pipeline"),
                layout: Some(&skinned_shadow_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &skinned_shadow_shader,
                    entry_point: Some("vs_shadow_skinned"),
                    buffers: &[
                        Some(skinned_shadow_vertex_layout.clone()),
                        Some(skinned_shadow_instance_layout),
                    ],
                    compilation_options: Default::default(),
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );

        let main_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-main-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
            },
        );
        let skinned_shader_src = format!(
            "{}\n{}",
            include_str!("shader.wgsl"),
            include_str!("skinned_vs.wgsl")
        );
        let skinned_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-skinned-shader"),
                source: wgpu::ShaderSource::Wgsl(skinned_shader_src.into()),
            },
        );

        let main_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-main-layout"),
            bind_group_layouts: &[Some(&main_frame_bgl), Some(&material_bgl)],
            immediate_size: 0,
        });
        let skinned_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("kardyn-skinned-layout"),
                bind_group_layouts: &[Some(&main_frame_bgl), Some(&material_bgl), Some(&skin_bgl)],
                immediate_size: 0,
            });

        let make_surface = |label: &str,
                            target_fmt: wgpu::TextureFormat,
                            instanced: bool,
                            depth_write: bool,
                            depth_compare: wgpu::CompareFunction,
                            kind: SurfaceKind,
                            capture_clip: bool,
                            sample_count: u32,
                            allow_blend: bool| {
            let solid = kind != SurfaceKind::General;
            let frag_entry = match (solid, capture_clip) {
                (true, false) => "fs_solid",
                (true, true) => "fs_capture_solid",
                (false, false) => "fs_main",
                (false, true) => "fs_capture_main",
            };
            // 3D opaque/mask instanced draws and planar capture draws always emit out_alpha = 1.0,
            // so skipping blend avoids unnecessary color-buffer readback on alpha-masked foliage.
            let enable_blend = !solid && !capture_clip && allow_blend;
            let bufs: Vec<Option<wgpu::VertexBufferLayout<'_>>> = if instanced {
                vec![Some(vertex_layout.clone()), Some(instance_layout.clone())]
            } else {
                vec![Some(vertex_layout.clone())]
            };
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&main_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &main_shader,
                        entry_point: Some(if instanced {
                            "vs_main_instanced"
                        } else {
                            "vs_main"
                        }),
                        buffers: &bufs,
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &main_shader,
                        entry_point: Some(frag_entry),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: target_fmt,
                            blend: enable_blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: (kind == SurfaceKind::Solid).then_some(wgpu::Face::Back),
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(depth_write),
                        depth_compare: Some(depth_compare),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: sample_count,
                        mask: !0,
                        alpha_to_coverage_enabled: false,
                    },
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let make_skinned_pipeline = |label: &str,
                                     target_fmt: wgpu::TextureFormat,
                                     depth_write: bool,
                                     depth_compare: wgpu::CompareFunction,
                                     frag_entry: &str,
                                     enable_blend: bool,
                                     sample_count: u32| {
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&skinned_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &skinned_shader,
                        entry_point: Some("vs_main_skinned"),
                        buffers: &[
                            Some(skinned_vertex_layout.clone()),
                            Some(skinned_instance_layout.clone()),
                        ],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &skinned_shader,
                        entry_point: Some(frag_entry),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: target_fmt,
                            blend: enable_blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: None,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(depth_write),
                        depth_compare: Some(depth_compare),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: sample_count,
                        mask: !0,
                        alpha_to_coverage_enabled: false,
                    },
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let hdr_format = wgpu::TextureFormat::Rgba16Float;
        let solid_hdr_pipeline = make_surface(
            "kardyn-solid-hdr",
            hdr_format,
            true,
            false,
            wgpu::CompareFunction::Equal,
            SurfaceKind::Solid,
            false,
            samples,
            false,
        );
        let solid_pipeline = make_surface(
            "kardyn-solid",
            color_format,
            true,
            true,
            wgpu::CompareFunction::LessEqual,
            SurfaceKind::Solid,
            false,
            samples,
            false,
        );
        let two_sided_hdr_pipeline = make_surface(
            "kardyn-two-sided-hdr",
            hdr_format,
            true,
            false,
            wgpu::CompareFunction::Equal,
            SurfaceKind::TwoSidedSolid,
            false,
            samples,
            false,
        );
        let two_sided_pipeline = make_surface(
            "kardyn-two-sided",
            color_format,
            true,
            true,
            wgpu::CompareFunction::LessEqual,
            SurfaceKind::TwoSidedSolid,
            false,
            samples,
            false,
        );
        let make_main_pipeline = |label: &str, format, instanced, depth_write| {
            make_surface(
                label,
                format,
                instanced,
                depth_write,
                wgpu::CompareFunction::LessEqual,
                SurfaceKind::General,
                false,
                samples,
                !instanced || !depth_write,
            )
        };
        let main_pipeline = make_main_pipeline("kardyn-main-pipeline", color_format, false, true);
        let main_hdr_pipeline = make_surface(
            "kardyn-main-hdr-pipeline",
            hdr_format,
            false,
            false,
            wgpu::CompareFunction::Equal,
            SurfaceKind::General,
            false,
            samples,
            true,
        );
        let transparent_main_pipeline = make_main_pipeline(
            "kardyn-transparent-main-pipeline",
            color_format,
            false,
            false,
        );
        let transparent_hdr_pipeline =
            make_main_pipeline("kardyn-transparent-hdr-pipeline", hdr_format, false, false);
        let instanced_main_pipeline =
            make_main_pipeline("kardyn-instanced-main-pipeline", color_format, true, true);
        let instanced_hdr_pipeline = make_surface(
            "kardyn-instanced-hdr-pipeline",
            hdr_format,
            true,
            false,
            wgpu::CompareFunction::Equal,
            SurfaceKind::General,
            false,
            samples,
            false,
        );
        let instanced_transparent_main_pipeline = make_main_pipeline(
            "kardyn-instanced-transparent-main-pipeline",
            color_format,
            true,
            false,
        );
        let instanced_transparent_hdr_pipeline = make_main_pipeline(
            "kardyn-instanced-transparent-hdr-pipeline",
            hdr_format,
            true,
            false,
        );
        let skinned_main_pipeline = make_skinned_pipeline(
            "kardyn-skinned-main-pipeline",
            color_format,
            true,
            wgpu::CompareFunction::LessEqual,
            "fs_main",
            false,
            samples,
        );
        let skinned_solid_hdr_pipeline = make_skinned_pipeline(
            "kardyn-skinned-solid-hdr-pipeline",
            hdr_format,
            false,
            wgpu::CompareFunction::Equal,
            "fs_solid",
            false,
            samples,
        );
        let skinned_hdr_pipeline = make_skinned_pipeline(
            "kardyn-skinned-hdr-pipeline",
            hdr_format,
            false,
            wgpu::CompareFunction::Equal,
            "fs_main",
            false,
            samples,
        );
        let skinned_transparent_main_pipeline = make_skinned_pipeline(
            "kardyn-skinned-transparent-main-pipeline",
            color_format,
            false,
            wgpu::CompareFunction::LessEqual,
            "fs_main",
            true,
            samples,
        );
        let skinned_transparent_hdr_pipeline = make_skinned_pipeline(
            "kardyn-skinned-transparent-hdr-pipeline",
            hdr_format,
            false,
            wgpu::CompareFunction::LessEqual,
            "fs_main",
            true,
            samples,
        );
        let make_capture_color = |prepass: bool| {
            let depth_write = !prepass;
            let cmp = if prepass {
                wgpu::CompareFunction::Equal
            } else {
                wgpu::CompareFunction::LessEqual
            };
            let suffix = if prepass { "prepass" } else { "direct" };
            CaptureColorPipelines {
                main: make_surface(
                    &format!("kardyn-main-capture-{suffix}"),
                    hdr_format,
                    false,
                    depth_write,
                    cmp,
                    SurfaceKind::General,
                    true,
                    1,
                    true,
                ),
                solid_clip: make_surface(
                    &format!("kardyn-solid-capture-clip-{suffix}"),
                    hdr_format,
                    true,
                    depth_write,
                    cmp,
                    SurfaceKind::Solid,
                    true,
                    1,
                    false,
                ),
                solid_noclip: make_surface(
                    &format!("kardyn-solid-capture-noclip-{suffix}"),
                    hdr_format,
                    true,
                    depth_write,
                    cmp,
                    SurfaceKind::Solid,
                    false,
                    1,
                    false,
                ),
                two_sided_clip: make_surface(
                    &format!("kardyn-two-sided-capture-clip-{suffix}"),
                    hdr_format,
                    true,
                    depth_write,
                    cmp,
                    SurfaceKind::TwoSidedSolid,
                    true,
                    1,
                    false,
                ),
                two_sided_noclip: make_surface(
                    &format!("kardyn-two-sided-capture-noclip-{suffix}"),
                    hdr_format,
                    true,
                    depth_write,
                    cmp,
                    SurfaceKind::TwoSidedSolid,
                    false,
                    1,
                    false,
                ),
                general_clip: make_surface(
                    &format!("kardyn-instanced-capture-clip-{suffix}"),
                    hdr_format,
                    true,
                    depth_write,
                    cmp,
                    SurfaceKind::General,
                    true,
                    1,
                    false,
                ),
                general_noclip: if prepass && samples == 1 {
                    instanced_hdr_pipeline.clone()
                } else {
                    make_surface(
                        &format!("kardyn-instanced-capture-noclip-{suffix}"),
                        hdr_format,
                        true,
                        depth_write,
                        cmp,
                        SurfaceKind::General,
                        false,
                        1,
                        false,
                    )
                },
                skinned: make_skinned_pipeline(
                    &format!("kardyn-skinned-capture-{suffix}"),
                    hdr_format,
                    depth_write,
                    cmp,
                    "fs_capture_main",
                    false,
                    1,
                ),
            }
        };
        let capture_direct = make_capture_color(false);
        let capture_prepass = make_capture_color(true);

        let depth_pos_layout = wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            }],
        };
        let depth_mask_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MaskVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 20,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        };
        let depth_mask_surface_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 44,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        };
        let depth_frame_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-depth-frame-layout"),
            bind_group_layouts: &[Some(&main_frame_bgl)],
            immediate_size: 0,
        });
        let make_depth_rigid = |label: &str, cull_mode: Option<wgpu::Face>| {
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&depth_frame_layout),
                    vertex: wgpu::VertexState {
                        module: &main_shader,
                        entry_point: Some("vs_depth_instanced"),
                        buffers: &[
                            Some(depth_pos_layout.clone()),
                            Some(shadow_instance_layout.clone()),
                        ],
                        compilation_options: Default::default(),
                    },
                    fragment: None,
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        mask: !0,
                        alpha_to_coverage_enabled: false,
                    },
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let depth_solid_pipeline =
            make_depth_rigid("kardyn-depth-solid-pipeline", Some(wgpu::Face::Back));
        let depth_two_sided_pipeline = make_depth_rigid("kardyn-depth-two-sided-pipeline", None);
        let make_depth_mask =
            |label: &str, vlayout: wgpu::VertexBufferLayout<'_>, sample_count: u32| {
                shader_cache.create_render_pipeline(
                    &device,
                    wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&main_pipeline_layout),
                        vertex: wgpu::VertexState {
                            module: &main_shader,
                            entry_point: Some("vs_depth_mask_instanced"),
                            buffers: &[Some(vlayout), Some(instance_layout.clone())],
                            compilation_options: Default::default(),
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &main_shader,
                            entry_point: Some("fs_depth_mask"),
                            targets: &[],
                            compilation_options: Default::default(),
                        }),
                        primitive: wgpu::PrimitiveState {
                            topology: wgpu::PrimitiveTopology::TriangleList,
                            strip_index_format: None,
                            front_face: wgpu::FrontFace::Ccw,
                            cull_mode: None,
                            polygon_mode: wgpu::PolygonMode::Fill,
                            unclipped_depth: false,
                            conservative: false,
                        },
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: depth_format,
                            depth_write_enabled: Some(true),
                            depth_compare: Some(wgpu::CompareFunction::LessEqual),
                            stencil: wgpu::StencilState::default(),
                            bias: wgpu::DepthBiasState::default(),
                        }),
                        multisample: wgpu::MultisampleState {
                            count: sample_count,
                            mask: !0,
                            alpha_to_coverage_enabled: false,
                        },
                        multiview_mask: None,
                        cache: None,
                    },
                )
            };
        let depth_mask_pipeline = make_depth_mask(
            "kardyn-depth-mask-pipeline",
            depth_mask_vertex_layout.clone(),
            samples,
        );
        let depth_mask_surface_pipeline = make_depth_mask(
            "kardyn-depth-mask-surface-pipeline",
            depth_mask_surface_vertex_layout.clone(),
            samples,
        );
        let depth_capture_mask_noclip_pipeline = if samples == 1 {
            depth_mask_pipeline.clone()
        } else {
            make_depth_mask(
                "kardyn-depth-capture-mask-noclip",
                depth_mask_vertex_layout,
                1,
            )
        };
        let depth_capture_mask_noclip_surface_pipeline = if samples == 1 {
            depth_mask_surface_pipeline.clone()
        } else {
            make_depth_mask(
                "kardyn-depth-capture-mask-noclip-surface",
                depth_mask_surface_vertex_layout,
                1,
            )
        };
        let depth_main_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-depth-main-pipeline"),
                layout: Some(&main_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &main_shader,
                    entry_point: Some("vs_depth_main"),
                    buffers: &[Some(vertex_layout.clone())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &main_shader,
                    entry_point: Some("fs_depth_main"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            },
        );
        let depth_skinned_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-depth-skinned-pipeline"),
                layout: Some(&skinned_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &skinned_shader,
                    entry_point: Some("vs_depth_skinned"),
                    buffers: &[
                        Some(skinned_shadow_vertex_layout),
                        Some(skinned_instance_layout.clone()),
                    ],
                    compilation_options: Default::default(),
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            },
        );
        let depth_skinned_mask_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-depth-skinned-mask-pipeline"),
                layout: Some(&skinned_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &skinned_shader,
                    entry_point: Some("vs_depth_mask_skinned"),
                    buffers: &[
                        Some(skinned_vertex_layout.clone()),
                        Some(skinned_instance_layout.clone()),
                    ],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &skinned_shader,
                    entry_point: Some("fs_depth_mask"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            },
        );
        let make_depth_capture_noclip = |label: &str, cull_mode: Option<wgpu::Face>| {
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&depth_frame_layout),
                    vertex: wgpu::VertexState {
                        module: &main_shader,
                        entry_point: Some("vs_depth_instanced"),
                        buffers: &[
                            Some(depth_pos_layout.clone()),
                            Some(shadow_instance_layout.clone()),
                        ],
                        compilation_options: Default::default(),
                    },
                    fragment: None,
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let depth_capture_solid_noclip_pipeline = if samples == 1 {
            depth_solid_pipeline.clone()
        } else {
            make_depth_capture_noclip("kardyn-depth-capture-solid-noclip", Some(wgpu::Face::Back))
        };
        let depth_capture_two_sided_noclip_pipeline = if samples == 1 {
            depth_two_sided_pipeline.clone()
        } else {
            make_depth_capture_noclip("kardyn-depth-capture-two-sided-noclip", None)
        };
        let make_depth_capture_clip = |label: &str,
                                       vs_entry: &str,
                                       fs_entry: &str,
                                       cull_mode: Option<wgpu::Face>,
                                       instanced: bool| {
            let bufs: Vec<Option<wgpu::VertexBufferLayout<'_>>> = if instanced {
                vec![Some(vertex_layout.clone()), Some(instance_layout.clone())]
            } else {
                vec![Some(vertex_layout.clone())]
            };
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&main_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &main_shader,
                        entry_point: Some(vs_entry),
                        buffers: &bufs,
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &main_shader,
                        entry_point: Some(fs_entry),
                        targets: &[],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let depth_capture_solid_clip_pipeline = make_depth_capture_clip(
            "kardyn-depth-capture-solid-clip",
            "vs_depth_capture_instanced",
            "fs_depth_capture_solid",
            Some(wgpu::Face::Back),
            true,
        );
        let depth_capture_two_sided_clip_pipeline = make_depth_capture_clip(
            "kardyn-depth-capture-two-sided-clip",
            "vs_depth_capture_instanced",
            "fs_depth_capture_solid",
            None,
            true,
        );
        let depth_capture_mask_pipeline = make_depth_capture_clip(
            "kardyn-depth-capture-mask",
            "vs_depth_capture_mask_instanced",
            "fs_depth_capture_mask",
            None,
            true,
        );
        let depth_capture_main_pipeline = make_depth_capture_clip(
            "kardyn-depth-capture-main",
            "vs_main",
            "fs_depth_capture_main",
            None,
            false,
        );
        let depth_capture_skinned_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-depth-capture-skinned"),
                layout: Some(&skinned_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &skinned_shader,
                    entry_point: Some("vs_depth_capture_skinned"),
                    buffers: &[
                        Some(skinned_vertex_layout.clone()),
                        Some(skinned_instance_layout.clone()),
                    ],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &skinned_shader,
                    entry_point: Some("fs_depth_capture_mask"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );

        // True 3D equirectangular skybox dome pipelines (rendered before scene geometry without writing depth).
        let sky_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-sky-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("sky.wgsl").into()),
            },
        );
        let sky_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-sky-layout"),
            bind_group_layouts: &[Some(&main_frame_bgl)],
            immediate_size: 0,
        });
        let make_sky_pipeline =
            |label: &str, target_fmt: wgpu::TextureFormat, sample_count: u32| {
                shader_cache.create_render_pipeline(
                    &device,
                    wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&sky_pipeline_layout),
                        vertex: wgpu::VertexState {
                            module: &sky_shader,
                            entry_point: Some("vs_sky"),
                            buffers: &[],
                            compilation_options: Default::default(),
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &sky_shader,
                            entry_point: Some("fs_sky"),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: target_fmt,
                                blend: None,
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                            compilation_options: Default::default(),
                        }),
                        primitive: wgpu::PrimitiveState {
                            topology: wgpu::PrimitiveTopology::TriangleList,
                            strip_index_format: None,
                            front_face: wgpu::FrontFace::Ccw,
                            cull_mode: None,
                            polygon_mode: wgpu::PolygonMode::Fill,
                            unclipped_depth: false,
                            conservative: false,
                        },
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: depth_format,
                            depth_write_enabled: Some(false),
                            depth_compare: Some(wgpu::CompareFunction::LessEqual),
                            stencil: wgpu::StencilState::default(),
                            bias: wgpu::DepthBiasState::default(),
                        }),
                        multisample: wgpu::MultisampleState {
                            count: sample_count,
                            mask: !0,
                            alpha_to_coverage_enabled: false,
                        },
                        multiview_mask: None,
                        cache: None,
                    },
                )
            };
        let sky_pipeline = make_sky_pipeline("kardyn-sky-pipeline", color_format, samples);
        let sky_hdr_pipeline = make_sky_pipeline("kardyn-sky-hdr-pipeline", hdr_format, samples);
        let sky_capture_hdr_pipeline = if samples == 1 {
            sky_hdr_pipeline.clone()
        } else {
            make_sky_pipeline("kardyn-sky-capture-hdr-pipeline", hdr_format, 1)
        };

        let debug_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-debug-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("debug.wgsl").into()),
            },
        );
        let debug_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("kardyn-debug-layout"),
                bind_group_layouts: &[Some(&main_frame_bgl)],
                immediate_size: 0,
            });
        let debug_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<DebugVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };
        let make_debug_pipeline = |label: &str, target_fmt: wgpu::TextureFormat| {
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&debug_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &debug_shader,
                        entry_point: Some("vs_debug"),
                        buffers: &[Some(debug_vertex_layout.clone())],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &debug_shader,
                        entry_point: Some("fs_debug"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: target_fmt,
                            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::LineList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: None,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        mask: !0,
                        alpha_to_coverage_enabled: false,
                    },
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let debug_pipeline = make_debug_pipeline("kardyn-debug-pipeline", color_format);
        let debug_hdr_pipeline = make_debug_pipeline("kardyn-debug-hdr-pipeline", hdr_format);
        let debug_buf = DynamicBatchBuffer::new(&device, 4096, 64);

        let font_atlas = FontAtlas::embedded_default();
        let hud_atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kardyn-hud-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let hud_atlas_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-hud-atlas-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let (hud_atlas_tex, hud_atlas_bg) = create_hud_atlas_resources(
            &device,
            &queue,
            &hud_atlas_bgl,
            &hud_atlas_sampler,
            &font_atlas,
        );

        let hud_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-hud-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("hud.wgsl").into()),
            },
        );
        let hud_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-hud-layout"),
            bind_group_layouts: &[Some(&hud_atlas_bgl)],
            immediate_size: 0,
        });
        let hud_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<HudVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 8,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
            ],
        };
        let make_hud_pipeline =
            |label: &str, target_fmt: wgpu::TextureFormat, samples: u32, with_depth: bool| {
                shader_cache.create_render_pipeline(
                    &device,
                    wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&hud_pipeline_layout),
                        vertex: wgpu::VertexState {
                            module: &hud_shader,
                            entry_point: Some("vs_hud"),
                            buffers: &[Some(hud_vertex_layout.clone())],
                            compilation_options: Default::default(),
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &hud_shader,
                            entry_point: Some("fs_hud"),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: target_fmt,
                                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                            compilation_options: Default::default(),
                        }),
                        primitive: wgpu::PrimitiveState {
                            topology: wgpu::PrimitiveTopology::TriangleList,
                            strip_index_format: None,
                            front_face: wgpu::FrontFace::Ccw,
                            cull_mode: None,
                            polygon_mode: wgpu::PolygonMode::Fill,
                            unclipped_depth: false,
                            conservative: false,
                        },
                        depth_stencil: with_depth.then_some(wgpu::DepthStencilState {
                            format: depth_format,
                            depth_write_enabled: Some(false),
                            depth_compare: Some(wgpu::CompareFunction::Always),
                            stencil: wgpu::StencilState::default(),
                            bias: wgpu::DepthBiasState::default(),
                        }),
                        multisample: wgpu::MultisampleState {
                            count: samples,
                            mask: !0,
                            alpha_to_coverage_enabled: false,
                        },
                        multiview_mask: None,
                        cache: None,
                    },
                )
            };
        let hud_pipeline = make_hud_pipeline("kardyn-hud-pipeline", color_format, samples, true);
        let hud_final_pipeline =
            make_hud_pipeline("kardyn-hud-final-pipeline", color_format, 1, false);

        // Screen-Space Ambient Occlusion (SSAO) pipeline. For MSAA targets, a sequential
        // full-res pass resolves sample 0 into a single-sample R32Float texture so SSAO's
        // random depth taps avoid 4x MSAA cache bloat and depth decompression.
        let ssao_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-ssao-shader"),
                source: wgpu::ShaderSource::Wgsl(if samples > 1 {
                    include_str!("ssao.wgsl").into()
                } else {
                    include_str!("ssao.wgsl")
                        .replace("texture_2d<f32>", "texture_depth_2d")
                        .replace(
                            "textureLoad(depth_tex, px, 0).x",
                            "textureLoad(depth_tex, px, 0)",
                        )
                        .into()
                }),
            },
        );
        let ssao_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-ssao-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: if samples > 1 {
                            wgpu::TextureSampleType::Float { filterable: false }
                        } else {
                            wgpu::TextureSampleType::Depth
                        },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let (ssao_depth_resolve_bgl, ssao_depth_resolve_pipeline) = if samples > 1 {
            let resolve_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("kardyn-ssao-depth-resolve-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: true,
                    },
                    count: None,
                }],
            });
            let resolve_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("kardyn-ssao-depth-resolve-layout"),
                bind_group_layouts: &[Some(&resolve_bgl)],
                immediate_size: 0,
            });
            let resolve_shader = shader_cache.create_shader_module(
                &device,
                wgpu::ShaderModuleDescriptor {
                    label: Some("kardyn-ssao-depth-resolve-shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        r#"
@group(0) @binding(0)
var depth_msaa_src: texture_depth_multisampled_2d;

@vertex
fn vs_resolve(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(positions[idx], 0.0, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) pos: vec4<f32>) -> @location(0) f32 {
    return textureLoad(depth_msaa_src, vec2<i32>(pos.xy), 0);
}
"#
                        .into(),
                    ),
                },
            );
            let resolve_pipe = shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some("kardyn-ssao-depth-resolve-pipeline"),
                    layout: Some(&resolve_layout),
                    vertex: wgpu::VertexState {
                        module: &resolve_shader,
                        entry_point: Some("vs_resolve"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &resolve_shader,
                        entry_point: Some("fs_resolve"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::R32Float,
                            blend: None,
                            write_mask: wgpu::ColorWrites::RED,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: None,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                },
            );
            (Some(resolve_bgl), Some(resolve_pipe))
        } else {
            (None, None)
        };
        let ssao_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-ssao-layout"),
            bind_group_layouts: &[Some(&ssao_bgl)],
            immediate_size: 0,
        });
        let ssao_pipeline = shader_cache.create_render_pipeline(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-ssao-pipeline"),
                layout: Some(&ssao_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &ssao_shader,
                    entry_point: Some("vs_ssao"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &ssao_shader,
                    entry_point: Some("fs_ssao"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: hdr_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        let ssao_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-ssao-ubuf"),
            size: std::mem::size_of::<SsaoUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // HDR bloom + SSAO + ACES filmic tone-mapping pipelines.
        let post_shader = shader_cache.create_shader_module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-post-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
            },
        );
        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-post-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let post_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-post-layout"),
            bind_group_layouts: &[Some(&post_bgl)],
            immediate_size: 0,
        });
        let make_post_pipeline = |label: &str, entry: &str, target_fmt: wgpu::TextureFormat| {
            shader_cache.create_render_pipeline(
                &device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&post_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &post_shader,
                        entry_point: Some("vs_fullscreen"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &post_shader,
                        entry_point: Some(entry),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: target_fmt,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        strip_index_format: None,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: None,
                        polygon_mode: wgpu::PolygonMode::Fill,
                        unclipped_depth: false,
                        conservative: false,
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let post_bright_pipeline =
            make_post_pipeline("kardyn-post-bright", "fs_bright_extract", hdr_format);
        let ao_blur = make_post_pipeline("kardyn-ao-blur", "fs_ao_blur", hdr_format);
        let post_blur_pipeline = make_post_pipeline("kardyn-post-blur", "fs_blur", hdr_format);
        let post_composite_pipeline =
            make_post_pipeline("kardyn-post-composite", "fs_composite", color_format);
        let shader_cache_diagnostics = shader_cache.finish();
        let post_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kardyn-post-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let make_post_ubuf = |label: &str| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: std::mem::size_of::<PostUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let post_ubuf_extract = make_post_ubuf("kardyn-post-ubuf-extract");
        let post_ubuf_blur_h = make_post_ubuf("kardyn-post-ubuf-blur-h");
        let post_ubuf_blur_v = make_post_ubuf("kardyn-post-ubuf-blur-v");
        let post_ubuf_comp = make_post_ubuf("kardyn-post-ubuf-comp");
        let resample_uniforms = PostUniforms {
            params0: [1.0, 0.0, 0.0, 0.0],
            params1: [0.0; 4],
        };
        let resample_ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("kardyn-post-ubuf-resample"),
            contents: bytemuck::bytes_of(&resample_uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let hud_buf = DynamicBatchBuffer::new(&device, 4096, 2048);

        let shadow_ubufs: [wgpu::Buffer; 3] = std::array::from_fn(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kardyn-shadow-ubuf"),
                size: std::mem::size_of::<ShadowUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let shadow_bgs: [wgpu::BindGroup; 3] = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("kardyn-shadow-bg"),
                layout: &shadow_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: shadow_ubufs[i].as_entire_binding(),
                }],
            })
        });

        let default_env_img = bake_procedural_sky_equirect([0.20, 0.28, 0.42], [0.42, 0.48, 0.58]);
        let default_env_view =
            upload_prefiltered_env_view(&device, &queue, "kardyn-default-env", &default_env_img);
        let env_view = default_env_view.clone();

        let main_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-main-ubuf"),
            size: std::mem::size_of::<MainUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cluster_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-light-clusters"),
            size: (clusters::CELLS * std::mem::size_of::<[u32; 2]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let default_main_frame_bg = create_main_frame_bg(
            &device,
            &main_frame_bgl,
            &main_ubuf,
            &cluster_buf,
            &shadow_array_view,
            &shadow_sampler,
            &default_env_view,
            &env_sampler,
            None,
        );
        let main_frame_bg = default_main_frame_bg.clone();

        let joint_cap = (std::mem::size_of::<[[f32; 4]; 4]>() * 64) as u64;
        let joint_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-joint-mats-buf"),
            size: joint_cap,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let skin_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kardyn-skin-bg"),
            layout: &skin_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: joint_buf.as_entire_binding(),
            }],
        });

        let white_img = RgbaImage {
            width: 1,
            height: 1,
            pixels: vec![255, 255, 255, 255],
        };
        let flat_normal_img = RgbaImage {
            width: 1,
            height: 1,
            pixels: vec![128, 128, 255, 255],
        };
        let white_albedo_view = upload_texture_view(
            &device,
            &queue,
            "kardyn-white-albedo-1x1",
            &white_img,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let flat_normal_view = upload_texture_view(
            &device,
            &queue,
            "kardyn-flat-normal-1x1",
            &flat_normal_img,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let white_mr_view = upload_texture_view(
            &device,
            &queue,
            "kardyn-white-mr-1x1",
            &white_img,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let default_material_bg = create_material_bg(
            &device,
            &material_bgl,
            &white_albedo_view,
            &albedo_sampler,
            &flat_normal_view,
            &white_mr_view,
            &white_albedo_view,
            &pbr_sampler,
            0.0,
            [0.0; 3],
            [1.0, 1.0],
            [false, false, false, false],
            AlphaMode::Opaque,
            0.5,
            false,
            false,
            "kardyn-default-material",
        );

        let instance_cap = (std::mem::size_of::<InstanceRaw>() * 64) as u64;
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-instance-buf"),
            size: instance_cap,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let skinned_instance_cap = (std::mem::size_of::<SkinnedInstanceRaw>() * 16) as u64;
        let skinned_instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-skinned-instance-buf"),
            size: skinned_instance_cap,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let profiler = profiler::RenderProfiler::new(&device, &queue);

        Self {
            device,
            queue,
            shadow_pipeline,
            instanced_shadow_pipeline,
            instanced_solid_shadow_pipeline,
            skinned_shadow_pipeline,
            shadow_array_view,
            shadow_layer_views,
            shadow_sampler,
            shadow_ubufs,
            shadow_bgs,
            main_pipeline,
            main_hdr_pipeline,
            transparent_main_pipeline,
            transparent_hdr_pipeline,
            instanced_main_pipeline,
            instanced_hdr_pipeline,
            two_sided_pipeline,
            two_sided_hdr_pipeline,
            solid_hdr_pipeline,
            solid_pipeline,
            capture_direct,
            capture_prepass,
            depth_main_pipeline,
            depth_solid_pipeline,
            depth_two_sided_pipeline,
            depth_mask_pipeline,
            depth_mask_surface_pipeline,
            depth_skinned_pipeline,
            depth_skinned_mask_pipeline,
            depth_capture_solid_noclip_pipeline,
            depth_capture_two_sided_noclip_pipeline,
            depth_capture_solid_clip_pipeline,
            depth_capture_two_sided_clip_pipeline,
            depth_capture_mask_pipeline,
            depth_capture_mask_noclip_pipeline,
            depth_capture_mask_noclip_surface_pipeline,
            depth_capture_main_pipeline,
            depth_capture_skinned_pipeline,
            instanced_transparent_main_pipeline,
            instanced_transparent_hdr_pipeline,
            skinned_main_pipeline,
            skinned_solid_hdr_pipeline,
            skinned_hdr_pipeline,
            skinned_transparent_main_pipeline,
            skinned_transparent_hdr_pipeline,
            sky_pipeline,
            sky_hdr_pipeline,
            sky_capture_hdr_pipeline,
            debug_pipeline,
            debug_hdr_pipeline,
            hud_pipeline,
            hud_final_pipeline,
            hud_atlas_bgl,
            hud_atlas_sampler,
            hud_atlas_bg,
            hud_atlas_tex,
            font_stamp: None,
            font_atlas,
            ssao_bgl,
            ssao_pipeline,
            ssao_depth_resolve_bgl,
            ssao_depth_resolve_pipeline,
            ssao_ubuf,
            post_bgl,
            post_sampler,
            post_bright_pipeline,
            post_blur_pipeline,
            ao_blur,
            post_composite_pipeline,
            post_ubuf_extract,
            post_ubuf_blur_h,
            post_ubuf_blur_v,
            post_ubuf_comp,
            main_frame_bgl,
            main_ubuf,
            cluster_buf,
            cluster_scratch: vec![[0, 0]; clusters::CELLS],
            mirror: None,
            default_main_frame_bg,
            main_frame_bg,
            env_sampler,
            default_env_view,
            env_view,
            env_cache_key: EnvCacheKey::Default,
            skin_bgl,
            joint_buf,
            joint_cap,
            skin_bg,
            material_bgl,
            albedo_sampler,
            pbr_sampler,
            white_albedo_view,
            flat_normal_view,
            white_mr_view,
            default_material_bg,
            gpu_srgb_textures: HashMap::new(),
            gpu_linear_textures: HashMap::new(),
            material_bgs: HashMap::new(),
            static_meshes: HashMap::new(),
            static_skinned_meshes: HashMap::new(),
            cached_heightfields: std::collections::HashSet::new(),
            instance_buf,
            instance_stats: InstanceStats::default(),
            reference_mode: false,
            instance_scratch: Vec::new(),
            previous_instances: Vec::new(),
            scene_scratch: SceneBuildScratch::default(),
            instance_cap,
            skinned_instance_buf,
            skinned_instance_cap,
            batch_pool: Vec::new(),
            debug_buf,
            hud_buf,
            assets: AssetCache::new(),
            streamer: None,
            #[cfg(test)]
            gpu_texture_upload_failures: 0,
            color_format,
            depth_format,
            quality,
            resample_ubuf,
            samples,
            shadow_signatures: [None; 3],
            shadow_static_signatures: [None; 3],
            shadow_prev_rigid_signatures: [None; 3],
            shadow_dirty_rects: [Vec::new(), Vec::new(), Vec::new()],
            shadow_static_tex: None,
            shadow_static_layer_views: None,
            shadow_static_restore_bgs: None,
            shadow_restore_bgl,
            shadow_restore_pipeline,
            msaa_color_view: None,
            msaa_depth_view: None,
            hdr_msaa_view: None,
            hdr_resolve_view: None,
            scaled_color_view: None,
            bloom_a_view: None,
            bloom_b_view: None,
            ssao_a_view: None,
            ssao_b_view: None,
            ssao_depth_view: None,
            ssao_depth_resolve_bg: None,
            ssao_bg: None,
            post_bg_extract: None,
            post_bg_blur_h: None,
            post_bg_blur_v: None,
            post_bg_ssao_h: None,
            post_bg_ssao_v: None,
            post_bg_comp: None,
            post_bg_resample: None,
            ssao_cleared_white: false,
            bloom_cleared_black: false,
            cached_size: (0, 0),
            profiler,
            shader_cache_diagnostics,
        }
    }

    pub(crate) fn render_dimensions(&self, width: u32, height: u32) -> (u32, u32) {
        self.quality
            .scaled_dimensions(width, height, self.device.limits().max_texture_dimension_2d)
    }

    fn ensure_scaled_color_target(&mut self, width: u32, height: u32) {
        if self.cached_size == (width, height) && self.scaled_color_view.is_some() {
            return;
        }
        let scaled_color_view = self
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("kardyn-scaled-color"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.color_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let post_bg_resample = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kardyn-post-bg-resample"),
            layout: &self.post_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&scaled_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.white_mr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.post_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.resample_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.white_mr_view),
                },
            ],
        });
        self.scaled_color_view = Some(scaled_color_view);
        self.post_bg_resample = Some(post_bg_resample);
    }

    fn ensure_msaa_targets(&mut self, width: u32, height: u32) {
        if self.cached_size == (width, height) && self.msaa_depth_view.is_some() {
            return;
        }
        let msaa_color = (self.samples > 1).then(|| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("kardyn-msaa-color"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: self.samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.color_format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        });
        let msaa_depth = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-msaa-depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: self.samples,
            dimension: wgpu::TextureDimension::D2,
            format: self.depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let msaa_depth_view = msaa_depth.create_view(&wgpu::TextureViewDescriptor::default());
        self.msaa_color_view = msaa_color;

        let hdr_format = wgpu::TextureFormat::Rgba16Float;
        let hdr_msaa = (self.samples > 1).then(|| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("kardyn-hdr-msaa"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: self.samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: hdr_format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        });
        let hdr_resolve = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-hdr-resolve"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: hdr_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let bw = (width / 4).max(1);
        let bh = (height / 4).max(1);
        let make_quarter_tex = |label: &str| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: bw,
                    height: bh,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: hdr_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };

        let hdr_resolve_view = hdr_resolve.create_view(&wgpu::TextureViewDescriptor::default());
        let bloom_a_view =
            make_quarter_tex("kardyn-bloom-a").create_view(&wgpu::TextureViewDescriptor::default());
        let bloom_b_view =
            make_quarter_tex("kardyn-bloom-b").create_view(&wgpu::TextureViewDescriptor::default());
        let ssao_a_view =
            make_quarter_tex("kardyn-ssao-a").create_view(&wgpu::TextureViewDescriptor::default());
        let ssao_b_view =
            make_quarter_tex("kardyn-ssao-b").create_view(&wgpu::TextureViewDescriptor::default());

        let (ssao_depth_view, ssao_depth_resolve_bg) = if self.samples > 1 {
            let view = self
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("kardyn-ssao-depth-r32f"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R32Float,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default());
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("kardyn-ssao-depth-resolve-bg"),
                layout: self.ssao_depth_resolve_bgl.as_ref().unwrap(),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&msaa_depth_view),
                }],
            });
            (Some(view), Some(bg))
        } else {
            (None, None)
        };

        let ssao_depth_src = ssao_depth_view.as_ref().unwrap_or(&msaa_depth_view);
        self.ssao_bg = Some(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kardyn-ssao-bg"),
            layout: &self.ssao_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(ssao_depth_src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.ssao_ubuf.as_entire_binding(),
                },
            ],
        }));
        self.ssao_depth_view = ssao_depth_view;
        self.ssao_depth_resolve_bg = ssao_depth_resolve_bg;

        let make_post_bg = |label: &str,
                            src: &wgpu::TextureView,
                            aux: &wgpu::TextureView,
                            ssao: &wgpu::TextureView,
                            ubuf: &wgpu::Buffer| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.post_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(aux),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.post_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(ssao),
                    },
                ],
            })
        };

        self.post_bg_extract = Some(make_post_bg(
            "kardyn-post-bg-extract",
            &hdr_resolve_view,
            &bloom_b_view,
            &self.white_mr_view,
            &self.post_ubuf_extract,
        ));
        self.post_bg_blur_h = Some(make_post_bg(
            "kardyn-post-bg-blur-h",
            &bloom_a_view,
            &hdr_resolve_view,
            &self.white_mr_view,
            &self.post_ubuf_blur_h,
        ));
        self.post_bg_blur_v = Some(make_post_bg(
            "kardyn-post-bg-blur-v",
            &bloom_b_view,
            &hdr_resolve_view,
            &self.white_mr_view,
            &self.post_ubuf_blur_v,
        ));
        self.post_bg_ssao_h = Some(make_post_bg(
            "kardyn-post-bg-ssao-h",
            &ssao_a_view,
            &hdr_resolve_view,
            &self.white_mr_view,
            &self.post_ubuf_blur_h,
        ));
        self.post_bg_ssao_v = Some(make_post_bg(
            "kardyn-post-bg-ssao-v",
            &ssao_b_view,
            &hdr_resolve_view,
            &self.white_mr_view,
            &self.post_ubuf_blur_v,
        ));
        self.post_bg_comp = Some(make_post_bg(
            "kardyn-post-bg-comp",
            &hdr_resolve_view,
            &bloom_a_view,
            &ssao_a_view,
            &self.post_ubuf_comp,
        ));
        self.msaa_depth_view = Some(msaa_depth_view);
        self.hdr_msaa_view = hdr_msaa;
        self.hdr_resolve_view = Some(hdr_resolve_view);
        self.mirror = None;
        self.scaled_color_view = None;
        self.post_bg_resample = None;
        self.bloom_a_view = Some(bloom_a_view);
        self.bloom_b_view = Some(bloom_b_view);
        self.ssao_a_view = Some(ssao_a_view);
        self.ssao_b_view = Some(ssao_b_view);
        self.ssao_cleared_white = false;
        self.bloom_cleared_black = false;
        self.cached_size = (width, height);
    }

    fn ensure_gpu_texture(
        &mut self,
        key: &str,
        is_srgb: bool,
        stamp: u64,
        img: &MaterialImage,
    ) -> Result<(), RenderError> {
        if let MaterialImage::Bc7(map) = img
            && map.srgb != is_srgb
        {
            return Err(RenderError::AssetDecode(format!(
                "{key}: expected {} BC7",
                if is_srgb { "sRGB" } else { "linear" }
            )));
        }
        let map = if is_srgb {
            &mut self.gpu_srgb_textures
        } else {
            &mut self.gpu_linear_textures
        };
        let up_to_date = map
            .get(key)
            .is_some_and(|(cached_stamp, _)| *cached_stamp == stamp);
        if !up_to_date {
            let format = if is_srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            };
            let view = match img {
                MaterialImage::Rgba(img) => {
                    upload_texture_view(&self.device, &self.queue, key, img, format)
                }
                MaterialImage::Bc7(img) => img.upload(&self.device, &self.queue, key)?,
            };
            map.insert(key.to_string(), (stamp, view));
        }
        Ok(())
    }

    fn ensure_material_bg(&mut self, key: &MaterialKey) {
        if *key == MaterialKey::default() {
            return;
        }
        let lookup_stamp = |tex_key: &Option<String>, is_srgb: bool| -> u64 {
            let map = if is_srgb {
                &self.gpu_srgb_textures
            } else {
                &self.gpu_linear_textures
            };
            tex_key
                .as_deref()
                .and_then(|k| map.get(k).map(|(s, _)| *s))
                .unwrap_or(0)
        };
        let combined_stamp = lookup_stamp(&key.albedo_key, true)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ lookup_stamp(&key.normal_key, false).wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ lookup_stamp(&key.emissive_key, true).rotate_left(17)
            ^ lookup_stamp(&key.mr_key, false).wrapping_mul(0x94d0_49bb_1331_11eb);

        let up_to_date = self
            .material_bgs
            .get(key)
            .is_some_and(|(s, _)| *s == combined_stamp);
        if up_to_date {
            return;
        }

        let albedo_view = key
            .albedo_key
            .as_deref()
            .and_then(|k| self.gpu_srgb_textures.get(k).map(|(_, v)| v))
            .unwrap_or(&self.white_albedo_view);
        let normal_view = key
            .normal_key
            .as_deref()
            .and_then(|k| self.gpu_linear_textures.get(k).map(|(_, v)| v))
            .unwrap_or(&self.flat_normal_view);
        let mr_view = key
            .mr_key
            .as_deref()
            .and_then(|k| self.gpu_linear_textures.get(k).map(|(_, v)| v))
            .unwrap_or(&self.white_mr_view);

        let has_albedo = key
            .albedo_key
            .as_deref()
            .is_some_and(|k| self.gpu_srgb_textures.contains_key(k));
        let has_normal = key
            .normal_key
            .as_deref()
            .is_some_and(|k| self.gpu_linear_textures.contains_key(k));
        let has_mr = key
            .mr_key
            .as_deref()
            .is_some_and(|k| self.gpu_linear_textures.contains_key(k));
        let has_emissive = key
            .emissive_key
            .as_deref()
            .is_some_and(|k| self.gpu_srgb_textures.contains_key(k));

        let bg = create_material_bg(
            &self.device,
            &self.material_bgl,
            albedo_view,
            &self.albedo_sampler,
            normal_view,
            mr_view,
            key.emissive_key
                .as_deref()
                .and_then(|k| self.gpu_srgb_textures.get(k).map(|(_, v)| v))
                .unwrap_or(&self.white_albedo_view),
            &self.pbr_sampler,
            key.normal_scale(),
            key.emissive(),
            [key.metallic_factor(), key.roughness_factor()],
            [has_albedo, has_normal, has_mr, has_emissive],
            key.alpha_mode,
            key.alpha_cutoff(),
            key.double_sided,
            key.camera_space,
            "kardyn-material-bg",
        );
        if self.material_bgs.len() >= MAX_MATERIAL_BGS {
            self.material_bgs.clear();
        }
        self.material_bgs.insert(key.clone(), (combined_stamp, bg));
    }

    fn ensure_font(
        &mut self,
        font: Option<&str>,
        asset_root: Option<&Path>,
    ) -> Result<(), RenderError> {
        let Some((atlas, stamp)) = changed_font(font, asset_root, self.font_stamp.as_ref())? else {
            return Ok(());
        };
        if atlas.width != self.font_atlas.width || atlas.height != self.font_atlas.height {
            let (tex, bg) = create_hud_atlas_resources(
                &self.device,
                &self.queue,
                &self.hud_atlas_bgl,
                &self.hud_atlas_sampler,
                &atlas,
            );
            self.hud_atlas_tex = tex;
            self.hud_atlas_bg = bg;
        } else {
            upload_font(&self.queue, &self.hud_atlas_tex, &atlas);
        }
        self.font_atlas = atlas;
        self.font_stamp = stamp;
        Ok(())
    }

    fn ensure_env_texture(
        &mut self,
        snapshot: &WorldSnapshot,
        asset_root: Option<&Path>,
    ) -> Result<bool, RenderError> {
        let light = &snapshot.lighting;
        if let Some(skybox_rel) = &light.skybox {
            let full = resolve_asset_path(skybox_rel, asset_root);
            let loaded = if let Some(streamer) = self.streamer.as_mut() {
                streamer.request_png(&mut self.assets, &full)
            } else {
                Some(self.assets.load_png(&full)?)
            };
            if let Some(((canon, stamp), img)) = loaded {
                let key = EnvCacheKey::File(canon.display().to_string(), stamp);
                if self.env_cache_key != key {
                    self.env_view = upload_prefiltered_env_view(
                        &self.device,
                        &self.queue,
                        "kardyn-skybox-env",
                        &img,
                    );
                    self.main_frame_bg = create_main_frame_bg(
                        &self.device,
                        &self.main_frame_bgl,
                        &self.main_ubuf,
                        &self.cluster_buf,
                        &self.shadow_array_view,
                        &self.shadow_sampler,
                        &self.env_view,
                        &self.env_sampler,
                        None,
                    );
                    self.env_cache_key = key;
                }
                return Ok(true);
            }
        }
        if light.sky_top.is_some() || light.sky_horizon.is_some() {
            let bg = snapshot.background;
            let top = light.sky_top.unwrap_or([bg[0], bg[1], bg[2]]);
            let hor = light.sky_horizon.unwrap_or([bg[0], bg[1], bg[2]]);
            let key = EnvCacheKey::Procedural(
                [top[0].to_bits(), top[1].to_bits(), top[2].to_bits()],
                [hor[0].to_bits(), hor[1].to_bits(), hor[2].to_bits()],
            );
            if self.env_cache_key != key {
                let img = bake_procedural_sky_equirect(top, hor);
                self.env_view = upload_prefiltered_env_view(
                    &self.device,
                    &self.queue,
                    "kardyn-proc-sky-env",
                    &img,
                );
                self.main_frame_bg = create_main_frame_bg(
                    &self.device,
                    &self.main_frame_bgl,
                    &self.main_ubuf,
                    &self.cluster_buf,
                    &self.shadow_array_view,
                    &self.shadow_sampler,
                    &self.env_view,
                    &self.env_sampler,
                    None,
                );
                self.env_cache_key = key;
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn reset_env_to_default(&mut self) {
        self.env_view = self.default_env_view.clone();
        self.main_frame_bg = self.default_main_frame_bg.clone();
        self.env_cache_key = EnvCacheKey::Default;
        self.mirror = None;
    }

    pub(crate) fn clear_shadow_cache(&mut self, drop_static_tex: bool) {
        self.shadow_signatures = [None; 3];
        self.shadow_static_signatures = [None; 3];
        self.shadow_prev_rigid_signatures = [None; 3];
        for rects in &mut self.shadow_dirty_rects {
            rects.clear();
        }
        if drop_static_tex {
            self.shadow_static_tex = None;
            self.shadow_static_layer_views = None;
            self.shadow_static_restore_bgs = None;
        }
    }

    fn ensure_static_skinned_meshes(&mut self, canon_key: &str, stamp: u64, loaded: &LoadedMesh) {
        for (sec_idx, section) in loaded.skinned_sections.iter().enumerate() {
            if section.indices.is_empty() {
                continue;
            }
            let key = (canon_key.to_string(), sec_idx);
            let up_to_date = self
                .static_skinned_meshes
                .get(&key)
                .is_some_and(|(cached_stamp, _)| *cached_stamp == stamp);
            if up_to_date {
                continue;
            }
            let mesh = SkinnedGpuMesh::upload(&self.device, section);
            self.static_skinned_meshes.insert(key, (stamp, mesh));
        }
    }

    fn upload_skinned_instances(&mut self, instances: &[SkinnedInstanceRaw]) {
        if instances.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(instances);
        if bytes.len() as u64 > self.skinned_instance_cap {
            self.skinned_instance_cap = (bytes.len() as u64).next_power_of_two();
            self.skinned_instance_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kardyn-skinned-instance-buf"),
                size: self.skinned_instance_cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        self.queue
            .write_buffer(&self.skinned_instance_buf, 0, bytes);
    }

    fn upload_joints(&mut self, joints: &[[[f32; 4]; 4]]) {
        if joints.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(joints);
        if bytes.len() as u64 > self.joint_cap {
            self.joint_cap = (bytes.len() as u64).next_power_of_two();
            self.joint_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kardyn-joint-mats-buf"),
                size: self.joint_cap,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.skin_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("kardyn-skin-bg"),
                layout: &self.skin_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.joint_buf.as_entire_binding(),
                }],
            });
        }
        self.queue.write_buffer(&self.joint_buf, 0, bytes);
    }

    fn ensure_static_meshes(&mut self, canon_key: &str, stamp: u64, loaded: &LoadedMesh) {
        for (sec_idx, section) in loaded.sections.iter().enumerate() {
            if section.indices.is_empty() {
                continue;
            }
            let key = (canon_key.to_string(), sec_idx, false);
            let up_to_date = self
                .static_meshes
                .get(&key)
                .is_some_and(|(cached_stamp, _)| *cached_stamp == stamp);
            if up_to_date {
                continue;
            }
            let mesh = RigidGpuMesh::upload(&self.device, section);
            self.static_meshes.insert(key, (stamp, mesh));
            let low_key = (canon_key.to_owned(), sec_idx, true);
            if let Some(Some(low)) = loaded.reduced.get(sec_idx) {
                self.static_meshes
                    .insert(low_key, (stamp, RigidGpuMesh::upload(&self.device, low)));
            } else {
                self.static_meshes.remove(&low_key);
            }
        }
    }

    fn ensure_static_rigid_hierarchy_meshes(
        &mut self,
        canon_key: &str,
        stamp: u64,
        loaded: &LoadedMesh,
    ) {
        let prefix = format!("__gltf_node::{canon_key}");
        for (sec_idx, section) in loaded.rigid_node_sections.iter().enumerate() {
            if section.indices.is_empty() {
                continue;
            }
            let key = (prefix.clone(), sec_idx, false);
            let up_to_date = self
                .static_meshes
                .get(&key)
                .is_some_and(|(cached_stamp, _)| *cached_stamp == stamp);
            if up_to_date {
                continue;
            }
            let mesh = RigidGpuMesh::upload(&self.device, section);
            self.static_meshes.insert(key, (stamp, mesh));
        }
    }

    fn ensure_primitive_meshes(&mut self, need_box: bool, need_sphere: bool) {
        if need_box {
            let key = (PRIM_BOX_KEY.to_owned(), 0, false);
            if !self.static_meshes.contains_key(&key) {
                let section = mesh::build_unit_box_section();
                self.static_meshes
                    .insert(key, (1, RigidGpuMesh::upload(&self.device, &section)));
            }
        }
        if need_sphere {
            let key = (PRIM_SPHERE_KEY.to_owned(), 0, false);
            if !self.static_meshes.contains_key(&key) {
                let section = mesh::build_unit_sphere_section();
                self.static_meshes
                    .insert(key, (1, RigidGpuMesh::upload(&self.device, &section)));
            }
        }
    }

    fn ensure_static_section(&mut self, key: String, section: &MeshSection) {
        if section.indices.is_empty() {
            return;
        }
        let map_key = (key.clone(), 0, false);
        if self.static_meshes.contains_key(&map_key) {
            return;
        }
        let mesh = RigidGpuMesh::upload(&self.device, section);
        self.static_meshes.insert(map_key, (1, mesh));
        self.cached_heightfields.insert(key);
    }

    fn upload_instances(&mut self, instances: &[InstanceRaw]) {
        if instances.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(instances);
        if bytes.len() as u64 > self.instance_cap {
            self.previous_instances.clear();
            self.instance_cap = (bytes.len() as u64).next_power_of_two();
            self.instance_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kardyn-instance-buf"),
                size: self.instance_cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        // Compare whole records in chunks so scattered changes do not require
        // re-uploading the static portions of large instance lists.
        let previous: &[u8] = bytemuck::cast_slice(&self.previous_instances);
        for range in changed_ranges(previous, bytes) {
            self.instance_stats.upload_bytes += range.len();
            self.queue
                .write_buffer(&self.instance_buf, range.start as u64, &bytes[range]);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_into_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        resolve_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        snapshot: &WorldSnapshot,
        camera: &CameraDesc,
        asset_root: Option<&Path>,
    ) -> Result<(), RenderError> {
        self.render_into_view_with_streaming_poll(
            encoder,
            resolve_view,
            width,
            height,
            snapshot,
            camera,
            asset_root,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_into_view_with_streaming_poll(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        resolve_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        snapshot: &WorldSnapshot,
        camera: &CameraDesc,
        asset_root: Option<&Path>,
        poll_streaming: bool,
    ) -> Result<(), RenderError> {
        self.profiler.mark_prepare_start();
        self.ensure_font(snapshot.font.as_deref(), asset_root)?;
        if poll_streaming {
            self.poll_streaming();
        }
        if let Some(streamer) = self.streamer.as_mut() {
            streamer.begin_render_frame();
        }
        let (render_width, render_height) = self.render_dimensions(width, height);
        let scaled = (render_width, render_height) != (width, height);
        self.ensure_msaa_targets(render_width, render_height);
        if scaled {
            self.ensure_scaled_color_target(render_width, render_height);
        }

        let aspect = width as f32 / height as f32;
        let view_proj = build_view_proj(snapshot.mode, camera, aspect);
        let inv_view_proj = view_proj.inverse();
        let proj_mat = build_projection_matrix(snapshot.mode, camera, aspect);
        // Reserve a disjoint depth interval only for scenes with foreground geometry.
        let world_min = if snapshot.entities.iter().any(|e| e.camera_space)
            || snapshot.particles.iter().any(|p| p.camera_space)
        {
            0.02
        } else {
            0.0
        };
        let mut depth_remap = Mat4::IDENTITY;
        depth_remap.z_axis.z = 1.0 - world_min;
        depth_remap.w_axis.z = world_min;
        let inv_proj_mat = (depth_remap * proj_mat).inverse();
        let is_3d = matches!(snapshot.mode, PhysicsMode::Mode3D);
        let light = &snapshot.lighting;
        let light_dir =
            Vec3::from_array(light.direction).normalize_or(Vec3::new(0.45, 0.85, 0.55).normalize());
        let light_center = Vec3::from_array(camera.target);
        let light_view_proj_near = build_light_view_proj(
            light_dir,
            light_center,
            CSM_NEAR_EXTENT,
            self.quality.shadow_map_size,
        );
        let light_view_proj_far = build_light_view_proj(
            light_dir,
            light_center,
            CSM_FAR_EXTENT,
            self.quality.shadow_map_size,
        );

        let has_env_sky = if is_3d {
            self.ensure_env_texture(snapshot, asset_root)?
        } else {
            false
        };

        let mut gpu_lights = [GpuPointLight::zeroed(); MAX_POINT_LIGHTS];
        let mut active_lights = 0;
        let mut spot_shadow_idx: i32 = -1;
        let mut spot_view_proj = Mat4::IDENTITY;
        for (i, (dst, pl)) in gpu_lights
            .iter_mut()
            .zip(
                snapshot
                    .point_lights
                    .iter()
                    .filter(|light| light.intensity > 0.0),
            )
            .enumerate()
        {
            active_lights += 1;
            let range = pl.range.max(0.001);
            dst.pos_range = [pl.position[0], pl.position[1], pl.position[2], range];
            dst.color_intensity = [
                pl.color[0] * pl.intensity,
                pl.color[1] * pl.intensity,
                pl.color[2] * pl.intensity,
                1.0 / range,
            ];
            dst.spot_dir_cos = if let Some(dir) = pl.direction {
                let d = Vec3::from_array(dir).normalize_or(Vec3::NEG_Y);
                let cone_deg = pl.cone_deg.unwrap_or(35.0).clamp(1.0, 178.0);
                if pl.shadow_caster && spot_shadow_idx < 0 && is_3d && light.shadows {
                    spot_shadow_idx = i as i32;
                    spot_view_proj = build_spot_light_view_proj(
                        Vec3::from_array(pl.position),
                        d,
                        cone_deg,
                        pl.range,
                    );
                }
                [d.x, d.y, d.z, cone_deg.to_radians().cos()]
            } else {
                [0.0, -1.0, 0.0, -2.0]
            };
        }

        let shadows = is_3d && light.shadows;
        let mirror_size = (render_width.div_ceil(2), render_height.div_ceil(2));
        let mirror_plan = if is_3d {
            light.planar_reflection.and_then(|p| {
                let flip = Mat4::from_scale(Vec3::new(1., -1., 1.));
                let mirror_vp =
                    flip * view_proj * Mat4::from_translation(Vec3::Y * (2. * p.center[1])) * flip;
                let capture = compute_planar_capture(
                    p,
                    Vec3::from_array(camera.position),
                    view_proj,
                    inv_view_proj,
                    mirror_vp,
                    mirror_size,
                )?;
                Some((p, mirror_vp, capture))
            })
        } else {
            None
        };
        let plane = mirror_plan.map(|(p, _, _)| p);
        let views = [
            is_3d.then(|| Frustum::from_view_proj(view_proj)),
            shadows.then(|| Frustum::from_view_proj(light_view_proj_near)),
            shadows.then(|| Frustum::from_view_proj(light_view_proj_far)),
            (spot_shadow_idx >= 0).then(|| Frustum::from_view_proj(spot_view_proj)),
        ];
        let mut occluders = std::mem::take(&mut self.scene_scratch.occluders);
        if is_3d && !self.reference_mode {
            occlusion::collect_into(
                snapshot,
                Vec3::from_array(camera.position),
                view_proj.row(3).truncate(),
                &mut occluders,
            );
        } else {
            occluders.clear();
        }
        self.profiler.mark_scene_build_start();
        let BuiltScene {
            occluded_sections,
            opaque_batches,
            opaque_mirror_visible,
            transparent_batches,
            instanced_batches,
            skinned_batches,
            skinned_shadow_aabbs,
            skinned_shadow_unbounded,
            joint_mats,
            pending_textures,
            suppressed_texture_slots,
            pending_static_meshes,
            pending_rigid_hierarchy_meshes,
            pending_skinned_meshes,
            pending_heightfield_meshes,
            need_unit_box,
            need_unit_sphere,
        } = build_scene_batches_with_streaming(
            snapshot,
            camera,
            [width, height],
            FrameViews {
                frusta: &views,
                mirror: mirror_plan.as_ref().map(|(_, _, c)| c),
                occluders: &occluders,
            },
            asset_root,
            &mut self.assets,
            self.streamer.as_mut(),
            &self.cached_heightfields,
            Some((&self.gpu_srgb_textures, &self.gpu_linear_textures)),
            &mut self.scene_scratch,
        )?;
        self.scene_scratch.occluders = occluders;
        self.profiler.mark_upload_start();
        if self.streamer.is_some() {
            let mut succeeded_bc7 = Vec::new();
            let mut failed_uploads = Vec::new();
            let mut active_failed_slots: std::collections::HashSet<(PathBuf, bool)> =
                suppressed_texture_slots.into_iter().collect();
            for (key, is_srgb, stamp, img) in pending_textures {
                match self.ensure_gpu_texture(&key, is_srgb, stamp, &img) {
                    Ok(()) => {
                        if let MaterialImage::Bc7(bc7) = img {
                            succeeded_bc7.push((key, is_srgb, stamp, bc7));
                        }
                    }
                    Err(err) => {
                        #[cfg(test)]
                        {
                            self.gpu_texture_upload_failures += 1;
                        }
                        active_failed_slots.insert((PathBuf::from(&key), is_srgb));
                        failed_uploads.push((key, is_srgb, stamp, err.to_string()));
                    }
                }
            }
            if let Some(streamer) = self.streamer.as_mut() {
                for (key, is_srgb, stamp, bc7) in succeeded_bc7 {
                    streamer.record_texture_upload_success(
                        &mut self.assets,
                        &key,
                        is_srgb,
                        stamp,
                        &bc7,
                        &active_failed_slots,
                    );
                }
                for (key, is_srgb, stamp, message) in failed_uploads {
                    let has_gpu_fallback = if is_srgb {
                        self.gpu_srgb_textures.contains_key(&key)
                    } else {
                        self.gpu_linear_textures.contains_key(&key)
                    };
                    streamer.record_texture_upload_error(
                        &key,
                        Some(is_srgb),
                        stamp,
                        message,
                        has_gpu_fallback,
                    );
                }
            }
        } else {
            for (key, is_srgb, stamp, img) in pending_textures {
                self.ensure_gpu_texture(&key, is_srgb, stamp, &img)?;
            }
        }
        for (canon_key, stamp, loaded) in pending_static_meshes {
            self.ensure_static_meshes(&canon_key, stamp, &loaded);
        }
        for (canon_key, stamp, loaded) in pending_rigid_hierarchy_meshes {
            self.ensure_static_rigid_hierarchy_meshes(&canon_key, stamp, &loaded);
        }
        self.ensure_primitive_meshes(need_unit_box, need_unit_sphere);
        for (canon_key, stamp, loaded) in pending_skinned_meshes {
            self.ensure_static_skinned_meshes(&canon_key, stamp, &loaded);
        }
        // Terrain is baked in world space. Retire meshes superseded by a new
        // transform or style so moving a grid cannot grow the GPU cache forever.
        if !pending_heightfield_meshes.is_empty() && !self.cached_heightfields.is_empty() {
            let active: std::collections::HashSet<_> = instanced_batches
                .iter()
                .map(|b| b.mesh_key.0.as_str())
                .collect();
            self.cached_heightfields.retain(|key| {
                if active.contains(key.as_str()) {
                    return true;
                }
                self.static_meshes.remove(&(key.clone(), 0, false));
                false
            });
        }
        for (hf_key, section) in pending_heightfield_meshes {
            self.ensure_static_section(hf_key, &section);
        }
        self.upload_joints(&joint_mats);

        let shadow_vps = [light_view_proj_near, light_view_proj_far, spot_view_proj];
        let active_shadow_layers = if is_3d && light.shadows {
            if spot_shadow_idx >= 0 { 3 } else { 2 }
        } else {
            0
        };
        for (layer, vp) in shadow_vps.iter().take(active_shadow_layers).enumerate() {
            let su = ShadowUniforms {
                light_view_proj: vp.to_cols_array_2d(),
            };
            self.queue
                .write_buffer(&self.shadow_ubufs[layer], 0, bytemuck::bytes_of(&su));
        }

        let pp = &snapshot.post_process;
        let eff_ssao_intensity = if self.quality.ssao {
            pp.ssao_intensity
        } else {
            0.0
        };
        let contact = if light.intensity > 0.0 && self.quality.contact_shadows {
            pp.contact_shadows
        } else {
            0.0
        };
        let occlusion = eff_ssao_intensity > 0.0 || contact > 0.0;
        let eff_bloom_intensity = if self.quality.bloom {
            pp.bloom_intensity
        } else {
            0.0
        };
        let use_post = is_3d
            && (eff_bloom_intensity > 0.0
                || pp.tonemap
                || occlusion
                || (pp.exposure - 1.0).abs() > 1e-4);
        let fog_linear = pp
            .fog_color
            .map(|c| [c[0].powf(2.2), c[1].powf(2.2), c[2].powf(2.2), 1.0])
            .unwrap_or([0.0; 4]);
        let (center, extents, fade) = light
            .reflection_probe
            .as_ref()
            .map(|probe| (probe.center, probe.half_extents, probe.fade))
            .unwrap_or_default();
        let mut decals = [[[0.; 4]; 3]; kardyn_core::scene::Decal::LIMIT];
        let mut count = 0;
        for d in pp.decals.iter().take(decals.len()) {
            let p = Vec3::from_array(d.position);
            let r = d.radius.hypot(d.depth);
            if !views[0].is_some_and(|view| view.intersects_sphere(p, r))
                && !mirror_plan
                    .as_ref()
                    .is_some_and(|(_, _, cap)| cap.intersects_sphere(p, r))
            {
                continue;
            }
            decals[count] = [
                p.extend(d.radius).to_array(),
                Vec3::from_array(d.normal)
                    .normalize_or_zero()
                    .extend(d.depth)
                    .to_array(),
                d.color,
            ];
            count += 1;
        }
        let lights_per_cluster = if active_lights > 0 {
            clusters::build_into(
                &mut self.cluster_scratch,
                &gpu_lights[..active_lights],
                view_proj,
                proj_mat,
                [render_width, render_height],
                self.reference_mode,
            );
            self.queue.write_buffer(
                &self.cluster_buf,
                0,
                bytemuck::cast_slice(&self.cluster_scratch),
            );
            self.cluster_scratch
                .iter()
                .map(|pair| pair[0].count_ones() + pair[1].count_ones())
                .sum::<u32>() as f32
                / clusters::CELLS as f32
        } else {
            0.0
        };
        let main_uniforms = MainUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: inv_view_proj.to_cols_array_2d(),
            light_view_proj_near: light_view_proj_near.to_cols_array_2d(),
            light_view_proj_far: light_view_proj_far.to_cols_array_2d(),
            spot_view_proj: spot_view_proj.to_cols_array_2d(),
            camera_pos: [
                camera.position[0],
                camera.position[1],
                camera.position[2],
                1.0,
            ],
            environment: [
                light.ibl_diffuse,
                light.ibl_specular,
                (light.environment_yaw_deg % 360.0) / 360.0,
                fade,
            ],
            light_dir: [light_dir.x, light_dir.y, light_dir.z, light.intensity],
            light_color: [
                light.color[0],
                light.color[1],
                light.color[2],
                if is_3d && light.shadows { 1.0 } else { 0.0 },
            ],
            mode_flags: [
                if is_3d { 1.0 } else { 0.0 },
                active_lights as f32,
                spot_shadow_idx as f32,
                light.ibl_intensity,
            ],
            fog_color: fog_linear,
            fog_params: [
                pp.fog_start,
                pp.fog_end,
                if use_post { 1.0 } else { 0.0 },
                CSM_NEAR_SPLIT_DIST,
            ],
            probe_center: Vec3::from_array(center)
                .extend(if has_env_sky { 1.0 } else { 0.0 })
                .to_array(),
            probe_extent: Vec3::from_array(extents).extend(count as f32).to_array(),
            point_lights: gpu_lights,
            cluster_scale: [
                clusters::X as f32 / render_width as f32,
                clusters::Y as f32 / render_height as f32,
                1. / self.quality.shadow_map_size.max(1) as f32,
                0.,
            ],
            mirror_center: plane
                .map(|p| Vec3::from_array(p.center).extend(p.strength).to_array())
                .unwrap_or_default(),
            mirror_extent: plane
                .map(|p| Vec3::from_array(p.half_extents).extend(p.ripple).to_array())
                .unwrap_or_default(),
            mirror_clock: [
                snapshot.elapsed_secs as f32,
                if plane.is_some_and(|p| p.water) {
                    1.
                } else {
                    0.
                },
                1.0 / render_width.max(1) as f32,
                1.0 / render_height.max(1) as f32,
            ],
            decals,
        };
        self.queue
            .write_buffer(&self.main_ubuf, 0, bytemuck::bytes_of(&main_uniforms));

        let debug_vertex_count = if !snapshot.debug_lines.is_empty() {
            let mut dverts = std::mem::take(&mut self.scene_scratch.debug_verts);
            dverts.clear();
            dverts.reserve(snapshot.debug_lines.len() * 2);
            for line in &snapshot.debug_lines {
                dverts.push(DebugVertex {
                    position: line.start,
                    color: line.color,
                });
                dverts.push(DebugVertex {
                    position: line.end,
                    color: line.color,
                });
            }
            self.debug_buf.upload(
                &self.device,
                &self.queue,
                bytemuck::cast_slice(&dverts),
                &[],
            );
            let count = dverts.len() as u32;
            self.scene_scratch.debug_verts = dverts;
            count
        } else {
            0
        };

        let hud_index_count = if !snapshot.hud.is_empty() {
            let (hv, hi) = build_hud_geometry(&snapshot.hud, width, height, &self.font_atlas);
            if !hi.is_empty() {
                self.hud_buf.upload(
                    &self.device,
                    &self.queue,
                    bytemuck::cast_slice(&hv),
                    bytemuck::cast_slice(&hi),
                );
            }
            hi.len() as u32
        } else {
            0
        };

        struct DrawSlot {
            pool_idx: usize,
            material_key: MaterialKey,
            cast_shadow: bool,
            mirror_visible: bool,
            index_count: u32,
        }

        let mut opaque_slots = Vec::new();
        let mut transparent_slots = Vec::new();
        let mut pool_cursor = 0usize;
        let mut push_batch = |mut b: MeshBatch, mirror_visible: bool, dst: &mut Vec<DrawSlot>| {
            if b.indices.is_empty() {
                self.scene_scratch.recycle_batch(b);
                return;
            }
            self.ensure_material_bg(&b.material_key);
            let pool_idx = pool_cursor;
            pool_cursor += 1;
            let vbytes = bytemuck::cast_slice(&b.vertices);
            let ibytes = bytemuck::cast_slice(&b.indices);
            if pool_idx >= self.batch_pool.len() {
                self.batch_pool.push(DynamicBatchBuffer::new(
                    &self.device,
                    vbytes.len() as u64,
                    ibytes.len() as u64,
                ));
            }
            self.batch_pool[pool_idx].upload(&self.device, &self.queue, vbytes, ibytes);
            let index_count = b.indices.len() as u32;
            let cast_shadow = b.cast_shadow;
            let material_key = std::mem::take(&mut b.material_key);
            dst.push(DrawSlot {
                pool_idx,
                material_key,
                cast_shadow,
                mirror_visible,
                index_count,
            });
            self.scene_scratch.recycle_batch(b);
        };
        for (b, mirror_visible) in opaque_batches.into_iter().zip(opaque_mirror_visible) {
            push_batch(b, mirror_visible, &mut opaque_slots);
        }
        for (_, b) in transparent_batches {
            push_batch(b, false, &mut transparent_slots);
        }

        struct InstancedDrawSlot {
            kind: SurfaceKind,
            encloses_camera: bool,
            min_depth: f32,
            mirror_needs_clip: bool,
            mesh_key: RigidKey,
            material_key: MaterialKey,
            shadows: [std::ops::Range<u32>; 3],
            instance_range: std::ops::Range<u32>,
            mirror_range: std::ops::Range<u32>,
        }

        let mut all_instances = std::mem::take(&mut self.instance_scratch);
        all_instances.clear();
        let mut instanced_opaque_slots: Vec<InstancedDrawSlot> = Vec::new();
        let mut instanced_transparent_slots: Vec<InstancedDrawSlot> = Vec::new();
        let mut previous_ranges = [0..0, 0..0, 0..0, 0..0, 0..0];
        let mut triangles = 0;
        let cam_pos_sort = Vec3::from_array(camera.position);
        for ib in instanced_batches {
            let InstancedBatch {
                mesh_key,
                material_key,
                encloses_camera,
                min_depth,
                mirror_needs_clip,
                mut instances,
            } = ib;
            let Some((_, mesh)) = self.static_meshes.get(&mesh_key) else {
                self.scene_scratch.recycle_instance_vec(instances);
                continue;
            };
            let triangle_count = mesh.surface.index_count / 3;
            if instances.is_empty() {
                self.scene_scratch.recycle_instance_vec(instances);
                continue;
            }
            self.ensure_material_bg(&material_key);
            let is_blend = material_key.alpha_mode == AlphaMode::Blend;
            if !is_blend && instances.len() > 1 {
                instances.sort_by(|(va, a), (vb, b)| {
                    let key = |v: Visibility, r: &InstanceRaw| -> f32 {
                        if v.0 & 1 != 0 {
                            let p = Vec3::new(r.model[3][0], r.model[3][1], r.model[3][2]);
                            (p - cam_pos_sort).length_squared()
                        } else {
                            f32::INFINITY
                        }
                    };
                    key(*va, a).total_cmp(&key(*vb, b))
                });
            }
            let [camera, near, far, spot, mirror_range] =
                pack_passes(&instances, &mut all_instances, &mut previous_ranges);
            self.scene_scratch.recycle_instance_vec(instances);
            triangles += u64::from(triangle_count) * camera.len() as u64;
            let visible = &all_instances[camera.start as usize..camera.end as usize];
            let mirror_vis = &all_instances[mirror_range.start as usize..mirror_range.end as usize];
            let slot = InstancedDrawSlot {
                kind: if material_key.alpha_mode != AlphaMode::Opaque
                    || visible
                        .iter()
                        .chain(mirror_vis)
                        .any(|inst| inst.tint[3] < 0.02)
                {
                    SurfaceKind::General
                } else if material_key.double_sided {
                    SurfaceKind::TwoSidedSolid
                } else if visible
                    .iter()
                    .chain(mirror_vis)
                    .all(|inst| Mat4::from_cols_array_2d(&inst.model).determinant() > 0.0)
                {
                    SurfaceKind::Solid
                } else {
                    // Mirrored geometry has reversed winding.
                    SurfaceKind::General
                },
                encloses_camera,
                min_depth,
                mirror_needs_clip,
                mesh_key,
                material_key,
                shadows: [near, far, spot],
                instance_range: camera,
                mirror_range,
            };
            if is_blend {
                instanced_transparent_slots.push(slot);
            } else {
                instanced_opaque_slots.push(slot);
            }
        }
        // Draw foreground first, then group by pipeline kind, putting non-enclosing objects
        // front-to-back before large enclosing backdrops/halls to maximize Early-Z rejection.
        instanced_opaque_slots.sort_by_key(|s| {
            (
                !s.material_key.camera_space,
                s.kind as u8,
                s.encloses_camera,
                s.min_depth.max(0.0).to_bits(),
            )
        });
        self.instance_stats = InstanceStats {
            draws: [0; 4],
            occluded_sections,
            lights_per_cluster,
            upload_bytes: 0,
            triangles,
        };
        self.upload_instances(&all_instances);

        struct SkinnedDrawSlot {
            solid: bool,
            mesh_key: (String, usize),
            material_key: MaterialKey,
            shadows: [std::ops::Range<u32>; 3],
            instance_range: std::ops::Range<u32>,
            mirror_range: std::ops::Range<u32>,
        }

        let mut all_skinned_instances = std::mem::take(&mut self.scene_scratch.skinned_instances);
        all_skinned_instances.clear();
        let mut skinned_opaque_slots: Vec<SkinnedDrawSlot> = Vec::new();
        let mut skinned_transparent_slots: Vec<SkinnedDrawSlot> = Vec::new();
        let mut prev_skinned_ranges = [0..0, 0..0, 0..0, 0..0, 0..0];
        for sb in skinned_batches {
            if sb.instances.is_empty() || !self.static_skinned_meshes.contains_key(&sb.mesh_key) {
                continue;
            }
            self.ensure_material_bg(&sb.material_key);
            let is_blend = sb.material_key.alpha_mode == AlphaMode::Blend;
            let [camera, near, far, spot, mirror_range] = pack_passes(
                &sb.instances,
                &mut all_skinned_instances,
                &mut prev_skinned_ranges,
            );
            let solid = sb.material_key.alpha_mode == AlphaMode::Opaque
                && all_skinned_instances[camera.start as usize..camera.end as usize]
                    .iter()
                    .all(|inst| inst.tint[3] >= 0.02);
            let slot = SkinnedDrawSlot {
                solid,
                mesh_key: sb.mesh_key,
                material_key: sb.material_key,
                shadows: if is_blend {
                    [0..0, 0..0, 0..0]
                } else {
                    [near, far, spot]
                },
                instance_range: camera,
                mirror_range: if is_blend { 0..0 } else { mirror_range },
            };
            if is_blend {
                if !slot.instance_range.is_empty() {
                    skinned_transparent_slots.push(slot);
                }
            } else {
                skinned_opaque_slots.push(slot);
            }
        }
        self.upload_skinned_instances(&all_skinned_instances);
        self.scene_scratch.skinned_instances = all_skinned_instances;
        self.profiler.mark_encode_start();

        // Pass 1: Active layers of 3-Layer Shadow Array (Layer 0 = CSM Near, Layer 1 = CSM Far, Layer 2 = Spotlight).
        // Rigid-only shadow layers are reusable across frames while their depth inputs match.
        // Mixed layers (static rigid geometry plus animated skinned/dynamic casters) cache the
        // static rigid depth buffer once stable across consecutive frames and overlay only the
        // dynamic casters on subsequent frames.
        let has_dynamic_shadow = opaque_slots.iter().any(|s| s.cast_shadow);
        const SHADOW_PASS_NAMES: [&str; 3] = ["shadow_near", "shadow_far", "shadow_spot"];
        let shadow_map_size = self.quality.shadow_map_size;
        for (layer, vp) in shadow_vps.iter().enumerate().take(active_shadow_layers) {
            let has_skinned_shadow = skinned_opaque_slots
                .iter()
                .any(|s| !s.shadows[layer].is_empty());
            let has_rigid_shadow = instanced_opaque_slots
                .iter()
                .any(|s| !s.shadows[layer].is_empty());
            let rigid_only = !has_dynamic_shadow && !has_skinned_shadow;
            let rigid_sig = {
                use std::hash::{Hash, Hasher};
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                hash.write(bytemuck::bytes_of(&vp.to_cols_array()));
                for slot in &instanced_opaque_slots {
                    if !slot.shadows[layer].is_empty() {
                        slot.mesh_key.hash(&mut hash);
                        (slot.kind as u8).hash(&mut hash);
                        self.static_meshes[&slot.mesh_key].0.hash(&mut hash);
                        slot.shadows[layer].len().hash(&mut hash);
                        for i in slot.shadows[layer].clone() {
                            hash.write(bytemuck::bytes_of(&all_instances[i as usize].model));
                        }
                    }
                }
                hash.finish()
            };

            let copy_full_layer =
                |encoder: &mut wgpu::CommandEncoder, src: &wgpu::Texture, dst: &wgpu::Texture| {
                    encoder.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: src,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: layer as u32,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: dst,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: layer as u32,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d {
                            width: shadow_map_size,
                            height: shadow_map_size,
                            depth_or_array_layers: 1,
                        },
                    );
                };
            let full_rect = [0, 0, shadow_map_size, shadow_map_size];

            if rigid_only {
                if self.shadow_signatures[layer] == Some(rigid_sig) {
                    continue;
                }
                self.shadow_signatures[layer] = Some(rigid_sig);
                self.shadow_prev_rigid_signatures[layer] = has_rigid_shadow.then_some(rigid_sig);
                if has_rigid_shadow
                    && self.shadow_static_signatures[layer] == Some(rigid_sig)
                    && let Some(restore_bgs) = self.shadow_static_restore_bgs.as_ref()
                {
                    if !self.shadow_dirty_rects[layer].is_empty() {
                        let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("kardyn-shadow-restore-pass"),
                            color_attachments: &[],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: &self.shadow_layer_views[layer],
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            timestamp_writes: self
                                .profiler
                                .pass_timestamp_writes(SHADOW_PASS_NAMES[layer]),
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        spass.set_pipeline(&self.shadow_restore_pipeline);
                        spass.set_bind_group(0, &restore_bgs[layer], &[]);
                        for &[rx, ry, rw, rh] in &self.shadow_dirty_rects[layer] {
                            if rw > 0 && rh > 0 {
                                spass.set_scissor_rect(rx, ry, rw, rh);
                                spass.draw(0..3, 0..1);
                            }
                        }
                        self.shadow_dirty_rects[layer].clear();
                    }
                    continue;
                }
                self.shadow_dirty_rects[layer].clear();
            } else {
                self.shadow_signatures[layer] = None;
            }

            let draw_rigid_shadow = |spass: &mut wgpu::RenderPass<'_>, draws_out: &mut usize| {
                if !has_rigid_shadow {
                    return;
                }
                spass.set_bind_group(0, &self.shadow_bgs[layer], &[]);
                spass.set_vertex_buffer(1, self.instance_buf.slice(..));
                let mut any_culled = false;
                let mut bound_uncull = false;
                for slot in &instanced_opaque_slots {
                    if slot.shadows[layer].is_empty() {
                        continue;
                    }
                    // Guaranteed-closed convex primitive solids can safely cull shadow back faces.
                    let cull_back = slot.kind == SurfaceKind::Solid
                        && (slot.mesh_key.0 == PRIM_BOX_KEY || slot.mesh_key.0 == PRIM_SPHERE_KEY);
                    if cull_back {
                        any_culled = true;
                        continue;
                    }
                    if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                        if !bound_uncull {
                            spass.set_pipeline(&self.instanced_shadow_pipeline);
                            bound_uncull = true;
                        }
                        *draws_out += 1;
                        let mesh = &mesh.shadow;
                        spass.set_vertex_buffer(0, mesh.vb.slice(..));
                        spass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                        spass.draw_indexed(0..mesh.index_count, 0, slot.shadows[layer].clone());
                    }
                }
                if any_culled {
                    spass.set_pipeline(&self.instanced_solid_shadow_pipeline);
                    for slot in &instanced_opaque_slots {
                        if slot.shadows[layer].is_empty() {
                            continue;
                        }
                        let cull_back = slot.kind == SurfaceKind::Solid
                            && (slot.mesh_key.0 == PRIM_BOX_KEY
                                || slot.mesh_key.0 == PRIM_SPHERE_KEY);
                        if !cull_back {
                            continue;
                        }
                        if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                            *draws_out += 1;
                            let mesh = &mesh.shadow;
                            spass.set_vertex_buffer(0, mesh.vb.slice(..));
                            spass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            spass.draw_indexed(0..mesh.index_count, 0, slot.shadows[layer].clone());
                        }
                    }
                }
            };

            let draw_dynamic_and_skinned_shadow = |spass: &mut wgpu::RenderPass<'_>| {
                if has_dynamic_shadow {
                    spass.set_pipeline(&self.shadow_pipeline);
                    spass.set_bind_group(0, &self.shadow_bgs[layer], &[]);
                    for slot in &opaque_slots {
                        if !slot.cast_shadow {
                            continue;
                        }
                        let bufs = &self.batch_pool[slot.pool_idx];
                        spass.set_vertex_buffer(0, bufs.vb.slice(..));
                        spass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                        spass.draw_indexed(0..slot.index_count, 0, 0..1);
                    }
                }
                if has_skinned_shadow {
                    spass.set_pipeline(&self.skinned_shadow_pipeline);
                    spass.set_bind_group(0, &self.shadow_bgs[layer], &[]);
                    spass.set_bind_group(1, &self.skin_bg, &[]);
                    spass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                    for slot in &skinned_opaque_slots {
                        if slot.shadows[layer].is_empty() {
                            continue;
                        }
                        if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key) {
                            let mesh = &mesh.shadow;
                            spass.set_vertex_buffer(0, mesh.vb.slice(..));
                            spass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            spass.draw_indexed(0..mesh.index_count, 0, slot.shadows[layer].clone());
                        }
                    }
                }
            };

            let cur_dirty_rects: Vec<[u32; 4]> =
                if has_dynamic_shadow || skinned_shadow_unbounded[layer] {
                    vec![full_rect]
                } else {
                    shadow_dirty_rects_for_aabbs(*vp, shadow_map_size, &skinned_shadow_aabbs[layer])
                };

            if !rigid_only
                && has_rigid_shadow
                && self.shadow_static_signatures[layer] == Some(rigid_sig)
                && let Some(restore_bgs) = self.shadow_static_restore_bgs.as_ref()
            {
                // Static rigid depth cache hit: restore only the previously dirtied scissor rects
                // inside the same render pass and overlay dynamic/skinned casters only.
                let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-shadow-dynamic-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.shadow_layer_views[layer],
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: self
                        .profiler
                        .pass_timestamp_writes(SHADOW_PASS_NAMES[layer]),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if !self.shadow_dirty_rects[layer].is_empty() {
                    spass.set_pipeline(&self.shadow_restore_pipeline);
                    spass.set_bind_group(0, &restore_bgs[layer], &[]);
                    for &[rx, ry, rw, rh] in &self.shadow_dirty_rects[layer] {
                        if rw > 0 && rh > 0 {
                            spass.set_scissor_rect(rx, ry, rw, rh);
                            spass.draw(0..3, 0..1);
                        }
                    }
                    spass.set_scissor_rect(0, 0, shadow_map_size, shadow_map_size);
                }
                self.shadow_dirty_rects[layer] = cur_dirty_rects;
                draw_dynamic_and_skinned_shadow(&mut spass);
                continue;
            }

            if !rigid_only
                && has_rigid_shadow
                && self.shadow_prev_rigid_signatures[layer] == Some(rigid_sig)
            {
                // Rigid shadow inputs remained identical for two consecutive frames: populate static cache.
                if self.shadow_static_tex.is_none() {
                    let static_tex = self.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("kardyn-shadow-static-array"),
                        size: wgpu::Extent3d {
                            width: shadow_map_size,
                            height: shadow_map_size,
                            depth_or_array_layers: 3,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: self.depth_format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_SRC
                            | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    });
                    let views = std::array::from_fn(|l| {
                        static_tex.create_view(&wgpu::TextureViewDescriptor {
                            label: Some("kardyn-shadow-static-layer-view"),
                            dimension: Some(wgpu::TextureViewDimension::D2),
                            base_array_layer: l as u32,
                            array_layer_count: Some(1),
                            ..Default::default()
                        })
                    });
                    let bgs = std::array::from_fn(|l| {
                        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("kardyn-shadow-restore-bg"),
                            layout: &self.shadow_restore_bgl,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&views[l]),
                            }],
                        })
                    });
                    self.shadow_static_layer_views = Some(views);
                    self.shadow_static_restore_bgs = Some(bgs);
                    self.shadow_static_tex = Some(static_tex);
                }
                {
                    let static_views = self.shadow_static_layer_views.as_ref().unwrap();
                    let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-shadow-static-bake"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &static_views[layer],
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    draw_rigid_shadow(&mut spass, &mut self.instance_stats.draws[layer + 1]);
                }
                self.shadow_static_signatures[layer] = Some(rigid_sig);
                let static_tex = self.shadow_static_tex.as_ref().unwrap();
                copy_full_layer(encoder, static_tex, self.shadow_array_view.texture());
                self.shadow_dirty_rects[layer] = cur_dirty_rects;
                let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-shadow-dynamic-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.shadow_layer_views[layer],
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: self
                        .profiler
                        .pass_timestamp_writes(SHADOW_PASS_NAMES[layer]),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                draw_dynamic_and_skinned_shadow(&mut spass);
                continue;
            }

            self.shadow_static_signatures[layer] = None;
            self.shadow_prev_rigid_signatures[layer] = has_rigid_shadow.then_some(rigid_sig);
            self.shadow_dirty_rects[layer].clear();
            let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kardyn-shadow-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_layer_views[layer],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: self
                    .profiler
                    .pass_timestamp_writes(SHADOW_PASS_NAMES[layer]),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            draw_rigid_shadow(&mut spass, &mut self.instance_stats.draws[layer + 1]);
            draw_dynamic_and_skinned_shadow(&mut spass);
        }

        self.instance_scratch = std::mem::replace(&mut self.previous_instances, all_instances);
        let draw = |pass: &mut wgpu::RenderPass<'_>,
                    material: &MaterialKey,
                    count: u32,
                    instances: std::ops::Range<u32>,
                    vp_w: u32,
                    vp_h: u32| {
            if material.camera_space {
                pass.set_viewport(0.0, 0.0, vp_w as f32, vp_h as f32, 0.0, world_min * 0.99);
            }
            pass.draw_indexed(0..count, 0, instances);
            if material.camera_space {
                pass.set_viewport(0.0, 0.0, vp_w as f32, vp_h as f32, world_min, 1.0);
            }
        };
        // Mirror the world, then flip clip Y to preserve triangle winding. Render into a
        // dedicated half-resolution reflection target to cut fragment and bandwidth cost.
        if let Some((p, mirror_vp, _)) = mirror_plan {
            let (mw, mh) = mirror_size;
            if self
                .mirror
                .as_ref()
                .is_none_or(|m| m.size != mirror_size || m.env != self.env_cache_key)
            {
                let texture = self
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("planar-reflection"),
                        size: wgpu::Extent3d {
                            width: mw,
                            height: mh,
                            depth_or_array_layers: 1,
                        },
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba16Float,
                        sample_count: 1,
                        mip_level_count: 1,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    })
                    .create_view(&Default::default());
                let depth = self
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("planar-reflection-depth"),
                        size: wgpu::Extent3d {
                            width: mw,
                            height: mh,
                            depth_or_array_layers: 1,
                        },
                        dimension: wgpu::TextureDimension::D2,
                        format: self.depth_format,
                        sample_count: 1,
                        mip_level_count: 1,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    })
                    .create_view(&Default::default());
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("mirror-camera"),
                    size: self.main_ubuf.size(),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let mirror_cluster_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("mirror-light-clusters"),
                    size: self.cluster_buf.size(),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bind =
                    |buf: &wgpu::Buffer, cbuf: &wgpu::Buffer, view: Option<&wgpu::TextureView>| {
                        create_main_frame_bg(
                            &self.device,
                            &self.main_frame_bgl,
                            buf,
                            cbuf,
                            &self.shadow_array_view,
                            &self.shadow_sampler,
                            &self.env_view,
                            &self.env_sampler,
                            view,
                        )
                    };
                self.mirror = Some(MirrorTargets {
                    size: mirror_size,
                    env: self.env_cache_key.clone(),
                    capture: bind(&buffer, &mirror_cluster_buf, None),
                    surface: bind(&self.main_ubuf, &self.cluster_buf, Some(&texture)),
                    texture,
                    depth,
                    buffer,
                    cluster_buf: mirror_cluster_buf,
                });
            }
            let mut reflected = main_uniforms;
            reflected.camera_pos[1] = 2. * p.center[1] - camera.position[1];
            reflected.view_proj = mirror_vp.to_cols_array_2d();
            reflected.inv_view_proj = mirror_vp.inverse().to_cols_array_2d();
            // Keep the capture linear even when the main pass tonemaps inline.
            reflected.fog_params[2] = 1.;
            reflected.mirror_center[3] = -1.;
            reflected.cluster_scale = [
                clusters::X as f32 / mw as f32,
                clusters::Y as f32 / mh as f32,
                1. / self.quality.shadow_map_size.max(1) as f32,
                0.,
            ];
            if active_lights > 0 {
                clusters::build_into(
                    &mut self.cluster_scratch,
                    &gpu_lights[..active_lights],
                    mirror_vp,
                    proj_mat,
                    [mw, mh],
                    self.reference_mode,
                );
                self.queue.write_buffer(
                    &self.mirror.as_ref().unwrap().cluster_buf,
                    0,
                    bytemuck::cast_slice(&self.cluster_scratch),
                );
            }
            self.queue.write_buffer(
                &self.mirror.as_ref().unwrap().buffer,
                0,
                bytemuck::bytes_of(&reflected),
            );
        }
        let mirror = self.mirror.as_ref().filter(|_| mirror_plan.is_some());
        let mirror_scissor = mirror_plan.map(|(_, _, c)| c.scissor);
        let surface_bg = mirror.map_or(&self.main_frame_bg, |m| &m.surface);
        // Pass 2+: Main MSAA render pass (with optional HDR bloom + SSAO + ACES composite).
        let msaa_depth_view = self.msaa_depth_view.as_ref().unwrap();
        let bg = snapshot.background;
        if use_post {
            // Blur offsets stay in half-resolution units to preserve the screen-space radius.
            let bw = (render_width / 2).max(1) as f32;
            let bh = (render_height / 2).max(1) as f32;
            let params0 = [
                pp.exposure,
                eff_bloom_intensity,
                pp.bloom_threshold,
                if pp.tonemap || eff_bloom_intensity > 0.0 || eff_ssao_intensity > 0.0 {
                    1.0
                } else {
                    0.0
                },
            ];
            let u_extract = PostUniforms {
                params0,
                params1: [0.0; 4],
            };
            let u_blur_h = PostUniforms {
                params0,
                params1: [1.5 / bw, 0.0, 0.0, 0.0],
            };
            let u_blur_v = PostUniforms {
                params0,
                params1: [0.0, 1.5 / bh, 0.0, 0.0],
            };
            let u_comp = PostUniforms {
                params0,
                params1: [0.0, 0.0, if occlusion { 1. } else { 0. }, 0.0],
            };
            let u_ssao = SsaoUniforms {
                strength: [eff_ssao_intensity, 0., 0., 0.],
                sun: (proj_mat.inverse() * view_proj)
                    .transform_vector3(light_dir)
                    .extend(contact)
                    .to_array(),
                proj: proj_mat.to_cols_array_2d(),
                inv_proj: inv_proj_mat.to_cols_array_2d(),
                params: [
                    render_width as f32,
                    render_height as f32,
                    pp.ssao_radius,
                    world_min,
                ],
            };
            self.queue
                .write_buffer(&self.post_ubuf_extract, 0, bytemuck::bytes_of(&u_extract));
            self.queue
                .write_buffer(&self.post_ubuf_blur_h, 0, bytemuck::bytes_of(&u_blur_h));
            self.queue
                .write_buffer(&self.post_ubuf_blur_v, 0, bytemuck::bytes_of(&u_blur_v));
            self.queue
                .write_buffer(&self.post_ubuf_comp, 0, bytemuck::bytes_of(&u_comp));
            self.queue
                .write_buffer(&self.ssao_ubuf, 0, bytemuck::bytes_of(&u_ssao));
        }

        // 2a. Only the capture needs HDR when post-processing is off. Leave the
        // main pass on its original path so colors outside the plane stay identical.
        if use_post || mirror.is_some() {
            for capture in [true, false] {
                let (frame_bg, color_view, resolve_target, depth_view, (vp_w, vp_h)) =
                    match (capture, mirror) {
                        (true, Some(m)) => (&m.capture, &m.texture, None, &m.depth, m.size),
                        (false, _) if use_post => {
                            let resolve = self.hdr_resolve_view.as_ref().unwrap();
                            (
                                surface_bg,
                                self.hdr_msaa_view.as_ref().unwrap_or(resolve),
                                (self.samples > 1).then_some(resolve),
                                msaa_depth_view,
                                (render_width, render_height),
                            )
                        }
                        _ => continue,
                    };
                // Only run a separate depth pre-pass for the 1x-MSAA planar reflection when the
                // scissor covers enough pixels and alpha-masked geometry is present to amortize
                // the extra vertex pass over foliage overdraw savings.
                let capture_scissor_px = mirror_scissor
                    .map_or(u64::from(vp_w) * u64::from(vp_h), |[_, _, sw, sh]| {
                        u64::from(sw) * u64::from(sh)
                    });
                let has_capture_mask = instanced_opaque_slots.iter().any(|s| {
                    !s.material_key.camera_space
                        && !s.mirror_range.is_empty()
                        && s.kind == SurfaceKind::General
                });
                let has_capture_depth_prepass =
                    capture && has_capture_mask && capture_scissor_px >= 48_000;
                if has_capture_depth_prepass {
                    let mut dpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-planar-reflection-depth-prepass"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: self
                            .profiler
                            .pass_timestamp_writes("planar_reflection_depth"),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    dpass.set_viewport(0.0, 0.0, vp_w as f32, vp_h as f32, world_min, 1.0);
                    if let Some([sx, sy, sw, sh]) = mirror_scissor {
                        dpass.set_scissor_rect(sx, sy, sw, sh);
                    }
                    if !opaque_slots.is_empty() {
                        let mut bound_dyn = false;
                        for slot in &opaque_slots {
                            if !slot.mirror_visible || slot.material_key.camera_space {
                                continue;
                            }
                            if !bound_dyn {
                                dpass.set_pipeline(&self.depth_capture_main_pipeline);
                                dpass.set_bind_group(0, frame_bg, &[]);
                                bound_dyn = true;
                            }
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            let bufs = &self.batch_pool[slot.pool_idx];
                            dpass.set_bind_group(1, mat_bg, &[]);
                            dpass.set_vertex_buffer(0, bufs.vb.slice(..));
                            dpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                            draw(
                                &mut dpass,
                                &slot.material_key,
                                slot.index_count,
                                0..1,
                                vp_w,
                                vp_h,
                            );
                        }
                    }
                    if !instanced_opaque_slots.is_empty() {
                        dpass.set_bind_group(0, frame_bg, &[]);
                        dpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                        let mut bound: Option<(SurfaceKind, bool)> = None;
                        for slot in &instanced_opaque_slots {
                            if slot.material_key.camera_space
                                || slot.mirror_range.is_empty()
                                || slot.kind == SurfaceKind::General
                            {
                                continue;
                            }
                            let clip = slot.mirror_needs_clip;
                            if bound != Some((slot.kind, clip)) {
                                bound = Some((slot.kind, clip));
                                dpass.set_pipeline(match (slot.kind, clip) {
                                    (SurfaceKind::Solid, false) => {
                                        &self.depth_capture_solid_noclip_pipeline
                                    }
                                    (SurfaceKind::Solid, true) => {
                                        &self.depth_capture_solid_clip_pipeline
                                    }
                                    (SurfaceKind::TwoSidedSolid, false) => {
                                        &self.depth_capture_two_sided_noclip_pipeline
                                    }
                                    (SurfaceKind::TwoSidedSolid, true) => {
                                        &self.depth_capture_two_sided_clip_pipeline
                                    }
                                    (SurfaceKind::General, _) => unreachable!(),
                                });
                            }
                            if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                                if clip {
                                    let mat_bg = self
                                        .material_bgs
                                        .get(&slot.material_key)
                                        .map(|(_, bg)| bg)
                                        .unwrap_or(&self.default_material_bg);
                                    dpass.set_bind_group(1, mat_bg, &[]);
                                    let mesh = &mesh.surface;
                                    dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                    dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                    draw(
                                        &mut dpass,
                                        &slot.material_key,
                                        mesh.index_count,
                                        slot.mirror_range.clone(),
                                        vp_w,
                                        vp_h,
                                    );
                                } else {
                                    let mesh = &mesh.shadow;
                                    dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                    dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                    draw(
                                        &mut dpass,
                                        &slot.material_key,
                                        mesh.index_count,
                                        slot.mirror_range.clone(),
                                        vp_w,
                                        vp_h,
                                    );
                                }
                            }
                        }
                    }
                    if !skinned_opaque_slots.is_empty() {
                        let mut bound_sk = false;
                        for slot in &skinned_opaque_slots {
                            if slot.material_key.camera_space || slot.mirror_range.is_empty() {
                                continue;
                            }
                            if !bound_sk {
                                dpass.set_pipeline(&self.depth_capture_skinned_pipeline);
                                dpass.set_bind_group(0, frame_bg, &[]);
                                dpass.set_bind_group(2, &self.skin_bg, &[]);
                                dpass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                                bound_sk = true;
                            }
                            if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key)
                            {
                                let mesh = &mesh.surface;
                                let mat_bg = self
                                    .material_bgs
                                    .get(&slot.material_key)
                                    .map(|(_, bg)| bg)
                                    .unwrap_or(&self.default_material_bg);
                                dpass.set_bind_group(1, mat_bg, &[]);
                                dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                draw(
                                    &mut dpass,
                                    &slot.material_key,
                                    mesh.index_count,
                                    slot.mirror_range.clone(),
                                    vp_w,
                                    vp_h,
                                );
                            }
                        }
                    }
                    if !instanced_opaque_slots.is_empty() {
                        // 0 = noclip compact mask, 1 = noclip surface fallback, 2 = clip surface
                        let mut bound_mask: Option<u8> = None;
                        for slot in &instanced_opaque_slots {
                            if slot.material_key.camera_space
                                || slot.mirror_range.is_empty()
                                || slot.kind != SurfaceKind::General
                            {
                                continue;
                            }
                            if let Some((_, rigid)) = self.static_meshes.get(&slot.mesh_key) {
                                let (mode, mesh) = if slot.mirror_needs_clip {
                                    (2u8, &rigid.surface)
                                } else if let Some(m) = &rigid.mask {
                                    (0u8, m)
                                } else {
                                    (1u8, &rigid.surface)
                                };
                                if bound_mask.is_none() {
                                    dpass.set_bind_group(0, frame_bg, &[]);
                                    dpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                                }
                                if bound_mask != Some(mode) {
                                    bound_mask = Some(mode);
                                    dpass.set_pipeline(match mode {
                                        0 => &self.depth_capture_mask_noclip_pipeline,
                                        1 => &self.depth_capture_mask_noclip_surface_pipeline,
                                        _ => &self.depth_capture_mask_pipeline,
                                    });
                                }
                                let mat_bg = self
                                    .material_bgs
                                    .get(&slot.material_key)
                                    .map(|(_, bg)| bg)
                                    .unwrap_or(&self.default_material_bg);
                                dpass.set_bind_group(1, mat_bg, &[]);
                                dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                draw(
                                    &mut dpass,
                                    &slot.material_key,
                                    mesh.index_count,
                                    slot.mirror_range.clone(),
                                    vp_w,
                                    vp_h,
                                );
                            }
                        }
                    }
                }
                let has_depth_prepass = !capture
                    && (!opaque_slots.is_empty()
                        || instanced_opaque_slots
                            .iter()
                            .any(|s| !s.instance_range.is_empty())
                        || skinned_opaque_slots
                            .iter()
                            .any(|s| !s.instance_range.is_empty()));
                if has_depth_prepass {
                    let mut dpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-depth-prepass"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: self.profiler.pass_timestamp_writes("depth_prepass"),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    dpass.set_viewport(0.0, 0.0, vp_w as f32, vp_h as f32, world_min, 1.0);
                    if !opaque_slots.is_empty() {
                        dpass.set_pipeline(&self.depth_main_pipeline);
                        dpass.set_bind_group(0, frame_bg, &[]);
                        for slot in &opaque_slots {
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            let bufs = &self.batch_pool[slot.pool_idx];
                            dpass.set_bind_group(1, mat_bg, &[]);
                            dpass.set_vertex_buffer(0, bufs.vb.slice(..));
                            dpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                            draw(
                                &mut dpass,
                                &slot.material_key,
                                slot.index_count,
                                0..1,
                                vp_w,
                                vp_h,
                            );
                        }
                    }
                    if !instanced_opaque_slots.is_empty() {
                        dpass.set_bind_group(0, frame_bg, &[]);
                        dpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                        let mut bound: Option<SurfaceKind> = None;
                        for slot in &instanced_opaque_slots {
                            if slot.kind == SurfaceKind::General || slot.instance_range.is_empty() {
                                continue;
                            }
                            if bound != Some(slot.kind) {
                                bound = Some(slot.kind);
                                dpass.set_pipeline(match slot.kind {
                                    SurfaceKind::Solid => &self.depth_solid_pipeline,
                                    SurfaceKind::TwoSidedSolid => &self.depth_two_sided_pipeline,
                                    SurfaceKind::General => unreachable!(),
                                });
                            }
                            if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                                let mesh = &mesh.shadow;
                                dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                draw(
                                    &mut dpass,
                                    &slot.material_key,
                                    mesh.index_count,
                                    slot.instance_range.clone(),
                                    vp_w,
                                    vp_h,
                                );
                            }
                        }
                    }
                    if !skinned_opaque_slots.is_empty() {
                        let mut bound_solid = false;
                        for slot in &skinned_opaque_slots {
                            if !slot.solid || slot.instance_range.is_empty() {
                                continue;
                            }
                            if !bound_solid {
                                dpass.set_pipeline(&self.depth_skinned_pipeline);
                                dpass.set_bind_group(0, frame_bg, &[]);
                                dpass.set_bind_group(1, &self.default_material_bg, &[]);
                                dpass.set_bind_group(2, &self.skin_bg, &[]);
                                dpass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                                bound_solid = true;
                            }
                            if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key)
                            {
                                let mesh = &mesh.shadow;
                                dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                draw(
                                    &mut dpass,
                                    &slot.material_key,
                                    mesh.index_count,
                                    slot.instance_range.clone(),
                                    vp_w,
                                    vp_h,
                                );
                            }
                        }
                    }
                    if !instanced_opaque_slots.is_empty() {
                        let mut bound_mask: Option<bool> = None;
                        for slot in &instanced_opaque_slots {
                            if slot.kind != SurfaceKind::General || slot.instance_range.is_empty() {
                                continue;
                            }
                            if let Some((_, rigid)) = self.static_meshes.get(&slot.mesh_key) {
                                let (use_compact, mesh) = match &rigid.mask {
                                    Some(m) => (true, m),
                                    None => (false, &rigid.surface),
                                };
                                if bound_mask.is_none() {
                                    dpass.set_bind_group(0, frame_bg, &[]);
                                    dpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                                }
                                if bound_mask != Some(use_compact) {
                                    bound_mask = Some(use_compact);
                                    dpass.set_pipeline(if use_compact {
                                        &self.depth_mask_pipeline
                                    } else {
                                        &self.depth_mask_surface_pipeline
                                    });
                                }
                                let mat_bg = self
                                    .material_bgs
                                    .get(&slot.material_key)
                                    .map(|(_, bg)| bg)
                                    .unwrap_or(&self.default_material_bg);
                                dpass.set_bind_group(1, mat_bg, &[]);
                                dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                draw(
                                    &mut dpass,
                                    &slot.material_key,
                                    mesh.index_count,
                                    slot.instance_range.clone(),
                                    vp_w,
                                    vp_h,
                                );
                            }
                        }
                    }
                    if !skinned_opaque_slots.is_empty() {
                        let mut bound_sk_mask = false;
                        for slot in &skinned_opaque_slots {
                            if slot.solid || slot.instance_range.is_empty() {
                                continue;
                            }
                            if !bound_sk_mask {
                                dpass.set_pipeline(&self.depth_skinned_mask_pipeline);
                                dpass.set_bind_group(0, frame_bg, &[]);
                                dpass.set_bind_group(2, &self.skin_bg, &[]);
                                dpass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                                bound_sk_mask = true;
                            }
                            if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key)
                            {
                                let mesh = &mesh.surface;
                                let mat_bg = self
                                    .material_bgs
                                    .get(&slot.material_key)
                                    .map(|(_, bg)| bg)
                                    .unwrap_or(&self.default_material_bg);
                                dpass.set_bind_group(1, mat_bg, &[]);
                                dpass.set_vertex_buffer(0, mesh.vb.slice(..));
                                dpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                                draw(
                                    &mut dpass,
                                    &slot.material_key,
                                    mesh.index_count,
                                    slot.instance_range.clone(),
                                    vp_w,
                                    vp_h,
                                );
                            }
                        }
                    }
                }
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if capture {
                        "kardyn-planar-reflection-pass"
                    } else {
                        "kardyn-hdr-main-pass"
                    }),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color_view,
                        depth_slice: None,
                        resolve_target,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: bg[0].powf(2.2) as f64,
                                g: bg[1].powf(2.2) as f64,
                                b: bg[2].powf(2.2) as f64,
                                a: bg[3] as f64,
                            }),
                            store: if resolve_target.is_some() {
                                wgpu::StoreOp::Discard
                            } else {
                                wgpu::StoreOp::Store
                            },
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: if has_depth_prepass || has_capture_depth_prepass {
                                wgpu::LoadOp::Load
                            } else {
                                wgpu::LoadOp::Clear(1.0)
                            },
                            store: if occlusion && !capture {
                                wgpu::StoreOp::Store
                            } else {
                                wgpu::StoreOp::Discard
                            },
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: self.profiler.pass_timestamp_writes(if capture {
                        "planar_reflection"
                    } else {
                        "hdr_main"
                    }),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                rpass.set_viewport(0.0, 0.0, vp_w as f32, vp_h as f32, world_min, 1.0);
                if capture && let Some([sx, sy, sw, sh]) = mirror_scissor {
                    rpass.set_scissor_rect(sx, sy, sw, sh);
                }

                let capture_pipes = if has_capture_depth_prepass {
                    &self.capture_prepass
                } else {
                    &self.capture_direct
                };

                // Opaque & Mask dynamic batches
                rpass.set_pipeline(if capture {
                    &capture_pipes.main
                } else {
                    &self.main_hdr_pipeline
                });
                rpass.set_bind_group(0, frame_bg, &[]);
                for slot in &opaque_slots {
                    if capture && (!slot.mirror_visible || slot.material_key.camera_space) {
                        continue;
                    }
                    let mat_bg = self
                        .material_bgs
                        .get(&slot.material_key)
                        .map(|(_, bg)| bg)
                        .unwrap_or(&self.default_material_bg);
                    let bufs = &self.batch_pool[slot.pool_idx];
                    rpass.set_bind_group(1, mat_bg, &[]);
                    rpass.set_vertex_buffer(0, bufs.vb.slice(..));
                    rpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                    draw(
                        &mut rpass,
                        &slot.material_key,
                        slot.index_count,
                        0..1,
                        vp_w,
                        vp_h,
                    );
                }

                // Opaque & Mask instanced static meshes
                if !instanced_opaque_slots.is_empty() {
                    rpass.set_bind_group(0, frame_bg, &[]);
                    rpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                    let mut bound_pipe: Option<(SurfaceKind, bool)> = None;
                    for slot in &instanced_opaque_slots {
                        let range = if capture {
                            if slot.material_key.camera_space {
                                continue;
                            }
                            &slot.mirror_range
                        } else {
                            &slot.instance_range
                        };
                        if range.is_empty() {
                            continue;
                        }
                        let clip = capture && slot.mirror_needs_clip;
                        if bound_pipe != Some((slot.kind, clip)) {
                            bound_pipe = Some((slot.kind, clip));
                            let pipeline = match (capture, slot.kind, clip) {
                                (false, SurfaceKind::Solid, _) => &self.solid_hdr_pipeline,
                                (true, SurfaceKind::Solid, false) => &capture_pipes.solid_noclip,
                                (true, SurfaceKind::Solid, true) => &capture_pipes.solid_clip,
                                (false, SurfaceKind::TwoSidedSolid, _) => {
                                    &self.two_sided_hdr_pipeline
                                }
                                (true, SurfaceKind::TwoSidedSolid, false) => {
                                    &capture_pipes.two_sided_noclip
                                }
                                (true, SurfaceKind::TwoSidedSolid, true) => {
                                    &capture_pipes.two_sided_clip
                                }
                                (false, SurfaceKind::General, _) => &self.instanced_hdr_pipeline,
                                (true, SurfaceKind::General, false) => {
                                    &capture_pipes.general_noclip
                                }
                                (true, SurfaceKind::General, true) => &capture_pipes.general_clip,
                            };
                            rpass.set_pipeline(pipeline);
                        }
                        if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                            if !capture {
                                self.instance_stats.draws[0] += 1;
                            }
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                range.clone(),
                                vp_w,
                                vp_h,
                            );
                        }
                    }
                }

                // Opaque & Mask GPU-skinned meshes
                if !skinned_opaque_slots.is_empty() {
                    let mut bound_skinned: Option<bool> = None;
                    for slot in &skinned_opaque_slots {
                        let range = if capture {
                            if slot.material_key.camera_space {
                                continue;
                            }
                            &slot.mirror_range
                        } else {
                            &slot.instance_range
                        };
                        if range.is_empty() {
                            continue;
                        }
                        let use_solid = !capture && slot.solid;
                        if bound_skinned != Some(use_solid) {
                            if bound_skinned.is_none() {
                                rpass.set_bind_group(0, frame_bg, &[]);
                                rpass.set_bind_group(2, &self.skin_bg, &[]);
                                rpass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                            }
                            rpass.set_pipeline(if capture {
                                &capture_pipes.skinned
                            } else if use_solid {
                                &self.skinned_solid_hdr_pipeline
                            } else {
                                &self.skinned_hdr_pipeline
                            });
                            bound_skinned = Some(use_solid);
                        }
                        if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key) {
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                range.clone(),
                                vp_w,
                                vp_h,
                            );
                        }
                    }
                }

                // Sorted transparent instanced meshes (depth_write = false)
                if has_env_sky {
                    rpass.set_pipeline(if capture {
                        &self.sky_capture_hdr_pipeline
                    } else {
                        &self.sky_hdr_pipeline
                    });
                    rpass.set_bind_group(0, frame_bg, &[]);
                    rpass.draw(0..3, 0..1);
                }

                if capture {
                    continue;
                }
                if !instanced_transparent_slots.is_empty() {
                    rpass.set_pipeline(&self.instanced_transparent_hdr_pipeline);
                    rpass.set_bind_group(0, frame_bg, &[]);
                    rpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                    for slot in &instanced_transparent_slots {
                        if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                            self.instance_stats.draws[0] += 1;
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                slot.instance_range.clone(),
                                vp_w,
                                vp_h,
                            );
                        }
                    }
                }

                // Sorted transparent GPU-skinned meshes (depth_write = false)
                if !skinned_transparent_slots.is_empty() {
                    rpass.set_pipeline(&self.skinned_transparent_hdr_pipeline);
                    rpass.set_bind_group(0, frame_bg, &[]);
                    rpass.set_bind_group(2, &self.skin_bg, &[]);
                    rpass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                    for slot in &skinned_transparent_slots {
                        if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key) {
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                slot.instance_range.clone(),
                                vp_w,
                                vp_h,
                            );
                        }
                    }
                }

                // Back-to-front sorted transparent primitives & glowing particle billboards
                if !transparent_slots.is_empty() {
                    rpass.set_pipeline(&self.transparent_hdr_pipeline);
                    rpass.set_bind_group(0, frame_bg, &[]);
                    for slot in &transparent_slots {
                        let mat_bg = self
                            .material_bgs
                            .get(&slot.material_key)
                            .map(|(_, bg)| bg)
                            .unwrap_or(&self.default_material_bg);
                        let bufs = &self.batch_pool[slot.pool_idx];
                        rpass.set_bind_group(1, mat_bg, &[]);
                        rpass.set_vertex_buffer(0, bufs.vb.slice(..));
                        rpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                        draw(
                            &mut rpass,
                            &slot.material_key,
                            slot.index_count,
                            0..1,
                            vp_w,
                            vp_h,
                        );
                    }
                }

                if debug_vertex_count > 0 {
                    rpass.set_pipeline(&self.debug_hdr_pipeline);
                    rpass.set_bind_group(0, frame_bg, &[]);
                    rpass.set_vertex_buffer(0, self.debug_buf.vb.slice(..));
                    rpass.draw(0..debug_vertex_count, 0..1);
                }
            }
        }

        if use_post {
            let bloom_a_view = self.bloom_a_view.as_ref().unwrap();
            let bloom_b_view = self.bloom_b_view.as_ref().unwrap();
            let ssao_a_view = self.ssao_a_view.as_ref().unwrap();
            let ssao_b_view = self.ssao_b_view.as_ref().unwrap();

            // 2b. Screen-Space Ambient Occlusion (SSAO) from stored depth + 1 smooth blur pass.
            if occlusion {
                self.ssao_cleared_white = false;
                if let (Some(resolve_pipe), Some(resolve_bg), Some(depth_r32_view)) = (
                    self.ssao_depth_resolve_pipeline.as_ref(),
                    self.ssao_depth_resolve_bg.as_ref(),
                    self.ssao_depth_view.as_ref(),
                ) {
                    let mut dpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-ssao-depth-resolve"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: depth_r32_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self.profiler.pass_timestamp_writes("ssao_depth"),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    dpass.set_pipeline(resolve_pipe);
                    dpass.set_bind_group(0, resolve_bg, &[]);
                    dpass.draw(0..3, 0..1);
                }
                {
                    let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-ssao-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: ssao_a_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self.profiler.pass_timestamp_writes("ssao"),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    spass.set_pipeline(&self.ssao_pipeline);
                    spass.set_bind_group(0, self.ssao_bg.as_ref().unwrap(), &[]);
                    spass.draw(0..3, 0..1);
                }
                {
                    let mut hpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-ssao-blur-h"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: ssao_b_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self.profiler.pass_timestamp_writes("ssao_blur_h"),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    hpass.set_pipeline(&self.ao_blur);
                    hpass.set_bind_group(0, self.post_bg_ssao_h.as_ref().unwrap(), &[]);
                    hpass.draw(0..3, 0..1);
                }
                {
                    let mut vpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-ssao-blur-v"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: ssao_a_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self.profiler.pass_timestamp_writes("ssao_blur_v"),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    vpass.set_pipeline(&self.ao_blur);
                    vpass.set_bind_group(0, self.post_bg_ssao_v.as_ref().unwrap(), &[]);
                    vpass.draw(0..3, 0..1);
                }
            } else if !self.ssao_cleared_white {
                let _spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-ssao-clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: ssao_a_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: self.profiler.pass_timestamp_writes("ssao_clear"),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                self.ssao_cleared_white = true;
            }

            // 2c-2d. Bright-pass extract + ping-pong separable Gaussian blur iterations.
            if eff_bloom_intensity > 0.0 {
                self.bloom_cleared_black = false;
                {
                    let mut bpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("kardyn-bloom-extract"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: bloom_a_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self.profiler.pass_timestamp_writes("bloom_extract"),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    bpass.set_pipeline(&self.post_bright_pipeline);
                    bpass.set_bind_group(0, self.post_bg_extract.as_ref().unwrap(), &[]);
                    bpass.draw(0..3, 0..1);
                }
                for _ in 0..self.quality.bloom_blur_passes {
                    {
                        let mut hpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("kardyn-bloom-blur-h"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: bloom_b_view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: self.profiler.pass_timestamp_writes("bloom_blur_h"),
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        hpass.set_pipeline(&self.post_blur_pipeline);
                        hpass.set_bind_group(0, self.post_bg_blur_h.as_ref().unwrap(), &[]);
                        hpass.draw(0..3, 0..1);
                    }
                    {
                        let mut vpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("kardyn-bloom-blur-v"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: bloom_a_view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: self.profiler.pass_timestamp_writes("bloom_blur_v"),
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        vpass.set_pipeline(&self.post_blur_pipeline);
                        vpass.set_bind_group(0, self.post_bg_blur_v.as_ref().unwrap(), &[]);
                        vpass.draw(0..3, 0..1);
                    }
                }
            } else if !self.bloom_cleared_black {
                let _bpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-bloom-clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: bloom_a_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: self.profiler.pass_timestamp_writes("bloom_clear"),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                self.bloom_cleared_black = true;
            }

            // 2e. Composite HDR * SSAO + Bloom -> ACES filmic tone-map -> crisp unbloomed HUD overlay.
            {
                let mut cpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-post-composite-hud"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: resolve_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: self.profiler.pass_timestamp_writes("post_composite_hud"),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                cpass.set_pipeline(&self.post_composite_pipeline);
                cpass.set_bind_group(0, self.post_bg_comp.as_ref().unwrap(), &[]);
                cpass.draw(0..3, 0..1);

                if hud_index_count > 0 {
                    cpass.set_pipeline(&self.hud_final_pipeline);
                    cpass.set_bind_group(0, &self.hud_atlas_bg, &[]);
                    cpass.set_vertex_buffer(0, self.hud_buf.vb.slice(..));
                    cpass.set_index_buffer(self.hud_buf.ib.slice(..), wgpu::IndexFormat::Uint32);
                    cpass.draw_indexed(0..hud_index_count, 0, 0..1);
                }
            }
        } else {
            let scene_resolve_view = if scaled {
                self.scaled_color_view.as_ref().unwrap()
            } else {
                resolve_view
            };
            {
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-main-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: self.msaa_color_view.as_ref().unwrap_or(scene_resolve_view),
                        depth_slice: None,
                        resolve_target: (self.samples > 1).then_some(scene_resolve_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: bg[0] as f64,
                                g: bg[1] as f64,
                                b: bg[2] as f64,
                                a: bg[3] as f64,
                            }),
                            store: if self.samples > 1 {
                                wgpu::StoreOp::Discard
                            } else {
                                wgpu::StoreOp::Store
                            },
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: msaa_depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: self.profiler.pass_timestamp_writes("main"),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                rpass.set_viewport(
                    0.0,
                    0.0,
                    render_width as f32,
                    render_height as f32,
                    world_min,
                    1.0,
                );

                rpass.set_pipeline(&self.main_pipeline);
                rpass.set_bind_group(0, surface_bg, &[]);
                for slot in &opaque_slots {
                    let mat_bg = self
                        .material_bgs
                        .get(&slot.material_key)
                        .map(|(_, bg)| bg)
                        .unwrap_or(&self.default_material_bg);
                    let bufs = &self.batch_pool[slot.pool_idx];
                    rpass.set_bind_group(1, mat_bg, &[]);
                    rpass.set_vertex_buffer(0, bufs.vb.slice(..));
                    rpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                    draw(
                        &mut rpass,
                        &slot.material_key,
                        slot.index_count,
                        0..1,
                        render_width,
                        render_height,
                    );
                }

                if !instanced_opaque_slots.is_empty() {
                    rpass.set_bind_group(0, surface_bg, &[]);
                    rpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                    let mut bound_kind = None;
                    for slot in &instanced_opaque_slots {
                        if slot.instance_range.is_empty() {
                            continue;
                        }
                        if bound_kind != Some(slot.kind) {
                            bound_kind = Some(slot.kind);
                            let pipeline = match slot.kind {
                                SurfaceKind::Solid => &self.solid_pipeline,
                                SurfaceKind::TwoSidedSolid => &self.two_sided_pipeline,
                                SurfaceKind::General => &self.instanced_main_pipeline,
                            };
                            rpass.set_pipeline(pipeline);
                        }
                        if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                            self.instance_stats.draws[0] += 1;
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                slot.instance_range.clone(),
                                render_width,
                                render_height,
                            );
                        }
                    }
                }

                if !skinned_opaque_slots.is_empty() {
                    let mut bound_skinned = false;
                    for slot in &skinned_opaque_slots {
                        if slot.instance_range.is_empty() {
                            continue;
                        }
                        if !bound_skinned {
                            rpass.set_pipeline(&self.skinned_main_pipeline);
                            rpass.set_bind_group(0, surface_bg, &[]);
                            rpass.set_bind_group(2, &self.skin_bg, &[]);
                            rpass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                            bound_skinned = true;
                        }
                        if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key) {
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                slot.instance_range.clone(),
                                render_width,
                                render_height,
                            );
                        }
                    }
                }

                if has_env_sky {
                    rpass.set_pipeline(&self.sky_pipeline);
                    rpass.set_bind_group(0, surface_bg, &[]);
                    rpass.draw(0..3, 0..1);
                }

                if !instanced_transparent_slots.is_empty() {
                    rpass.set_pipeline(&self.instanced_transparent_main_pipeline);
                    rpass.set_bind_group(0, surface_bg, &[]);
                    rpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                    for slot in &instanced_transparent_slots {
                        if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                            self.instance_stats.draws[0] += 1;
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                slot.instance_range.clone(),
                                render_width,
                                render_height,
                            );
                        }
                    }
                }

                if !skinned_transparent_slots.is_empty() {
                    rpass.set_pipeline(&self.skinned_transparent_main_pipeline);
                    rpass.set_bind_group(0, surface_bg, &[]);
                    rpass.set_bind_group(2, &self.skin_bg, &[]);
                    rpass.set_vertex_buffer(1, self.skinned_instance_buf.slice(..));
                    for slot in &skinned_transparent_slots {
                        if let Some((_, mesh)) = self.static_skinned_meshes.get(&slot.mesh_key) {
                            let mesh = &mesh.surface;
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), mesh.index_format);
                            draw(
                                &mut rpass,
                                &slot.material_key,
                                mesh.index_count,
                                slot.instance_range.clone(),
                                render_width,
                                render_height,
                            );
                        }
                    }
                }

                if !transparent_slots.is_empty() {
                    rpass.set_pipeline(&self.transparent_main_pipeline);
                    rpass.set_bind_group(0, surface_bg, &[]);
                    for slot in &transparent_slots {
                        let mat_bg = self
                            .material_bgs
                            .get(&slot.material_key)
                            .map(|(_, bg)| bg)
                            .unwrap_or(&self.default_material_bg);
                        let bufs = &self.batch_pool[slot.pool_idx];
                        rpass.set_bind_group(1, mat_bg, &[]);
                        rpass.set_vertex_buffer(0, bufs.vb.slice(..));
                        rpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                        draw(
                            &mut rpass,
                            &slot.material_key,
                            slot.index_count,
                            0..1,
                            render_width,
                            render_height,
                        );
                    }
                }

                if debug_vertex_count > 0 {
                    rpass.set_pipeline(&self.debug_pipeline);
                    rpass.set_bind_group(0, surface_bg, &[]);
                    rpass.set_vertex_buffer(0, self.debug_buf.vb.slice(..));
                    rpass.draw(0..debug_vertex_count, 0..1);
                }

                if !scaled && hud_index_count > 0 {
                    rpass.set_pipeline(&self.hud_pipeline);
                    rpass.set_bind_group(0, &self.hud_atlas_bg, &[]);
                    rpass.set_vertex_buffer(0, self.hud_buf.vb.slice(..));
                    rpass.set_index_buffer(self.hud_buf.ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..hud_index_count, 0, 0..1);
                }
            }

            if scaled {
                let mut cpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-scale-resample-hud"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: resolve_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: self.profiler.pass_timestamp_writes("scale_resample_hud"),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                cpass.set_pipeline(&self.post_composite_pipeline);
                cpass.set_bind_group(0, self.post_bg_resample.as_ref().unwrap(), &[]);
                cpass.draw(0..3, 0..1);

                if hud_index_count > 0 {
                    cpass.set_pipeline(&self.hud_final_pipeline);
                    cpass.set_bind_group(0, &self.hud_atlas_bg, &[]);
                    cpass.set_vertex_buffer(0, self.hud_buf.vb.slice(..));
                    cpass.set_index_buffer(self.hud_buf.ib.slice(..), wgpu::IndexFormat::Uint32);
                    cpass.draw_indexed(0..hud_index_count, 0, 0..1);
                }
            }
        }

        Ok(())
    }
}

struct HeadlessTarget {
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    resolve_tex: wgpu::Texture,
    resolve_view: wgpu::TextureView,
    staging_buf: wgpu::Buffer,
}

/// Rigid instancing work submitted in one frame. Cached shadow layers count as zero.
#[derive(Clone, Copy, Debug, Default)]
pub struct InstanceStats {
    /// Camera, near cascade, far cascade and spotlight draws, in order.
    pub draws: [usize; 4],
    /// Bytes written to the rigid instance buffer.
    pub upload_bytes: usize,
    /// Rigid triangles submitted to the camera pass.
    pub triangles: u64,
    /// Rigid sections hidden behind opaque box faces in the camera pass.
    pub occluded_sections: usize,
    /// Mean number of candidate lights across the full cluster grid.
    pub lights_per_cluster: f32,
}

/// Headless offscreen `wgpu` renderer with double-buffered reusable readback targets.
pub struct HeadlessRenderer {
    adapter_info: wgpu::AdapterInfo,
    core: RenderCore,
    targets: [Option<HeadlessTarget>; 2],
    next_slot: usize,
}

impl HeadlessRenderer {
    /// Actual adapter used for offscreen rendering, including software fallbacks.
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    pub fn sample_count(&self) -> u32 {
        self.core.samples
    }

    /// Active desktop graphics quality settings.
    pub fn quality(&self) -> QualitySettings {
        self.core.quality
    }

    /// Internal render dimensions used for a given target output size.
    pub fn render_dimensions(&self, width: u32, height: u32) -> (u32, u32) {
        self.core.render_dimensions(width, height)
    }

    /// For visual and timing comparisons, test all lights and bypass box occlusion.
    pub fn set_reference_mode(&mut self, enabled: bool) {
        self.core.reference_mode = enabled;
    }

    /// Logical bytes of cached material maps including mips, excluding sky and render targets.
    pub fn material_texture_bytes(&self) -> u64 {
        self.core
            .gpu_srgb_textures
            .values()
            .chain(self.core.gpu_linear_textures.values())
            .map(|(_, view)| {
                let t = view.texture();
                let (bw, bh) = t.format().block_dimensions();
                (0..t.mip_level_count())
                    .map(|level| {
                        u64::from((t.width() >> level).max(1).div_ceil(bw))
                            * u64::from((t.height() >> level).max(1).div_ceil(bh))
                            * u64::from(t.format().block_copy_size(None).unwrap())
                    })
                    .sum::<u64>()
            })
            .sum()
    }

    pub fn instance_stats(&self) -> InstanceStats {
        self.core.instance_stats
    }

    /// Native shader compilation and `wgpu::PipelineCache` diagnostics for this renderer.
    pub fn shader_cache_diagnostics(&self) -> &ShaderCacheDiagnostics {
        &self.core.shader_cache_diagnostics
    }

    /// GPU timestamp query capabilities probed on the active `wgpu::Device` and `wgpu::Queue`.
    pub fn gpu_timestamp_capabilities(&self) -> &GpuTimestampCapabilities {
        self.core.profiler.capabilities()
    }

    /// Enable or disable per-frame CPU and GPU render profiling. Disabled by default.
    pub fn set_profiling_enabled(&mut self, enabled: bool) {
        self.core.profiler.set_enabled(enabled);
    }

    /// Enable or disable GPU timestamp query writes when profiling is enabled.
    /// Defaults to `true` (automatically skipped when the device lacks `TIMESTAMP_QUERY`).
    pub fn set_gpu_timestamps_enabled(&mut self, enabled: bool) {
        self.core.profiler.set_gpu_timestamps_enabled(enabled);
    }

    /// Most recent frame profile completed by [`Self::read_submitted_frame`].
    pub fn last_frame_profile(&self) -> Option<&FrameProfile> {
        self.core.profiler.last_frame()
    }

    pub fn new() -> Result<Self, RenderError> {
        Self::with_quality(QualitySettings::from_env())
    }

    pub fn with_quality(quality: QualitySettings) -> Result<Self, RenderError> {
        pollster::block_on(Self::new_async(quality))
    }

    async fn new_async(quality: QualitySettings) -> Result<Self, RenderError> {
        let mut desc = native_instance_descriptor();
        // Avoid vkSetDebugUtilsObjectNameEXT races in the Linux Vulkan loader
        // during parallel headless rendering. Keep validation and wgpu labels.
        if cfg!(target_os = "linux") {
            desc.flags.insert(wgpu::InstanceFlags::DISCARD_HAL_LABELS);
        }
        let instance = wgpu::Instance::new(desc);
        let adapter = request_best_adapter(&instance, None).await?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features: (adapter.features()
                    & (wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::PIPELINE_CACHE))
                    | profiler::optional_features(adapter.features()),
                label: Some("kardyn-headless-device"),
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::Device(e.to_string()))?;

        let core =
            RenderCore::with_quality(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb, quality);
        Ok(Self {
            core,
            adapter_info: adapter.get_info(),
            targets: [None, None],
            next_slot: 0,
        })
    }

    fn ensure_target_slot(&mut self, slot: usize, width: u32, height: u32) {
        if self.targets[slot]
            .as_ref()
            .is_some_and(|t| t.width == width && t.height == height)
        {
            return;
        }
        let resolve_tex = self.core.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-resolve-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.core.color_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let resolve_view = resolve_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let unpadded_bytes_per_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;

        let staging_buf = self.core.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-readback"),
            size: (padded_bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        self.targets[slot] = Some(HeadlessTarget {
            width,
            height,
            padded_bytes_per_row,
            resolve_tex,
            resolve_view,
            staging_buf,
        });
    }

    /// Encode and submit an offscreen frame into one of two ping-pong readback slots without
    /// waiting for GPU completion. Pair with [`Self::read_submitted_frame`] to overlap GPU work
    /// with CPU simulation and encoding.
    pub fn submit_rgba_frame(
        &mut self,
        snapshot: &WorldSnapshot,
        camera: &CameraDesc,
        width: u32,
        height: u32,
        asset_root: Option<&Path>,
    ) -> Result<usize, RenderError> {
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(RenderError::InvalidDimensions(width, height));
        }

        let slot = self.next_slot;
        self.next_slot = 1 - slot;
        self.ensure_target_slot(slot, width, height);
        let target = self.targets[slot].as_ref().unwrap();
        let padded_bytes_per_row = target.padded_bytes_per_row;

        let mut encoder =
            self.core
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("kardyn-encoder"),
                });

        self.core.profiler.begin_frame(slot, &self.core.device);
        if let Err(err) = self.core.render_into_view(
            &mut encoder,
            &target.resolve_view,
            width,
            height,
            snapshot,
            camera,
            asset_root,
        ) {
            self.core.profiler.abort_frame();
            return Err(err);
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.resolve_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &target.staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        self.core.profiler.finish_encode(&mut encoder);
        let cmd = encoder.finish();
        self.core.profiler.mark_submit_start();
        self.core.queue.submit(Some(cmd));
        self.core.profiler.finish_submit();
        Ok(slot)
    }

    /// Wait for a previously submitted slot to finish and copy tight RGBA8 pixels into `out`.
    pub fn read_submitted_frame(
        &mut self,
        slot: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), RenderError> {
        let target = self.targets[slot]
            .as_ref()
            .ok_or_else(|| RenderError::Readback("readback slot not initialized".into()))?;
        let unpadded_bytes_per_row = target.width * 4;
        let padded_bytes_per_row = target.padded_bytes_per_row;
        let height = target.height;

        let profile_readback_start = self.core.profiler.prepare_readback(slot);
        let slice = target.staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        if let Err(e) = self.core.device.poll(wgpu::PollType::wait_indefinitely()) {
            target.staging_buf.unmap();
            self.core.profiler.cancel_readback(slot);
            return Err(RenderError::Readback(e.to_string()));
        }
        if let Err(e) = rx
            .recv()
            .map_err(|e| RenderError::Readback(e.to_string()))
            .and_then(|res| res.map_err(|e| RenderError::Readback(e.to_string())))
        {
            target.staging_buf.unmap();
            self.core.profiler.cancel_readback(slot);
            return Err(e);
        }

        let mapped = match slice.get_mapped_range() {
            Ok(mapped) => mapped,
            Err(e) => {
                target.staging_buf.unmap();
                self.core.profiler.cancel_readback(slot);
                return Err(RenderError::Readback(e.to_string()));
            }
        };
        let total_bytes = (unpadded_bytes_per_row * height) as usize;
        out.clear();
        out.reserve(total_bytes);
        if padded_bytes_per_row == unpadded_bytes_per_row {
            out.extend_from_slice(&mapped[..total_bytes]);
        } else {
            for row in 0..height as usize {
                let start = row * padded_bytes_per_row as usize;
                let end = start + unpadded_bytes_per_row as usize;
                out.extend_from_slice(&mapped[start..end]);
            }
        }
        drop(mapped);
        target.staging_buf.unmap();
        self.core
            .profiler
            .complete_readback(slot, profile_readback_start)?;
        Ok(())
    }

    /// Render a [`WorldSnapshot`] offscreen to tight RGBA8 pixels (`width * height * 4`).
    pub fn render_to_rgba(
        &mut self,
        snapshot: &WorldSnapshot,
        camera: &CameraDesc,
        width: u32,
        height: u32,
        asset_root: Option<&Path>,
    ) -> Result<Vec<u8>, RenderError> {
        let slot = self.submit_rgba_frame(snapshot, camera, width, height, asset_root)?;
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        self.read_submitted_frame(slot, &mut pixels)?;
        Ok(pixels)
    }

    /// Render a [`WorldSnapshot`] and save it to disk as an RGBA PNG.
    pub fn render_to_png(
        &mut self,
        snapshot: &WorldSnapshot,
        camera: &CameraDesc,
        width: u32,
        height: u32,
        asset_root: Option<&Path>,
        out_path: impl AsRef<Path>,
    ) -> Result<(), RenderError> {
        let pixels = self.render_to_rgba(snapshot, camera, width, height, asset_root)?;
        let out_path = out_path.as_ref();
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| RenderError::PngIo {
                path: out_path.display().to_string(),
                source,
            })?;
        }
        let file = File::create(out_path).map_err(|source| RenderError::PngIo {
            path: out_path.display().to_string(),
            source,
        })?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png_writer = encoder.write_header()?;
        png_writer.write_image_data(&pixels)?;
        Ok(())
    }
}

// The 3D pipeline uses multisampled depth loads and two samplers for
// albedo. The GLSL backend cannot translate those operations. Avoid picking
// a hardware GL device over a compatible software Vulkan adapter.
fn native_instance_descriptor() -> wgpu::InstanceDescriptor {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::PRIMARY;
    desc
}

pub(crate) async fn request_best_adapter(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, RenderError> {
    match instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface,
            force_fallback_adapter: false,
            ..Default::default()
        })
        .await
    {
        Ok(a) => Ok(a),
        Err(_) => instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface,
                force_fallback_adapter: true,
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::NoAdapter(e.to_string())),
    }
}

fn upload_texture_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    img: &RgbaImage,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    upload_mips(device, queue, label, img, format, 10)
}

struct MirrorTargets {
    size: (u32, u32),
    env: EnvCacheKey,
    texture: wgpu::TextureView,
    depth: wgpu::TextureView,
    buffer: wgpu::Buffer,
    cluster_buf: wgpu::Buffer,
    capture: wgpu::BindGroup,
    surface: wgpu::BindGroup,
}

#[allow(clippy::too_many_arguments)]
fn create_main_frame_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    main_ubuf: &wgpu::Buffer,
    cluster_buf: &wgpu::Buffer,
    shadow_array_view: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
    env_view: &wgpu::TextureView,
    env_sampler: &wgpu::Sampler,
    mirror: Option<&wgpu::TextureView>,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kardyn-main-frame-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: main_ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(shadow_array_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(env_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(env_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(mirror.unwrap_or(env_view)),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: cluster_buf.as_entire_binding(),
            },
        ],
    })
}

/// Generate a smooth 128x64 equirectangular sRGB sky texture from zenith and horizon colors.
fn bake_procedural_sky_equirect(top: [f32; 3], horizon: [f32; 3]) -> RgbaImage {
    let w = 128u32;
    let h = 64u32;
    let ground = [horizon[0] * 0.42, horizon[1] * 0.42, horizon[2] * 0.48];
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        let theta = v * std::f32::consts::PI; // 0 = zenith (+Y), PI/2 = horizon, PI = nadir (-Y)
        let dir_y = theta.cos();
        let rgb = if dir_y >= 0.0 {
            let t = dir_y.powf(0.65);
            [
                horizon[0] + (top[0] - horizon[0]) * t,
                horizon[1] + (top[1] - horizon[1]) * t,
                horizon[2] + (top[2] - horizon[2]) * t,
            ]
        } else {
            let t = (-dir_y).powf(0.55);
            [
                horizon[0] + (ground[0] - horizon[0]) * t,
                horizon[1] + (ground[1] - horizon[1]) * t,
                horizon[2] + (ground[2] - horizon[2]) * t,
            ]
        };
        let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        for _ in 0..w {
            pixels.extend_from_slice(&[r, g, b, 255]);
        }
    }
    RgbaImage {
        width: w,
        height: h,
        pixels,
    }
}

/// Upload an equirectangular environment image with a prefiltered roughness mip chain (`ENV_MIP_LEVELS`).
fn upload_prefiltered_env_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    img: &RgbaImage,
) -> wgpu::TextureView {
    upload_mips(
        device,
        queue,
        label,
        img,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ENV_MIP_LEVELS,
    )
}

fn upload_mips(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    img: &RgbaImage,
    format: wgpu::TextureFormat,
    limit: u32,
) -> wgpu::TextureView {
    let srgb = format == wgpu::TextureFormat::Rgba8UnormSrgb;
    let base_w = img.width.max(1);
    let base_h = img.height.max(1);
    let max_mips = ((base_w.max(base_h) as f32).log2().floor() as u32 + 1).clamp(1, limit);
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: base_w,
            height: base_h,
            depth_or_array_layers: 1,
        },
        mip_level_count: max_mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let mut cur_w = base_w;
    let mut cur_h = base_h;
    let mut cur_pixels = img.pixels.clone();
    for mip in 0..max_mips {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: mip,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &cur_pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(cur_w * 4),
                rows_per_image: Some(cur_h),
            },
            wgpu::Extent3d {
                width: cur_w,
                height: cur_h,
                depth_or_array_layers: 1,
            },
        );
        if mip + 1 < max_mips {
            let next_w = (cur_w / 2).max(1);
            let next_h = (cur_h / 2).max(1);
            let mut next = vec![0u8; (next_w * next_h * 4) as usize];
            for ny in 0..next_h {
                for nx in 0..next_w {
                    let mut sum = [0.0f32; 4];
                    let mut count = 0.0f32;
                    for dy in 0..2u32 {
                        let sy = (ny * 2 + dy).min(cur_h - 1);
                        for dx in 0..2u32 {
                            let sx = (nx * 2 + dx) % cur_w;
                            let idx = ((sy * cur_w + sx) * 4) as usize;
                            // Box filter in linear space for accurate prefiltered IBL energy.
                            for c in 0..3 {
                                let v = cur_pixels[idx + c] as f32 / 255.0;
                                sum[c] += if srgb { v.powf(2.2) } else { v };
                            }
                            sum[3] += cur_pixels[idx + 3] as f32 / 255.0;
                            count += 1.0;
                        }
                    }
                    let dst = ((ny * next_w + nx) * 4) as usize;
                    for c in 0..3 {
                        let lin = (sum[c] / count).clamp(0.0, 1.0);
                        next[dst + c] =
                            ((if srgb { lin.powf(1.0 / 2.2) } else { lin }) * 255.0).round() as u8;
                    }
                    next[dst + 3] = ((sum[3] / count).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            cur_w = next_w;
            cur_h = next_h;
            cur_pixels = next;
        }
    }
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

#[allow(clippy::too_many_arguments)]
fn create_material_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    albedo_view: &wgpu::TextureView,
    albedo_sampler: &wgpu::Sampler,
    normal_view: &wgpu::TextureView,
    mr_view: &wgpu::TextureView,
    emissive_view: &wgpu::TextureView,
    pbr_sampler: &wgpu::Sampler,
    normal_scale: f32,
    emissive: [f32; 3],
    pbr_factors: [f32; 2],
    tex_present: [bool; 4], // [albedo, normal, mr, emissive]
    alpha_mode: AlphaMode,
    alpha_cutoff: f32,
    double_sided: bool,
    camera_space: bool,
    label: &str,
) -> wgpu::BindGroup {
    let alpha_mode_f = match alpha_mode {
        AlphaMode::Opaque => 0.0,
        AlphaMode::Mask => 1.0,
        AlphaMode::Blend => 2.0,
    };
    let uniforms = MaterialUniforms {
        emissive_and_normal_scale: [emissive[0], emissive[1], emissive[2], normal_scale],
        alpha_params: [
            alpha_cutoff,
            alpha_mode_f,
            if double_sided { 1.0 } else { 0.0 },
            if camera_space { 1.0 } else { 0.0 },
        ],
        pbr_factors: [
            pbr_factors[0],
            pbr_factors[1],
            if tex_present[1] { 1.0 } else { 0.0 },
            if tex_present[2] { 1.0 } else { 0.0 },
        ],
        tex_flags: [
            if tex_present[0] { 1.0 } else { 0.0 },
            if tex_present[3] { 1.0 } else { 0.0 },
            0.0,
            0.0,
        ],
    };
    let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("kardyn-material-ubuf"),
        contents: bytemuck::bytes_of(&uniforms),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(albedo_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(albedo_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(mr_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(pbr_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(emissive_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: ubuf.as_entire_binding(),
            },
        ],
    })
}

fn changed_font(
    font: Option<&str>,
    asset_root: Option<&Path>,
    active: Option<&assets::AssetStamp>,
) -> Result<Option<(FontAtlas, Option<assets::AssetStamp>)>, RenderError> {
    let stamp = font.map(|rel| {
        let path = resolve_asset_path(rel, asset_root);
        let fingerprint = assets::mtime_fingerprint(&[&path]);
        (path, fingerprint)
    });
    if stamp.as_ref() == active {
        return Ok(None);
    }
    // Replace both glyph metrics and texture only after the new file decodes.
    let atlas = if let Some((path, _)) = &stamp {
        let bytes = std::fs::read(path).map_err(|source| RenderError::AssetIo {
            path: path.display().to_string(),
            source,
        })?;
        FontAtlas::from_ttf_bytes(&bytes)
            .map_err(|e| RenderError::AssetDecode(format!("{}: {e}", path.display())))?
    } else {
        FontAtlas::embedded_default()
    };
    Ok(Some((atlas, stamp)))
}

fn create_hud_atlas_resources(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    font_atlas: &FontAtlas,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("kardyn-hud-font-atlas"),
        size: wgpu::Extent3d {
            width: font_atlas.width,
            height: font_atlas.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    upload_font(queue, &tex, font_atlas);
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kardyn-hud-atlas-bg"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (tex, bg)
}

fn upload_font(queue: &wgpu::Queue, hud_atlas_tex: &wgpu::Texture, font_atlas: &FontAtlas) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: hud_atlas_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &font_atlas.pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(font_atlas.width),
            rows_per_image: Some(font_atlas.height),
        },
        wgpu::Extent3d {
            width: font_atlas.width,
            height: font_atlas.height,
            depth_or_array_layers: 1,
        },
    );
}

pub(crate) fn resolve_asset_path(rel: &str, asset_root: Option<&Path>) -> PathBuf {
    let p = Path::new(rel);
    if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(root) = asset_root {
        root.join(p)
    } else {
        p.to_path_buf()
    }
}

// Bit 0 selects the main camera, bits 1..3 select shadow layers, bit 4 selects planar reflection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Visibility(u8);

impl Visibility {
    fn test(
        views: &[Option<Frustum>; 4],
        mirror: Option<&PlanarCapture>,
        center: Vec3,
        radius: f32,
        casts: bool,
        camera_space: bool,
    ) -> Self {
        let mut mask = 0;
        for (i, view) in views.iter().enumerate() {
            if (i == 0 || casts) && view.is_some_and(|f| f.intersects_sphere(center, radius)) {
                mask |= 1 << i;
            }
        }
        if !camera_space && mirror.is_some_and(|m| m.intersects_sphere(center, radius)) {
            mask |= 1 << 4;
        }
        Self(mask)
    }

    fn test_aabb(
        views: &[Option<Frustum>; 4],
        mirror: Option<&PlanarCapture>,
        center: Vec3,
        half: Vec3,
        casts: bool,
        camera_space: bool,
    ) -> Self {
        let mut mask = 0;
        for (i, view) in views.iter().enumerate() {
            if (i == 0 || casts) && view.is_some_and(|f| f.intersects_aabb(center, half)) {
                mask |= 1 << i;
            }
        }
        if !camera_space && mirror.is_some_and(|m| m.intersects_aabb(center, half)) {
            mask |= 1 << 4;
        }
        Self(mask)
    }
}

// Adjacent dirty chunks share one queue write. Offsets are always record aligned.
fn changed_ranges<'a>(
    previous: &'a [u8],
    bytes: &'a [u8],
) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    const STEP: usize = 32 * std::mem::size_of::<InstanceRaw>();
    let mut chunks = bytes.chunks(STEP).enumerate().peekable();
    std::iter::from_fn(move || {
        let dirty = |(i, chunk): &(usize, &[u8])| {
            previous.get(i * STEP..i * STEP + chunk.len()) != Some(*chunk)
        };
        let (i, first) = chunks.find(dirty)?;
        let mut end = i * STEP + first.len();
        while let Some((_, chunk)) = chunks.next_if(dirty) {
            end += chunk.len();
        }
        Some(i * STEP..end)
    })
}

// Visibility belongs to an instance, not its material. Keep scene order in
// each pass and alias the range whenever two passes select the same set.
fn pack_passes<T: Copy + Pod>(
    instances: &[(Visibility, T)],
    output: &mut Vec<T>,
    previous: &mut [std::ops::Range<u32>; 5],
) -> [std::ops::Range<u32>; 5] {
    let mut ranges = [0..0, 0..0, 0..0, 0..0, 0..0];
    // Each bit represents one of the 32 possible 5-pass visibility masks.
    let mut sets = [0u32; 5];
    for &(mask, _) in instances {
        let bit = 1u32 << (mask.0 & 31);
        for (pass, set) in sets.iter_mut().enumerate() {
            if mask.0 & (1 << pass) != 0 {
                *set |= bit;
            }
        }
    }
    for (pass, &set) in sets.iter().enumerate() {
        if set == 0 {
            continue;
        }
        if let Some(i) = sets[..pass].iter().position(|&s| s == set) {
            ranges[pass] = ranges[i].clone();
            continue;
        }
        let start = output.len() as u32;
        output.extend(
            instances
                .iter()
                .filter_map(|(mask, raw)| (set & (1u32 << (mask.0 & 31)) != 0).then_some(*raw)),
        );
        // Adjacent material sections often use identical transforms and tints.
        // Share the stream only on an exact match, including instance order.
        let last = &previous[pass];
        let prior = &output[last.start as usize..last.end as usize];
        let current = &output[start as usize..];
        if bytemuck::cast_slice::<_, u8>(prior) == bytemuck::cast_slice::<_, u8>(current) {
            output.truncate(start as usize);
            ranges[pass] = last.clone();
        } else {
            ranges[pass] = start..output.len() as u32;
        }
    }
    previous.clone_from(&ranges);
    ranges
}

struct InstancedBatch {
    mesh_key: RigidKey,
    material_key: MaterialKey,
    encloses_camera: bool,
    min_depth: f32,
    mirror_needs_clip: bool,
    instances: Vec<(Visibility, InstanceRaw)>,
}

type UploadedTexMaps<'a> = (
    &'a HashMap<String, (u64, wgpu::TextureView)>,
    &'a HashMap<String, (u64, wgpu::TextureView)>,
);

struct SkinnedBatch {
    mesh_key: (String, usize),
    material_key: MaterialKey,
    instances: Vec<(Visibility, SkinnedInstanceRaw)>,
}

struct FrameViews<'a> {
    frusta: &'a [Option<Frustum>; 4],
    mirror: Option<&'a PlanarCapture>,
    occluders: &'a [occlusion::Occluder],
}

struct BuiltScene {
    occluded_sections: usize,
    opaque_batches: Vec<MeshBatch>,
    opaque_mirror_visible: Vec<bool>,
    transparent_batches: Vec<(f32, MeshBatch)>,
    instanced_batches: Vec<InstancedBatch>,
    skinned_batches: Vec<SkinnedBatch>,
    skinned_shadow_aabbs: [Vec<(Vec3, Vec3)>; 3],
    skinned_shadow_unbounded: [bool; 3],
    joint_mats: Vec<[[f32; 4]; 4]>,
    pending_textures: Vec<(String, bool, u64, MaterialImage)>,
    suppressed_texture_slots: Vec<(PathBuf, bool)>,
    pending_static_meshes: Vec<(String, u64, Arc<LoadedMesh>)>,
    pending_rigid_hierarchy_meshes: Vec<(String, u64, Arc<LoadedMesh>)>,
    pending_skinned_meshes: Vec<(String, u64, Arc<LoadedMesh>)>,
    pending_heightfield_meshes: Vec<(String, MeshSection)>,
    need_unit_box: bool,
    need_unit_sphere: bool,
}

fn heightfield_cache_key(
    grid: &kardyn_core::ColliderShape,
    color: [f32; 4],
    material: [f32; 2],
    style: Option<&kardyn_core::terrain::TerrainDesc>,
    model: Mat4,
) -> Option<String> {
    let kardyn_core::ColliderShape::Heightfield {
        heights,
        rows,
        cols,
        scale,
    } = grid
    else {
        return None;
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(&(*rows as u64).to_le_bytes());
    mix(&(*cols as u64).to_le_bytes());
    for v in scale {
        mix(&v.to_bits().to_le_bytes());
    }
    for v in color {
        mix(&v.to_bits().to_le_bytes());
    }
    for v in material {
        mix(&v.to_bits().to_le_bytes());
    }
    for &h in heights {
        mix(&h.to_bits().to_le_bytes());
    }
    if let Some(style) = style {
        for bits in style.bits().chain(model.to_cols_array().map(f32::to_bits)) {
            mix(&bits.to_le_bytes());
        }
    }
    Some(format!("__heightfield::{hash:016x}"))
}

fn build_scene_batches(
    snapshot: &WorldSnapshot,
    camera: &CameraDesc,
    viewport: [u32; 2],
    frame: FrameViews<'_>,
    asset_root: Option<&Path>,
    assets: &mut AssetCache,
    cached_heightfields: &std::collections::HashSet<String>,
) -> Result<BuiltScene, RenderError> {
    let mut scratch = SceneBuildScratch::default();
    build_scene_batches_with_streaming(
        snapshot,
        camera,
        viewport,
        frame,
        asset_root,
        assets,
        None,
        cached_heightfields,
        None,
        &mut scratch,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_scene_batches_with_streaming(
    snapshot: &WorldSnapshot,
    camera: &CameraDesc,
    viewport: [u32; 2],
    frame: FrameViews<'_>,
    asset_root: Option<&Path>,
    assets: &mut AssetCache,
    mut streamer: Option<&mut AssetStreamer>,
    cached_heightfields: &std::collections::HashSet<String>,
    uploaded_textures: Option<UploadedTexMaps<'_>>,
    scratch: &mut SceneBuildScratch,
) -> Result<BuiltScene, RenderError> {
    let aspect = viewport[0] as f32 / viewport[1] as f32;
    let views = frame.frusta;
    let mut occluded_sections = 0;
    assets.lod.begin_frame();
    let mut opaque_batches: Vec<MeshBatch> = Vec::new();
    let mut opaque_mirror_visible: Vec<bool> = Vec::new();
    let mut batch_index: HashMap<(MaterialKey, bool), usize> = HashMap::new();
    let mut transparent_batches: Vec<(f32, MeshBatch)> = Vec::new();
    let mut instanced_batches: Vec<InstancedBatch> = Vec::new();
    let mut instanced_index: HashMap<(RigidKey, MaterialKey), usize> = HashMap::new();
    // Repeated props use the same embedded maps. Resolve their texture keys
    // once per section and override set, before cloning strings or queuing maps.
    #[derive(Hash, PartialEq, Eq)]
    struct EmbeddedKey<'a> {
        path: &'a str,
        reduced: bool,
        section: usize,
        normal_scale: u32,
        emissive: [u32; 3],
        alpha: Option<AlphaMode>,
        cutoff: u32,
        double_sided: bool,
        camera_space: bool,
    }
    let mut embedded_batches: HashMap<EmbeddedKey<'_>, usize> = HashMap::new();
    let mut skinned_batches: Vec<SkinnedBatch> = Vec::new();
    let mut skinned_shadow_aabbs: [Vec<(Vec3, Vec3)>; 3] = Default::default();
    let mut skinned_shadow_unbounded = [false; 3];
    let mut skinned_index: HashMap<((String, usize), MaterialKey), usize> = HashMap::new();
    let mut joint_mats: Vec<[[f32; 4]; 4]> = Vec::new();
    let mut pending_textures: Vec<(String, bool, u64, MaterialImage)> = Vec::new();
    let mut seen_pending_textures: std::collections::HashSet<(String, bool)> =
        std::collections::HashSet::new();
    let mut suppressed_texture_slots: Vec<(PathBuf, bool)> = Vec::new();
    let mut seen_suppressed_slots: std::collections::HashSet<(PathBuf, bool)> =
        std::collections::HashSet::new();
    let mut pending_static_meshes: Vec<(String, u64, Arc<LoadedMesh>)> = Vec::new();
    let mut seen_static_meshes: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut pending_rigid_hierarchy_meshes: Vec<(String, u64, Arc<LoadedMesh>)> = Vec::new();
    let mut seen_rigid_hierarchy_meshes: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut pending_skinned_meshes: Vec<(String, u64, Arc<LoadedMesh>)> = Vec::new();
    let mut seen_skinned_meshes: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut pending_heightfield_meshes: Vec<(String, MeshSection)> = Vec::new();
    let mut seen_heightfields: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut need_unit_box = false;
    let mut need_unit_sphere = false;
    let mut last_2d_batch: Option<(Option<&str>, usize)> = None;
    let mut last_prim_batch: Option<(bool, MaterialKey, usize)> = None;
    enum FrameMapEntry {
        Missing,
        FallbackOnly(String),
        Upload(String, u64, MaterialImage),
    }
    type FrameMeshEntry = Option<(String, u64, Arc<LoadedMesh>)>;
    let mut frame_maps: HashMap<(String, bool), FrameMapEntry> = HashMap::new();
    let mut frame_meshes: HashMap<&str, FrameMeshEntry> = HashMap::new();
    let cam_pos = Vec3::from_array(camera.position);
    let projection_scale = viewport[1] as f32 / camera.tan_half_fov(aspect);
    let camera_rot = Quat::from_mat4(
        &look_at_rh(
            cam_pos,
            Vec3::from_array(camera.target),
            Vec3::from_array(camera.up),
        )
        .inverse(),
    );
    let cam_fwd = camera_rot * -Vec3::Z;
    let skip_uploaded_tex = streamer.is_none();

    let mut push_pending_tex = |k: &str, is_srgb: bool, stamp: u64, img: &MaterialImage| {
        if skip_uploaded_tex && let Some((srgb_map, lin_map)) = uploaded_textures {
            let map = if is_srgb { srgb_map } else { lin_map };
            if map.get(k).is_some_and(|(s, _)| *s == stamp) {
                return;
            }
        }
        let dedup = (k.to_string(), is_srgb);
        if seen_pending_textures.insert(dedup.clone()) {
            pending_textures.push((dedup.0, is_srgb, stamp, img.clone()));
        }
    };

    type PushTexFn<'a> = dyn FnMut(&str, bool, u64, &MaterialImage) + 'a;
    let mut resolve_map_key = |tex_rel: &str,
                               is_srgb: bool,
                               assets: &mut AssetCache,
                               streamer: &mut Option<&mut AssetStreamer>,
                               push_tex: &mut PushTexFn<'_>|
     -> Result<Option<String>, RenderError> {
        let cache_key = (tex_rel.to_string(), is_srgb);
        if let Some(cached) = frame_maps.get(&cache_key) {
            return Ok(match cached {
                FrameMapEntry::Missing => None,
                FrameMapEntry::FallbackOnly(key) => Some(key.clone()),
                FrameMapEntry::Upload(key, stamp, img) => {
                    push_tex(key, is_srgb, *stamp, img);
                    Some(key.clone())
                }
            });
        }
        let full = resolve_asset_path(tex_rel, asset_root);
        let entry = if let Some(s) = streamer.as_deref_mut() {
            match s.request_material(assets, &full, is_srgb) {
                streaming::StreamedMaterial::Pending => FrameMapEntry::Missing,
                streaming::StreamedMaterial::Suppressed {
                    canonical,
                    fallback_key,
                } => {
                    let suppressed = (canonical, is_srgb);
                    if seen_suppressed_slots.insert(suppressed.clone()) {
                        suppressed_texture_slots.push(suppressed);
                    }
                    match fallback_key {
                        Some(canon) => FrameMapEntry::FallbackOnly(canon.display().to_string()),
                        None => FrameMapEntry::Missing,
                    }
                }
                streaming::StreamedMaterial::Upload((canon, stamp), img) => {
                    let key = canon.display().to_string();
                    push_tex(&key, is_srgb, stamp, &img);
                    FrameMapEntry::Upload(key, stamp, img)
                }
            }
        } else {
            let ((canon, stamp), img) = assets.load_material(&full)?;
            let key = canon.display().to_string();
            push_tex(&key, is_srgb, stamp, &img);
            FrameMapEntry::Upload(key, stamp, img)
        };
        let out = match &entry {
            FrameMapEntry::Missing => None,
            FrameMapEntry::FallbackOnly(key) | FrameMapEntry::Upload(key, _, _) => {
                Some(key.clone())
            }
        };
        frame_maps.insert(cache_key, entry);
        Ok(out)
    };

    let get_batch = |batches: &mut Vec<MeshBatch>,
                     mirror_vis: &mut Vec<bool>,
                     index: &mut HashMap<(MaterialKey, bool), usize>,
                     scratch: &mut SceneBuildScratch,
                     mat_key: MaterialKey,
                     cast_shadow: bool|
     -> usize {
        let key = (mat_key.clone(), cast_shadow);
        if let Some(&i) = index.get(&key) {
            i
        } else {
            let i = batches.len();
            batches.push(scratch.take_batch(mat_key, cast_shadow));
            mirror_vis.push(false);
            index.insert(key, i);
            i
        }
    };

    let ortho_2d_bounds = (snapshot.mode == PhysicsMode::Mode2D).then(|| {
        let half_h = camera.ortho_height * 0.5;
        let half_w = half_h * aspect;
        (
            camera.target[0] - half_w,
            camera.target[0] + half_w,
            camera.target[1] - half_h,
            camera.target[1] + half_h,
        )
    });

    // In 2D mode, emit static tilemap quads at bounded background depth with camera-frustum culling.
    if let Some((min_x, max_x, min_y, max_y)) = ortho_2d_bounds
        && !snapshot.tile_visuals.is_empty()
    {
        for tile in &snapshot.tile_visuals {
            let tx = tile.position[0];
            let ty = tile.position[1];
            let hs = tile.half_size;
            if tx + hs < min_x || tx - hs > max_x || ty + hs < min_y || ty - hs > max_y {
                continue;
            }
            let tex_key = match &tile.texture_path {
                Some(rel) => {
                    resolve_map_key(rel, true, assets, &mut streamer, &mut push_pending_tex)?
                }
                None => None,
            };
            let mat_key = MaterialKey::new(tex_key, None, None, 0.0, [0.0; 3]);
            let bi = get_batch(
                &mut opaque_batches,
                &mut opaque_mirror_visible,
                &mut batch_index,
                scratch,
                mat_key,
                false,
            );
            opaque_batches[bi].append_rect_2d(
                Vec3::new(tx, ty, 0.0),
                Quat::IDENTITY,
                [hs, hs],
                tile.color,
                tile.uv_rect,
                -0.60,
            );
        }
    }

    let entity_count = snapshot.entities.len().max(1) as f32;
    for (idx, ent) in snapshot.entities.iter().enumerate() {
        // A hidden rigid mesh can be a spawn template. Warm its geometry and
        // embedded maps without submitting any camera or shadow draws.
        let preload_only = ent.primitive.is_none();
        let prim = match ent.primitive {
            Some(prim) => prim,
            None if snapshot.mode == PhysicsMode::Mode3D && ent.mesh_path.is_some() => {
                RenderPrimitive::Mesh
            }
            None => continue,
        };
        let pos = Vec3::from_array(ent.position);
        let rot = Quat::from_array(ent.rotation).normalize();
        let (pos, rot) = if ent.camera_space {
            (cam_pos + camera_rot * pos, camera_rot * rot)
        } else {
            (pos, rot)
        };
        let size = Vec3::from_array(ent.render_size);
        let scale = Vec3::from_array(ent.scale);
        let color = ent.color;
        let material = [ent.metallic, ent.roughness];

        match snapshot.mode {
            PhysicsMode::Mode2D => {
                if !ent.camera_space
                    && let Some((min_x, max_x, min_y, max_y)) = ortho_2d_bounds
                {
                    let cull_r = match prim {
                        RenderPrimitive::Box | RenderPrimitive::Sprite | RenderPrimitive::Mesh => {
                            let hx = (size.x * scale.x).abs();
                            let hy = (size.y * scale.y).abs();
                            Some(hx.hypot(hy))
                        }
                        RenderPrimitive::Circle | RenderPrimitive::Sphere => {
                            Some((size.x * scale.x).abs().max(0.05))
                        }
                        RenderPrimitive::Capsule => {
                            let r = (size.x * scale.x).abs().max(0.05);
                            let hh = (size.y * scale.y).abs().max(0.02);
                            Some(r + hh)
                        }
                        RenderPrimitive::Heightfield => continue,
                        RenderPrimitive::Plane => None,
                    };
                    if let Some(r) = cull_r
                        && (pos.x + r < min_x
                            || pos.x - r > max_x
                            || pos.y + r < min_y
                            || pos.y - r > max_y)
                    {
                        continue;
                    }
                }
                // Bounded painter's order in [-0.30, +0.50] so arbitrary entity counts never clip.
                let z = -0.30 + 0.80 * (idx as f32 / entity_count);
                let bi = if let Some((cached_tex, cached_bi)) = last_2d_batch
                    && cached_tex == ent.texture_path.as_deref()
                {
                    cached_bi
                } else {
                    let tex_key = match &ent.texture_path {
                        Some(rel) => resolve_map_key(
                            rel,
                            true,
                            assets,
                            &mut streamer,
                            &mut push_pending_tex,
                        )?,
                        None => None,
                    };
                    let mat_key = MaterialKey::new(tex_key, None, None, 0.0, [0.0; 3]);
                    let bi = get_batch(
                        &mut opaque_batches,
                        &mut opaque_mirror_visible,
                        &mut batch_index,
                        scratch,
                        mat_key,
                        false,
                    );
                    last_2d_batch = Some((ent.texture_path.as_deref(), bi));
                    bi
                };
                let batch = &mut opaque_batches[bi];
                match prim {
                    RenderPrimitive::Box | RenderPrimitive::Sprite | RenderPrimitive::Mesh => {
                        batch.append_rect_2d(
                            pos,
                            rot,
                            [(size.x * scale.x).abs(), (size.y * scale.y).abs()],
                            color,
                            ent.uv_rect,
                            z,
                        );
                    }
                    RenderPrimitive::Circle | RenderPrimitive::Sphere => {
                        batch.append_circle_2d(
                            pos,
                            rot,
                            (size.x * scale.x).abs().max(0.05),
                            color,
                            40,
                            z,
                        );
                    }
                    RenderPrimitive::Capsule => {
                        batch.append_capsule_2d(
                            pos,
                            rot,
                            (size.x * scale.x).abs().max(0.05),
                            (size.y * scale.y).abs().max(0.02),
                            color,
                            28,
                            z,
                        );
                    }
                    RenderPrimitive::Heightfield => {}
                    RenderPrimitive::Plane => {
                        batch.append_plane_2d(pos, size.x.max(10.0), color, -0.50);
                    }
                }
            }
            PhysicsMode::Mode3D => {
                let prim_vis = if !matches!(
                    prim,
                    RenderPrimitive::Mesh | RenderPrimitive::Plane | RenderPrimitive::Heightfield
                ) {
                    let vis = Visibility::test(
                        views,
                        frame.mirror,
                        pos,
                        (size * scale).length().max(0.5),
                        ent.cast_shadow,
                        ent.camera_space,
                    );
                    if vis.0 == 0 {
                        continue;
                    }
                    vis
                } else {
                    Visibility(1)
                };
                let explicit_albedo = match &ent.texture_path {
                    Some(rel) => {
                        resolve_map_key(rel, true, assets, &mut streamer, &mut push_pending_tex)?
                    }
                    None => None,
                };
                let explicit_normal = match &ent.normal_texture_path {
                    Some(rel) => {
                        resolve_map_key(rel, false, assets, &mut streamer, &mut push_pending_tex)?
                    }
                    None => None,
                };
                let explicit_mr = match &ent.metallic_roughness_texture_path {
                    Some(rel) => {
                        resolve_map_key(rel, false, assets, &mut streamer, &mut push_pending_tex)?
                    }
                    None => None,
                };

                match prim {
                    RenderPrimitive::Mesh => {
                        if let Some(mesh_rel) = &ent.mesh_path {
                            let Some((canon_str, stamp, loaded)) =
                                (if let Some(cached) = frame_meshes.get(mesh_rel.as_str()) {
                                    cached
                                        .as_ref()
                                        .map(|c| (c.0.clone(), c.1, Arc::clone(&c.2)))
                                } else {
                                    let full = resolve_asset_path(mesh_rel, asset_root);
                                    let loaded = if let Some(s) = streamer.as_deref_mut() {
                                        s.request_mesh(assets, &full)
                                    } else {
                                        Some(assets.load_gltf(&full)?)
                                    };
                                    if let Some(((canon, stamp), loaded)) = loaded {
                                        let canon_str = canon.display().to_string();
                                        frame_meshes.insert(
                                            mesh_rel.as_str(),
                                            Some((canon_str.clone(), stamp, Arc::clone(&loaded))),
                                        );
                                        Some((canon_str, stamp, loaded))
                                    } else {
                                        frame_meshes.insert(mesh_rel.as_str(), None);
                                        None
                                    }
                                })
                            else {
                                continue;
                            };
                            if preload_only
                                && (!loaded.is_static(ent.animation.as_ref())
                                    || !assets.needs_preload(&canon_str, stamp))
                            {
                                continue;
                            }
                            let effective_scale =
                                Vec3::new(scale.x * size.x, scale.y * size.y, scale.z * size.z);
                            let entity_model =
                                Mat4::from_scale_rotation_translation(effective_scale, rot, pos);
                            let model_mat = entity_model.to_cols_array_2d();
                            let is_static = loaded.is_static(ent.animation.as_ref());
                            let use_gpu_skinning = !is_static && loaded.supports_gpu_skinning();
                            let use_gpu_rigid_hierarchy = !is_static
                                && !use_gpu_skinning
                                && loaded.supports_gpu_rigid_hierarchy();

                            if use_gpu_skinning {
                                if seen_skinned_meshes.insert(canon_str.clone()) {
                                    pending_skinned_meshes.push((
                                        canon_str.clone(),
                                        stamp,
                                        Arc::clone(&loaded),
                                    ));
                                }
                                let skin_sets =
                                    loaded.compute_skin_matrices(ent.animation.as_ref());
                                let mut skin_offsets: Vec<Option<u32>> =
                                    vec![None; skin_sets.len()];
                                for (sec_idx, section) in loaded.skinned_sections.iter().enumerate()
                                {
                                    if section.indices.is_empty() {
                                        continue;
                                    }
                                    let (skinned_aabb, mut visibility) = if let Some(joint_bounds) =
                                        loaded
                                            .skinned_joint_bounds
                                            .get(sec_idx)
                                            .and_then(|b| b.as_ref())
                                        && !joint_bounds.is_empty()
                                        && let Some(palette) = skin_sets.get(section.skin_idx)
                                    {
                                        let mut min_w = Vec3::splat(f32::MAX);
                                        let mut max_w = Vec3::splat(f32::MIN);
                                        let mut valid = true;
                                        for &(ji, lc, lh) in joint_bounds {
                                            let Some(jm) = palette.get(ji) else {
                                                valid = false;
                                                break;
                                            };
                                            let m = entity_model * Mat4::from_cols_array_2d(jm);
                                            let (wc, wh) = world_aabb(m, lc, lh);
                                            min_w = min_w.min(wc - wh);
                                            max_w = max_w.max(wc + wh);
                                        }
                                        if valid && min_w.is_finite() && max_w.is_finite() {
                                            let wc = (min_w + max_w) * 0.5;
                                            let wh = (max_w - min_w) * 0.5;
                                            let mut vis = Visibility::test_aabb(
                                                views,
                                                frame.mirror,
                                                wc,
                                                wh,
                                                ent.cast_shadow && !ent.camera_space,
                                                ent.camera_space,
                                            );
                                            if !ent.camera_space
                                                && vis.0 & 1 != 0
                                                && !frame.occluders.is_empty()
                                            {
                                                let offset = wc - cam_pos;
                                                let radius = wh.length();
                                                if frame
                                                    .occluders
                                                    .iter()
                                                    .any(|face| face.hides(offset, radius))
                                                {
                                                    occluded_sections += 1;
                                                    vis.0 &= !1;
                                                }
                                            }
                                            (Some((wc, wh)), vis)
                                        } else {
                                            (
                                                None,
                                                Visibility(
                                                    1 | if ent.cast_shadow && !ent.camera_space {
                                                        14
                                                    } else {
                                                        0
                                                    } | if frame.mirror.is_some()
                                                        && !ent.camera_space
                                                    {
                                                        16
                                                    } else {
                                                        0
                                                    },
                                                ),
                                            )
                                        }
                                    } else {
                                        (
                                            None,
                                            Visibility(
                                                1 | if ent.cast_shadow && !ent.camera_space {
                                                    14
                                                } else {
                                                    0
                                                } | if frame.mirror.is_some() && !ent.camera_space {
                                                    16
                                                } else {
                                                    0
                                                },
                                            ),
                                        )
                                    };
                                    if ent.alpha_mode.unwrap_or(section.alpha_mode)
                                        == AlphaMode::Blend
                                    {
                                        visibility.0 &= 1;
                                    }
                                    if visibility.0 == 0 {
                                        continue;
                                    }
                                    for layer in 0..3 {
                                        if visibility.0 & (1 << (layer + 1)) != 0 {
                                            if let Some(aabb) = skinned_aabb {
                                                skinned_shadow_aabbs[layer].push(aabb);
                                            } else {
                                                skinned_shadow_unbounded[layer] = true;
                                            }
                                        }
                                    }
                                    let albedo_key = if let Some(et) = &explicit_albedo {
                                        Some(et.clone())
                                    } else if let Some(emb) = &section.embedded_texture {
                                        let k = format!("__gltf_sk_emb::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            true,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        Some(k)
                                    } else {
                                        None
                                    };
                                    let (normal_key, eff_normal_scale) = if let Some(en) =
                                        &explicit_normal
                                    {
                                        (Some(en.clone()), ent.normal_scale)
                                    } else if let Some(emb) = &section.embedded_normal_texture {
                                        let k = format!("__gltf_sk_nrm::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            false,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        (Some(k), section.normal_scale * ent.normal_scale)
                                    } else {
                                        (None, 0.0)
                                    };
                                    let mr_key = if let Some(emr) = &explicit_mr {
                                        Some(emr.clone())
                                    } else if let Some(emb) = &section.embedded_mr_texture {
                                        let k = format!("__gltf_sk_mr::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            false,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        Some(k)
                                    } else {
                                        None
                                    };
                                    let emissive = [
                                        section.emissive_factor[0] + ent.emissive[0],
                                        section.emissive_factor[1] + ent.emissive[1],
                                        section.emissive_factor[2] + ent.emissive[2],
                                    ];
                                    let eff_alpha_mode =
                                        ent.alpha_mode.unwrap_or(section.alpha_mode);
                                    let eff_cutoff = if ent.alpha_mode.is_some() {
                                        ent.alpha_cutoff
                                    } else {
                                        section.alpha_cutoff
                                    };
                                    let mut mat_key = MaterialKey::with_alpha(
                                        albedo_key,
                                        normal_key,
                                        mr_key,
                                        eff_normal_scale,
                                        emissive,
                                        eff_alpha_mode,
                                        eff_cutoff,
                                        ent.double_sided || section.double_sided,
                                    );
                                    mat_key.camera_space = ent.camera_space;
                                    if let Some(emb) = &section.embedded_emissive_texture {
                                        let k = format!(
                                            "__gltf_emit::{canon_str}#{use_gpu_skinning}:{sec_idx}"
                                        );
                                        push_pending_tex(
                                            &k,
                                            true,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        mat_key.emissive_key = Some(k);
                                    }
                                    let mesh_key = (canon_str.clone(), sec_idx);
                                    let group_key = (mesh_key.clone(), mat_key.clone());
                                    let gi = if let Some(&i) = skinned_index.get(&group_key) {
                                        i
                                    } else {
                                        let i = skinned_batches.len();
                                        skinned_batches.push(SkinnedBatch {
                                            mesh_key,
                                            material_key: mat_key,
                                            instances: Vec::new(),
                                        });
                                        skinned_index.insert(group_key, i);
                                        i
                                    };
                                    let j_off = if let Some(slot) =
                                        skin_offsets.get_mut(section.skin_idx)
                                    {
                                        *slot.get_or_insert_with(|| {
                                            let off = joint_mats.len() as u32;
                                            joint_mats
                                                .extend_from_slice(&skin_sets[section.skin_idx]);
                                            off
                                        })
                                    } else {
                                        0
                                    };
                                    skinned_batches[gi].instances.push((
                                        visibility,
                                        SkinnedInstanceRaw {
                                            model: model_mat,
                                            tint: color,
                                            joint_offset: j_off,
                                            _pad: [0; 3],
                                        },
                                    ));
                                }
                            } else if use_gpu_rigid_hierarchy {
                                if seen_rigid_hierarchy_meshes.insert(canon_str.clone()) {
                                    pending_rigid_hierarchy_meshes.push((
                                        canon_str.clone(),
                                        stamp,
                                        Arc::clone(&loaded),
                                    ));
                                }
                                let world_mats = loaded
                                    .compute_pose_world_matrices_for_render(ent.animation.as_ref());
                                let mesh_prefix = format!("__gltf_node::{canon_str}");
                                for draw in &loaded.rigid_node_draws {
                                    let sec_idx = draw.section_idx;
                                    let section = &loaded.rigid_node_sections[sec_idx];
                                    if section.indices.is_empty() {
                                        continue;
                                    }
                                    let node_world = world_mats
                                        .get(draw.node_idx)
                                        .copied()
                                        .unwrap_or(Mat4::IDENTITY);
                                    let combined = entity_model * node_world;
                                    let (local_center, local_radius) =
                                        loaded.rigid_node_bounds[sec_idx];
                                    let (aabb_local_c, aabb_local_h) =
                                        loaded.rigid_node_aabbs[sec_idx];
                                    let (aabb_wc, aabb_wh) =
                                        world_aabb(combined, aabb_local_c, aabb_local_h);
                                    let world_center = combined.transform_point3(local_center);
                                    let max_col = combined
                                        .x_axis
                                        .truncate()
                                        .length()
                                        .max(combined.y_axis.truncate().length())
                                        .max(combined.z_axis.truncate().length());
                                    let world_radius = local_radius * max_col;
                                    let mut visibility = Visibility::test_aabb(
                                        views,
                                        frame.mirror,
                                        aabb_wc,
                                        aabb_wh,
                                        ent.cast_shadow && !ent.camera_space,
                                        ent.camera_space,
                                    );
                                    if visibility.0 == 0 && !preload_only {
                                        continue;
                                    }
                                    if !ent.camera_space
                                        && !preload_only
                                        && visibility.0 & 1 != 0
                                        && !frame.occluders.is_empty()
                                    {
                                        let offset = world_center - cam_pos;
                                        if frame
                                            .occluders
                                            .iter()
                                            .any(|face| face.hides(offset, world_radius))
                                        {
                                            occluded_sections += 1;
                                            visibility.0 &= !1;
                                            if visibility.0 == 0 {
                                                continue;
                                            }
                                        }
                                    }
                                    let albedo_key = if let Some(et) = &explicit_albedo {
                                        Some(et.clone())
                                    } else if let Some(emb) = &section.embedded_texture {
                                        let k = format!("__gltf_rn_emb::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            true,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        Some(k)
                                    } else {
                                        None
                                    };
                                    let (normal_key, eff_normal_scale) = if let Some(en) =
                                        &explicit_normal
                                    {
                                        (Some(en.clone()), ent.normal_scale)
                                    } else if let Some(emb) = &section.embedded_normal_texture {
                                        let k = format!("__gltf_rn_nrm::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            false,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        (Some(k), section.normal_scale * ent.normal_scale)
                                    } else {
                                        (None, 0.0)
                                    };
                                    let mr_key = if let Some(emr) = &explicit_mr {
                                        Some(emr.clone())
                                    } else if let Some(emb) = &section.embedded_mr_texture {
                                        let k = format!("__gltf_rn_mr::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            false,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        Some(k)
                                    } else {
                                        None
                                    };
                                    let emissive = [
                                        section.emissive_factor[0] + ent.emissive[0],
                                        section.emissive_factor[1] + ent.emissive[1],
                                        section.emissive_factor[2] + ent.emissive[2],
                                    ];
                                    let eff_alpha_mode =
                                        ent.alpha_mode.unwrap_or(section.alpha_mode);
                                    let eff_cutoff = if ent.alpha_mode.is_some() {
                                        ent.alpha_cutoff
                                    } else {
                                        section.alpha_cutoff
                                    };
                                    let mut mat_key = MaterialKey::with_alpha(
                                        albedo_key,
                                        normal_key,
                                        mr_key,
                                        eff_normal_scale,
                                        emissive,
                                        eff_alpha_mode,
                                        eff_cutoff,
                                        ent.double_sided || section.double_sided,
                                    );
                                    mat_key.camera_space = ent.camera_space;
                                    if let Some(emb) = &section.embedded_emissive_texture {
                                        let k = format!("__gltf_rn_emit::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            true,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        mat_key.emissive_key = Some(k);
                                    }
                                    if preload_only {
                                        continue;
                                    }
                                    if eff_alpha_mode == AlphaMode::Blend {
                                        let mut tb = MeshBatch::new(mat_key, false);
                                        tb.append_mesh_section_mat4(section, combined, color);
                                        transparent_batches
                                            .push((cam_pos.distance_squared(world_center), tb));
                                    } else {
                                        let mesh_key = (mesh_prefix.clone(), sec_idx, false);
                                        let group_key = (mesh_key.clone(), mat_key.clone());
                                        let gi = if let Some(&i) = instanced_index.get(&group_key) {
                                            i
                                        } else {
                                            let i = instanced_batches.len();
                                            instanced_batches.push(InstancedBatch {
                                                mesh_key,
                                                material_key: mat_key,
                                                encloses_camera: false,
                                                min_depth: f32::MAX,
                                                mirror_needs_clip: false,
                                                instances: scratch.take_instance_vec(),
                                            });
                                            instanced_index.insert(group_key, i);
                                            i
                                        };
                                        if visibility.0 & 1 != 0 {
                                            let off = world_center - cam_pos;
                                            if off.length_squared() < world_radius * world_radius {
                                                instanced_batches[gi].encloses_camera = true;
                                            }
                                            let depth = off.dot(cam_fwd);
                                            instanced_batches[gi].min_depth =
                                                instanced_batches[gi].min_depth.min(depth);
                                        }
                                        if visibility.0 & 16 != 0
                                            && frame
                                                .mirror
                                                .is_some_and(|m| m.needs_clip(aabb_wc, aabb_wh))
                                        {
                                            instanced_batches[gi].mirror_needs_clip = true;
                                        }
                                        instanced_batches[gi].instances.push((
                                            visibility,
                                            InstanceRaw {
                                                model: combined.to_cols_array_2d(),
                                                tint: color,
                                            },
                                        ));
                                    }
                                }
                            } else {
                                if is_static && seen_static_meshes.insert(canon_str.clone()) {
                                    pending_static_meshes.push((
                                        canon_str.clone(),
                                        stamp,
                                        Arc::clone(&loaded),
                                    ));
                                }
                                let evaluated = if is_static {
                                    std::borrow::Cow::Borrowed(loaded.sections.as_slice())
                                } else {
                                    loaded.evaluate(ent.animation.as_ref())
                                };
                                for (sec_idx, section) in evaluated.iter().enumerate() {
                                    if section.indices.is_empty() {
                                        continue;
                                    }
                                    // Animated vertices can leave their rest bounds.
                                    let (static_aabb, mut visibility) = if is_static {
                                        let (lc, lh) = loaded.aabbs[sec_idx];
                                        let (wc, wh) = world_aabb(entity_model, lc, lh);
                                        let vis = Visibility::test_aabb(
                                            views,
                                            frame.mirror,
                                            wc,
                                            wh,
                                            ent.cast_shadow && !ent.camera_space,
                                            ent.camera_space,
                                        );
                                        (Some((wc, wh)), vis)
                                    } else {
                                        let vis = Visibility(
                                            1 | if ent.cast_shadow && !ent.camera_space {
                                                14
                                            } else {
                                                0
                                            } | if frame.mirror.is_some() && !ent.camera_space {
                                                16
                                            } else {
                                                0
                                            },
                                        );
                                        (None, vis)
                                    };
                                    if visibility.0 == 0 && !preload_only {
                                        continue;
                                    }
                                    let reduced = is_static
                                        && !preload_only
                                        && !ent.camera_space
                                        && snapshot.mode == PhysicsMode::Mode3D
                                        && loaded.reduced.get(sec_idx).is_some_and(Option::is_some)
                                        && ent.alpha_mode.unwrap_or(section.alpha_mode)
                                            == AlphaMode::Opaque
                                        && {
                                            let (center, radius) = loaded.bounds[sec_idx];
                                            let offset =
                                                pos + rot * (effective_scale * center) - cam_pos;
                                            let depth = offset.dot(camera_rot * -Vec3::Z);
                                            let radius =
                                                radius * effective_scale.abs().max_element();
                                            assets.lod.projected(
                                                (ent.id, sec_idx),
                                                radius,
                                                depth,
                                                projection_scale,
                                            )
                                        };
                                    if is_static
                                        && !ent.camera_space
                                        && !preload_only
                                        && visibility.0 & 1 != 0
                                        && !frame.occluders.is_empty()
                                    {
                                        let (center, radius) = loaded.bounds[sec_idx];
                                        let offset =
                                            pos + rot * (effective_scale * center) - cam_pos;
                                        let radius = radius * effective_scale.abs().max_element();
                                        if frame
                                            .occluders
                                            .iter()
                                            .any(|face| face.hides(offset, radius))
                                        {
                                            occluded_sections += 1;
                                            visibility.0 &= !1;
                                            if visibility.0 == 0 {
                                                continue;
                                            }
                                        }
                                    }
                                    let embedded = (is_static
                                        && !preload_only
                                        && explicit_albedo.is_none()
                                        && explicit_normal.is_none()
                                        && explicit_mr.is_none())
                                    .then(|| EmbeddedKey {
                                        path: mesh_rel,
                                        reduced,
                                        section: sec_idx,
                                        normal_scale: ent.normal_scale.to_bits(),
                                        emissive: ent.emissive.map(f32::to_bits),
                                        alpha: ent.alpha_mode,
                                        cutoff: ent.alpha_cutoff.to_bits(),
                                        double_sided: ent.double_sided,
                                        camera_space: ent.camera_space,
                                    });
                                    if let Some(&gi) =
                                        embedded.as_ref().and_then(|key| embedded_batches.get(key))
                                    {
                                        if visibility.0 & 1 != 0 {
                                            let (center, radius) = loaded.bounds[sec_idx];
                                            let wc = pos + rot * (effective_scale * center);
                                            let wr = radius * effective_scale.abs().max_element();
                                            let off = wc - cam_pos;
                                            if off.length_squared() < wr * wr {
                                                instanced_batches[gi].encloses_camera = true;
                                            }
                                            let depth = off.dot(cam_fwd);
                                            instanced_batches[gi].min_depth =
                                                instanced_batches[gi].min_depth.min(depth);
                                        }
                                        if visibility.0 & 16 != 0
                                            && static_aabb.is_none_or(|(wc, wh)| {
                                                frame.mirror.is_some_and(|m| m.needs_clip(wc, wh))
                                            })
                                        {
                                            instanced_batches[gi].mirror_needs_clip = true;
                                        }
                                        instanced_batches[gi].instances.push((
                                            visibility,
                                            InstanceRaw {
                                                model: model_mat,
                                                tint: color,
                                            },
                                        ));
                                        continue;
                                    }
                                    let albedo_key = if let Some(et) = &explicit_albedo {
                                        Some(et.clone())
                                    } else if let Some(emb) = &section.embedded_texture {
                                        let k = format!("__gltf_emb::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            true,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        Some(k)
                                    } else {
                                        None
                                    };
                                    let (normal_key, eff_normal_scale) =
                                        if let Some(en) = &explicit_normal {
                                            (Some(en.clone()), ent.normal_scale)
                                        } else if let Some(emb) = &section.embedded_normal_texture {
                                            let k = format!("__gltf_nrm::{canon_str}#sec{sec_idx}");
                                            push_pending_tex(
                                                &k,
                                                false,
                                                stamp,
                                                &MaterialImage::Rgba(emb.clone()),
                                            );
                                            (Some(k), section.normal_scale * ent.normal_scale)
                                        } else {
                                            (None, 0.0)
                                        };
                                    let mr_key = if let Some(emr) = &explicit_mr {
                                        Some(emr.clone())
                                    } else if let Some(emb) = &section.embedded_mr_texture {
                                        let k = format!("__gltf_mr::{canon_str}#sec{sec_idx}");
                                        push_pending_tex(
                                            &k,
                                            false,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        Some(k)
                                    } else {
                                        None
                                    };
                                    let emissive = [
                                        section.emissive_factor[0] + ent.emissive[0],
                                        section.emissive_factor[1] + ent.emissive[1],
                                        section.emissive_factor[2] + ent.emissive[2],
                                    ];
                                    let eff_alpha_mode =
                                        ent.alpha_mode.unwrap_or(section.alpha_mode);
                                    let eff_cutoff = if ent.alpha_mode.is_some() {
                                        ent.alpha_cutoff
                                    } else {
                                        section.alpha_cutoff
                                    };
                                    let mut mat_key = MaterialKey::with_alpha(
                                        albedo_key,
                                        normal_key,
                                        mr_key,
                                        eff_normal_scale,
                                        emissive,
                                        eff_alpha_mode,
                                        eff_cutoff,
                                        ent.double_sided || section.double_sided,
                                    );
                                    mat_key.camera_space = ent.camera_space;
                                    if let Some(emb) = &section.embedded_emissive_texture {
                                        let k = format!(
                                            "__gltf_emit::{canon_str}#{use_gpu_skinning}:{sec_idx}"
                                        );
                                        push_pending_tex(
                                            &k,
                                            true,
                                            stamp,
                                            &MaterialImage::Rgba(emb.clone()),
                                        );
                                        mat_key.emissive_key = Some(k);
                                    }
                                    if preload_only {
                                        continue;
                                    }
                                    if is_static && eff_alpha_mode != AlphaMode::Blend {
                                        let mesh_key = (canon_str.clone(), sec_idx, reduced);
                                        let group_key = (mesh_key.clone(), mat_key.clone());
                                        let gi = if let Some(&i) = instanced_index.get(&group_key) {
                                            i
                                        } else {
                                            let i = instanced_batches.len();
                                            instanced_batches.push(InstancedBatch {
                                                mesh_key,
                                                material_key: mat_key,
                                                encloses_camera: false,
                                                min_depth: f32::MAX,
                                                mirror_needs_clip: false,
                                                instances: scratch.take_instance_vec(),
                                            });
                                            instanced_index.insert(group_key, i);
                                            i
                                        };
                                        if let Some(key) = embedded {
                                            embedded_batches.insert(key, gi);
                                        }
                                        if visibility.0 & 1 != 0 {
                                            let (center, radius) = loaded.bounds[sec_idx];
                                            let wc = pos + rot * (effective_scale * center);
                                            let wr = radius * effective_scale.abs().max_element();
                                            let off = wc - cam_pos;
                                            if off.length_squared() < wr * wr {
                                                instanced_batches[gi].encloses_camera = true;
                                            }
                                            let depth = off.dot(cam_fwd);
                                            instanced_batches[gi].min_depth =
                                                instanced_batches[gi].min_depth.min(depth);
                                        }
                                        if visibility.0 & 16 != 0
                                            && static_aabb.is_none_or(|(wc, wh)| {
                                                frame.mirror.is_some_and(|m| m.needs_clip(wc, wh))
                                            })
                                        {
                                            instanced_batches[gi].mirror_needs_clip = true;
                                        }
                                        instanced_batches[gi].instances.push((
                                            visibility,
                                            InstanceRaw {
                                                model: model_mat,
                                                tint: color,
                                            },
                                        ));
                                    } else if eff_alpha_mode == AlphaMode::Blend {
                                        let mut tb = MeshBatch::new(mat_key, false);
                                        tb.append_mesh_section(
                                            section,
                                            pos,
                                            rot,
                                            effective_scale,
                                            color,
                                        );
                                        transparent_batches
                                            .push((cam_pos.distance_squared(pos), tb));
                                    } else {
                                        let bi = get_batch(
                                            &mut opaque_batches,
                                            &mut opaque_mirror_visible,
                                            &mut batch_index,
                                            scratch,
                                            mat_key,
                                            ent.cast_shadow,
                                        );
                                        opaque_mirror_visible[bi] |= visibility.0 & 16 != 0;
                                        opaque_batches[bi].append_mesh_section(
                                            section,
                                            pos,
                                            rot,
                                            effective_scale,
                                            color,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    RenderPrimitive::Box | RenderPrimitive::Sprite => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let eff_alpha_mode = ent.alpha_mode.unwrap_or_else(|| {
                            if color[3] < 0.995 {
                                AlphaMode::Blend
                            } else {
                                AlphaMode::Opaque
                            }
                        });
                        let mut mat_key = MaterialKey::with_alpha(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                            eff_alpha_mode,
                            ent.alpha_cutoff,
                            ent.double_sided,
                        );
                        mat_key.camera_space = ent.camera_space;
                        let eff_size = Vec3::new(
                            (size.x * scale.x).abs(),
                            (size.y * scale.y).abs(),
                            (size.z * scale.z).abs(),
                        );
                        if eff_alpha_mode == AlphaMode::Blend {
                            let mut tb = MeshBatch::new(mat_key, false);
                            tb.append_box_3d(pos, rot, eff_size, color, material);
                            transparent_batches.push((cam_pos.distance_squared(pos), tb));
                        } else if ent.roughness >= 0.01 && eff_size.min_element() > 1e-4 {
                            let radius = eff_size.length();
                            let model = Mat4::from_scale_rotation_translation(eff_size, rot, pos);
                            let (aabb_wc, aabb_wh) = world_aabb(model, Vec3::ZERO, Vec3::ONE);
                            let mut visibility = Visibility::test_aabb(
                                views,
                                frame.mirror,
                                aabb_wc,
                                aabb_wh,
                                ent.cast_shadow && !ent.camera_space,
                                ent.camera_space,
                            );
                            if visibility.0 == 0 {
                                continue;
                            }
                            if !ent.camera_space
                                && visibility.0 & 1 != 0
                                && !frame.occluders.is_empty()
                            {
                                let offset = pos - cam_pos;
                                if frame
                                    .occluders
                                    .iter()
                                    .any(|face| face.hides(offset, radius))
                                {
                                    occluded_sections += 1;
                                    visibility.0 &= !1;
                                    if visibility.0 == 0 {
                                        continue;
                                    }
                                }
                            }
                            need_unit_box = true;
                            mat_key.set_pbr_factors(ent.metallic, ent.roughness);
                            let gi = if let Some((false, ref cached_mat, cached_gi)) =
                                last_prim_batch
                                && cached_mat == &mat_key
                            {
                                cached_gi
                            } else {
                                let mesh_key = (PRIM_BOX_KEY.to_owned(), 0, false);
                                let group_key = (mesh_key.clone(), mat_key.clone());
                                let gi = if let Some(&i) = instanced_index.get(&group_key) {
                                    i
                                } else {
                                    let i = instanced_batches.len();
                                    instanced_batches.push(InstancedBatch {
                                        mesh_key,
                                        material_key: mat_key.clone(),
                                        encloses_camera: false,
                                        min_depth: f32::MAX,
                                        mirror_needs_clip: false,
                                        instances: scratch.take_instance_vec(),
                                    });
                                    instanced_index.insert(group_key, i);
                                    i
                                };
                                last_prim_batch = Some((false, mat_key, gi));
                                gi
                            };
                            if visibility.0 & 1 != 0 {
                                let off = pos - cam_pos;
                                if off.length_squared() < radius * radius {
                                    instanced_batches[gi].encloses_camera = true;
                                }
                                let depth = off.dot(cam_fwd);
                                instanced_batches[gi].min_depth =
                                    instanced_batches[gi].min_depth.min(depth);
                            }
                            if visibility.0 & 16 != 0
                                && frame.mirror.is_some_and(|m| m.needs_clip(aabb_wc, aabb_wh))
                            {
                                instanced_batches[gi].mirror_needs_clip = true;
                            }
                            let model_mat = model.to_cols_array_2d();
                            instanced_batches[gi].instances.push((
                                visibility,
                                InstanceRaw {
                                    model: model_mat,
                                    tint: color,
                                },
                            ));
                        } else {
                            let bi = get_batch(
                                &mut opaque_batches,
                                &mut opaque_mirror_visible,
                                &mut batch_index,
                                scratch,
                                mat_key,
                                ent.cast_shadow,
                            );
                            opaque_mirror_visible[bi] |= prim_vis.0 & 16 != 0;
                            opaque_batches[bi].append_box_3d(pos, rot, eff_size, color, material);
                        }
                    }
                    RenderPrimitive::Sphere | RenderPrimitive::Circle => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let eff_alpha_mode = ent.alpha_mode.unwrap_or_else(|| {
                            if color[3] < 0.995 {
                                AlphaMode::Blend
                            } else {
                                AlphaMode::Opaque
                            }
                        });
                        let mut mat_key = MaterialKey::with_alpha(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                            eff_alpha_mode,
                            ent.alpha_cutoff,
                            ent.double_sided,
                        );
                        mat_key.camera_space = ent.camera_space;
                        let eff_radii = Vec3::new(
                            (size.x * scale.x).abs().max(0.01),
                            (size.y * scale.y).abs().max(0.01),
                            (size.z * scale.z).abs().max(0.01),
                        );
                        if eff_alpha_mode == AlphaMode::Blend {
                            let mut tb = MeshBatch::new(mat_key, false);
                            tb.append_sphere_3d(pos, rot, eff_radii, color, material, (24, 36));
                            transparent_batches.push((cam_pos.distance_squared(pos), tb));
                        } else if ent.roughness >= 0.01 {
                            let radius = eff_radii.max_element();
                            let model = Mat4::from_scale_rotation_translation(eff_radii, rot, pos);
                            let (aabb_wc, aabb_wh) = world_aabb(model, Vec3::ZERO, Vec3::ONE);
                            let mut visibility = Visibility::test_aabb(
                                views,
                                frame.mirror,
                                aabb_wc,
                                aabb_wh,
                                ent.cast_shadow && !ent.camera_space,
                                ent.camera_space,
                            );
                            if visibility.0 == 0 {
                                continue;
                            }
                            if !ent.camera_space
                                && visibility.0 & 1 != 0
                                && !frame.occluders.is_empty()
                            {
                                let offset = pos - cam_pos;
                                if frame
                                    .occluders
                                    .iter()
                                    .any(|face| face.hides(offset, radius))
                                {
                                    occluded_sections += 1;
                                    visibility.0 &= !1;
                                    if visibility.0 == 0 {
                                        continue;
                                    }
                                }
                            }
                            need_unit_sphere = true;
                            mat_key.set_pbr_factors(ent.metallic, ent.roughness);
                            let gi = if let Some((true, ref cached_mat, cached_gi)) =
                                last_prim_batch
                                && cached_mat == &mat_key
                            {
                                cached_gi
                            } else {
                                let mesh_key = (PRIM_SPHERE_KEY.to_owned(), 0, false);
                                let group_key = (mesh_key.clone(), mat_key.clone());
                                let gi = if let Some(&i) = instanced_index.get(&group_key) {
                                    i
                                } else {
                                    let i = instanced_batches.len();
                                    instanced_batches.push(InstancedBatch {
                                        mesh_key,
                                        material_key: mat_key.clone(),
                                        encloses_camera: false,
                                        min_depth: f32::MAX,
                                        mirror_needs_clip: false,
                                        instances: scratch.take_instance_vec(),
                                    });
                                    instanced_index.insert(group_key, i);
                                    i
                                };
                                last_prim_batch = Some((true, mat_key, gi));
                                gi
                            };
                            if visibility.0 & 1 != 0 {
                                let off = pos - cam_pos;
                                if off.length_squared() < radius * radius {
                                    instanced_batches[gi].encloses_camera = true;
                                }
                                let depth = off.dot(cam_fwd);
                                instanced_batches[gi].min_depth =
                                    instanced_batches[gi].min_depth.min(depth);
                            }
                            if visibility.0 & 16 != 0
                                && frame.mirror.is_some_and(|m| m.needs_clip(aabb_wc, aabb_wh))
                            {
                                instanced_batches[gi].mirror_needs_clip = true;
                            }
                            let model_mat = model.to_cols_array_2d();
                            instanced_batches[gi].instances.push((
                                visibility,
                                InstanceRaw {
                                    model: model_mat,
                                    tint: color,
                                },
                            ));
                        } else {
                            let bi = get_batch(
                                &mut opaque_batches,
                                &mut opaque_mirror_visible,
                                &mut batch_index,
                                scratch,
                                mat_key,
                                ent.cast_shadow,
                            );
                            opaque_mirror_visible[bi] |= prim_vis.0 & 16 != 0;
                            opaque_batches[bi].append_sphere_3d(
                                pos,
                                rot,
                                eff_radii,
                                color,
                                material,
                                (24, 36),
                            );
                        }
                    }
                    RenderPrimitive::Capsule => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let eff_alpha_mode = ent.alpha_mode.unwrap_or_else(|| {
                            if color[3] < 0.995 {
                                AlphaMode::Blend
                            } else {
                                AlphaMode::Opaque
                            }
                        });
                        let mut mat_key = MaterialKey::with_alpha(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                            eff_alpha_mode,
                            ent.alpha_cutoff,
                            ent.double_sided,
                        );
                        mat_key.camera_space = ent.camera_space;
                        if eff_alpha_mode == AlphaMode::Blend {
                            let mut tb = MeshBatch::new(mat_key, false);
                            tb.append_capsule_3d(
                                pos,
                                rot,
                                (size.x * scale.x).abs().max(0.02),
                                (size.y * scale.y).abs().max(0.01),
                                color,
                                material,
                                (16, 28),
                            );
                            transparent_batches.push((cam_pos.distance_squared(pos), tb));
                        } else {
                            let bi = get_batch(
                                &mut opaque_batches,
                                &mut opaque_mirror_visible,
                                &mut batch_index,
                                scratch,
                                mat_key,
                                ent.cast_shadow,
                            );
                            opaque_mirror_visible[bi] |= prim_vis.0 & 16 != 0;
                            opaque_batches[bi].append_capsule_3d(
                                pos,
                                rot,
                                (size.x * scale.x).abs().max(0.02),
                                (size.y * scale.y).abs().max(0.01),
                                color,
                                material,
                                (16, 28),
                            );
                        }
                    }
                    RenderPrimitive::Heightfield => {
                        let model = Mat4::from_scale_rotation_translation(scale, rot, pos);
                        let style = ent.terrain.as_deref();
                        if let Some(grid) = ent.heightfield.as_ref()
                            && let Some(hf_key) =
                                heightfield_cache_key(grid, color, material, style, model)
                        {
                            let mut available = cached_heightfields.contains(&hf_key)
                                || seen_heightfields.contains(&hf_key);
                            if !available
                                && let Some(mut section) =
                                    mesh::build_heightfield_mesh(grid, color, material)
                            {
                                if let Some(style) = style {
                                    terrain::apply(&mut section, style, model);
                                }
                                seen_heightfields.insert(hf_key.clone());
                                pending_heightfield_meshes.push((hf_key.clone(), section));
                                available = true;
                            }
                            if available {
                                let eff_ns = if explicit_normal.is_some() {
                                    ent.normal_scale
                                } else {
                                    0.0
                                };
                                let mut mat_key = MaterialKey::with_alpha(
                                    explicit_albedo,
                                    explicit_normal,
                                    explicit_mr,
                                    eff_ns,
                                    ent.emissive,
                                    ent.alpha_mode.unwrap_or(AlphaMode::Opaque),
                                    ent.alpha_cutoff,
                                    ent.double_sided,
                                );
                                mat_key.camera_space = ent.camera_space;
                                let visibility = Visibility(
                                    1 | if ent.cast_shadow && !ent.camera_space {
                                        14
                                    } else {
                                        0
                                    } | if frame.mirror.is_some() && !ent.camera_space {
                                        16
                                    } else {
                                        0
                                    },
                                );
                                let mesh_key = (hf_key, 0, false);
                                let group_key = (mesh_key.clone(), mat_key.clone());
                                let gi = if let Some(&i) = instanced_index.get(&group_key) {
                                    i
                                } else {
                                    let i = instanced_batches.len();
                                    instanced_batches.push(InstancedBatch {
                                        mesh_key,
                                        material_key: mat_key,
                                        encloses_camera: true,
                                        min_depth: f32::MAX,
                                        mirror_needs_clip: true,
                                        instances: scratch.take_instance_vec(),
                                    });
                                    instanced_index.insert(group_key, i);
                                    i
                                };
                                if visibility.0 & 16 != 0 {
                                    instanced_batches[gi].mirror_needs_clip = true;
                                }
                                let model_mat = model.to_cols_array_2d();
                                instanced_batches[gi].instances.push((
                                    visibility,
                                    InstanceRaw {
                                        model: model_mat,
                                        tint: [1.0; 4],
                                    },
                                ));
                            }
                        }
                    }
                    RenderPrimitive::Plane => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let mut mat_key = MaterialKey::with_alpha(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                            ent.alpha_mode.unwrap_or(AlphaMode::Opaque),
                            ent.alpha_cutoff,
                            true,
                        );
                        mat_key.camera_space = ent.camera_space;
                        let bi = get_batch(
                            &mut opaque_batches,
                            &mut opaque_mirror_visible,
                            &mut batch_index,
                            scratch,
                            mat_key,
                            false,
                        );
                        opaque_mirror_visible[bi] |= frame.mirror.is_some() && !ent.camera_space;
                        opaque_batches[bi].append_plane_3d(pos, size.x.max(10.0), color, material);
                    }
                }
            }
        }
    }

    if !snapshot.trails.is_empty() {
        let view = if snapshot.mode == PhysicsMode::Mode2D {
            -Vec3::Z
        } else {
            (Vec3::from_array(camera.target) - Vec3::from_array(camera.position))
                .normalize_or(-Vec3::Z)
        };
        let mut sorted: Vec<(f32, usize)> = snapshot
            .trails
            .iter()
            .enumerate()
            .map(|(i, segment)| {
                let midpoint =
                    (Vec3::from_array(segment.start) + Vec3::from_array(segment.end)) * 0.5;
                (midpoint.distance_squared(cam_pos), i)
            })
            .collect();
        sorted.sort_by(|a, b| b.0.total_cmp(&a.0));
        let avg_dist = sorted.first().map(|(d, _)| *d).unwrap_or(0.0);
        let key =
            MaterialKey::with_alpha(None, None, None, 0.0, [0.0; 3], AlphaMode::Blend, 0.0, true);
        let mut batch = MeshBatch::new(key, false);
        for (_, idx) in sorted {
            batch.append_ribbon(&snapshot.trails[idx], view);
        }
        transparent_batches.push((avg_dist, batch));
    }

    // Sort transparent 3D objects strictly back-to-front by squared distance from camera.
    transparent_batches.sort_by(|a, b| b.0.total_cmp(&a.0));

    // Render deterministic particles last (camera-facing glowing billboards in 3D, unlit quads in 2D).
    if !snapshot.particles.is_empty() {
        match snapshot.mode {
            PhysicsMode::Mode2D => {
                let bi = get_batch(
                    &mut opaque_batches,
                    &mut opaque_mirror_visible,
                    &mut batch_index,
                    scratch,
                    MaterialKey::default(),
                    false,
                );
                let batch = &mut opaque_batches[bi];
                for p in &snapshot.particles {
                    let hs = (p.size * 0.5).max(0.01);
                    batch.append_rect_2d(
                        Vec3::from_array(p.position),
                        Quat::IDENTITY,
                        [hs, hs],
                        p.color,
                        [0.0, 0.0, 1.0, 1.0],
                        0.60,
                    );
                }
            }
            PhysicsMode::Mode3D => {
                let mut pb = MeshBatch::new(MaterialKey::default(), false);
                let mut foreground = MeshBatch::new(
                    MaterialKey {
                        camera_space: true,
                        ..Default::default()
                    },
                    false,
                );
                let eye = Vec3::from_array(camera.position);
                let target = Vec3::from_array(camera.target);
                let forward = (target - eye).normalize_or(-Vec3::Z);
                let up_hint = Vec3::from_array(camera.up).normalize_or(Vec3::Y);
                let right = forward.cross(up_hint).normalize_or(Vec3::X);
                let cam_up = right.cross(forward).normalize_or(Vec3::Y);
                for p in &snapshot.particles {
                    let hs = (p.size * 0.5).max(0.01);
                    let mut pos = Vec3::from_array(p.position);
                    let mut tail = Vec3::from_array(p.tail_offset);
                    let batch = if p.camera_space {
                        pos = eye + camera_rot * pos;
                        tail = camera_rot * tail;
                        &mut foreground
                    } else {
                        &mut pb
                    };
                    if tail.length_squared() > 1e-12 {
                        let mut faded = p.color;
                        faded[3] *= 0.18;
                        batch.append_ribbon(
                            &kardyn_core::TrailSegment {
                                start: (pos + tail).to_array(),
                                end: pos.to_array(),
                                widths: [p.size * 0.38, p.size],
                                colors: [faded, p.color],
                            },
                            forward,
                        );
                    }
                    batch.append_billboard_3d(pos, right, cam_up, hs, p.color);
                }
                transparent_batches.push((0.0, pb));
                transparent_batches.push((0.0, foreground));
            }
        }
    }

    Ok(BuiltScene {
        occluded_sections,
        opaque_batches,
        opaque_mirror_visible,
        transparent_batches,
        instanced_batches,
        skinned_batches,
        skinned_shadow_aabbs,
        skinned_shadow_unbounded,
        joint_mats,
        pending_textures,
        suppressed_texture_slots,
        pending_static_meshes,
        pending_rigid_hierarchy_meshes,
        pending_skinned_meshes,
        pending_heightfield_meshes,
        need_unit_box,
        need_unit_sphere,
    })
}

fn build_light_view_proj(light_dir: Vec3, center: Vec3, extent: f32, shadow_map_size: u32) -> Mat4 {
    // Stabilize the cascades against sub-texel camera motion and weapon bob.
    let texel = 2.0 * extent / shadow_map_size.max(1) as f32;
    let center = (center / texel).round() * texel;
    let dir = light_dir.normalize_or(Vec3::new(0.45, 0.85, 0.55));
    let pull = (extent * 1.8).max(24.0);
    let eye = center + dir * pull;
    let up = if dir.y.abs() > 0.95 { Vec3::Z } else { Vec3::Y };
    let view = look_at_rh(eye, center, up);
    let proj = orthographic_rh(-extent, extent, -extent, extent, 1.0, pull * 2.5 + 20.0);
    proj * view
}

fn build_spot_light_view_proj(pos: Vec3, dir: Vec3, cone_deg: f32, range: f32) -> Mat4 {
    let d = dir.normalize_or(Vec3::NEG_Y);
    let up = if d.y.abs() > 0.95 { Vec3::Z } else { Vec3::Y };
    let view = look_at_rh(pos, pos + d, up);
    let fov_rad = (cone_deg * 2.0).clamp(4.0, 170.0).to_radians();
    let proj = perspective_rh((fov_rad * 0.5).tan(), 1.0, 0.25, range.max(1.0));
    proj * view
}

fn build_projection_matrix(mode: PhysicsMode, cam: &CameraDesc, aspect: f32) -> Mat4 {
    match mode {
        PhysicsMode::Mode2D => {
            let half_h = cam.ortho_height * 0.5;
            let half_w = half_h * aspect;
            orthographic_rh(-half_w, half_w, -half_h, half_h, -10.0, 10.0)
        }
        PhysicsMode::Mode3D => perspective_rh(cam.tan_half_fov(aspect), aspect, 0.1, 200.0),
    }
}

/// Projection used by both the renderer and scene manipulation handles.
pub fn build_view_proj(mode: PhysicsMode, cam: &CameraDesc, aspect: f32) -> Mat4 {
    match mode {
        PhysicsMode::Mode2D => {
            let half_h = cam.ortho_height * 0.5;
            let half_w = half_h * aspect;
            let cx = cam.target[0];
            let cy = cam.target[1];
            orthographic_rh(
                cx - half_w,
                cx + half_w,
                cy - half_h,
                cy + half_h,
                -10.0,
                10.0,
            )
        }
        PhysicsMode::Mode3D => {
            let eye = Vec3::from_array(cam.position);
            let target = Vec3::from_array(cam.target);
            let up = Vec3::from_array(cam.up).normalize_or(Vec3::Y);
            let view = look_at_rh(eye, target, up);
            let proj = perspective_rh(cam.tan_half_fov(aspect), aspect, 0.1, 200.0);
            proj * view
        }
    }
}

fn orthographic_rh(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let rml = right - left;
    let tmb = top - bottom;
    let fmn = far - near;
    Mat4::from_cols_array_2d(&[
        [2.0 / rml, 0.0, 0.0, 0.0],
        [0.0, 2.0 / tmb, 0.0, 0.0],
        [0.0, 0.0, -1.0 / fmn, 0.0],
        [
            -(right + left) / rml,
            -(top + bottom) / tmb,
            -near / fmn,
            1.0,
        ],
    ])
}

fn look_at_rh(eye: Vec3, target: Vec3, up: Vec3) -> Mat4 {
    let delta = target - eye;
    let f = if delta.length_squared() > 1e-8 {
        delta.normalize()
    } else {
        -Vec3::Z
    };
    let up_n = if up.length_squared() > 1e-8 {
        up.normalize()
    } else {
        Vec3::Y
    };
    let cross = f.cross(up_n);
    let s = if cross.length_squared() > 1e-8 {
        cross.normalize()
    } else {
        let fallback_up = if f.y.abs() < 0.9 { Vec3::Y } else { Vec3::Z };
        f.cross(fallback_up).normalize_or(Vec3::X)
    };
    let u = s.cross(f);
    Mat4::from_cols_array_2d(&[
        [s.x, u.x, -f.x, 0.0],
        [s.y, u.y, -f.y, 0.0],
        [s.z, u.z, -f.z, 0.0],
        [-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0],
    ])
}

fn perspective_rh(tan_half_fov: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let h = 1.0 / tan_half_fov;
    let w = h / aspect;
    let r = far / (near - far);
    Mat4::from_cols_array_2d(&[
        [w, 0.0, 0.0, 0.0],
        [0.0, h, 0.0, 0.0],
        [0.0, 0.0, r, -1.0],
        [0.0, 0.0, r * near, 0.0],
    ])
}

#[cfg(test)]
mod tests {
    mod environment;
    use super::*;
    use kardyn_core::{
        AnimationState, EntityId, EntitySnapshot, HudItem, LightingDesc, ParticleSnapshot,
        PointLightDesc, TileVisualQuad,
    };

    fn make_entity(
        id: EntityId,
        name: &str,
        position: [f32; 3],
        primitive: RenderPrimitive,
        color: [f32; 4],
        render_size: [f32; 3],
    ) -> EntitySnapshot {
        EntitySnapshot {
            npc: None,
            combat: None,
            id,
            name: name.into(),
            tags: vec![],
            position,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            heightfield: None,
            terrain: None,
            primitive: Some(primitive),
            color,
            render_size,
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
        }
    }

    fn write_solid_png(path: &Path, width: u32, height: u32, rgba: [u8; 4]) {
        let file = File::create(path).unwrap();
        let mut enc = png::Encoder::new(BufWriter::new(file), width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        let mut buf = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..(width * height) {
            buf.extend_from_slice(&rgba);
        }
        w.write_image_data(&buf).unwrap();
    }

    #[test]
    fn heightfield_renders_lit_surface_with_smooth_normals() {
        let grid = kardyn_core::ColliderShape::Heightfield {
            heights: vec![0.0, 0.2, 0.0, 0.1, 0.7, 0.1, 0.0, 0.2, 0.0],
            rows: 3,
            cols: 3,
            scale: [2.0, 1.0, 2.0],
        };
        let mesh = mesh::build_heightfield_mesh(&grid, [0.2, 0.8, 0.3, 1.0], [0.0, 0.7]).unwrap();
        assert_eq!(mesh.indices.len(), 24);
        for v in &mesh.vertices {
            let n = Vec3::from_array(v.normal);
            let t = Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]);
            assert!(n.y > 0.0 && (n.length() - 1.0).abs() < 1e-5 && n.dot(t).abs() < 1e-5);
        }
        let mut terrain = make_entity(
            EntityId::new(0, 1),
            "terrain",
            [0.0; 3],
            RenderPrimitive::Heightfield,
            [0.2, 0.8, 0.3, 1.0],
            [1.0; 3],
        );
        terrain.heightfield = Some(grid);
        terrain.cast_shadow = true;
        let camera = CameraDesc {
            position: [0.0, 4.0, 6.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let mut snapshot = WorldSnapshot {
            scene_name: "terrain".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 0,
            elapsed_secs: 0.0,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: camera.clone(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![terrain],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let mut renderer = HeadlessRenderer::new().unwrap();
        let terrain = renderer
            .render_to_rgba(&snapshot, &camera, 128, 96, None)
            .unwrap();
        use kardyn_core::terrain::{TerrainBand, TerrainDesc};
        for (channel, color) in [(0, [1.0, 0.0, 0.0]), (2, [0.0, 0.0, 1.0])] {
            let mut style = TerrainDesc::default();
            let band = TerrainBand {
                at: 0.0,
                color,
                strength: 1.0,
            };
            if channel == 0 {
                style.heights.push(band);
            } else {
                style.slopes.push(band);
            }
            snapshot.entities[0].terrain = Some(Box::new(style));
            let frame = renderer
                .render_to_rgba(&snapshot, &camera, 128, 96, None)
                .unwrap();
            let pixels = frame
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[channel] > p[1].saturating_add(20) && p[channel] > p[2 - channel])
                .count();
            assert!(pixels > 300, "channel {channel} covered {pixels} pixels");
            assert_eq!(renderer.core.cached_heightfields.len(), 1);
        }
        snapshot.entities.clear();
        let empty = renderer
            .render_to_rgba(&snapshot, &camera, 128, 96, None)
            .unwrap();
        let changed = terrain
            .as_chunks::<4>()
            .0
            .iter()
            .zip(empty.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changed > 300,
            "terrain should cover visible pixels: {changed}"
        );
    }

    #[test]
    fn ribbon_and_inspector_each_render_visible_pixels() {
        let mut renderer = HeadlessRenderer::new().unwrap();
        let camera = CameraDesc {
            position: [0.0, 0.0, 8.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let mut snapshot = WorldSnapshot {
            scene_name: "ribbon-inspector".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 0,
            elapsed_secs: 0.0,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: camera.clone(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let baseline = renderer
            .render_to_rgba(&snapshot, &camera, 320, 240, None)
            .unwrap();
        snapshot.trails.push(kardyn_core::TrailSegment {
            start: [-2.0, 0.0, 0.0],
            end: [2.0, 0.0, 0.0],
            widths: [0.0, 0.7],
            colors: [[0.1, 0.8, 1.0, 0.0], [0.1, 0.8, 1.0, 1.0]],
        });
        let ribbon = renderer
            .render_to_rgba(&snapshot, &camera, 320, 240, None)
            .unwrap();
        let changed = |pixels: &[u8]| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(baseline.as_chunks::<4>().0.iter())
                .filter(|(a, b)| a[..3] != b[..3])
                .count()
        };
        assert!(changed(&ribbon) > 150, "ribbon must be visible");
        snapshot.trails.clear();
        snapshot.entities.push(make_entity(
            EntityId::new(0, 1),
            "torch",
            [0.0; 3],
            RenderPrimitive::Box,
            [0.0; 4],
            [1.0; 3],
        ));
        append_entity_inspector(&mut snapshot, 0, "Dynamic", true, true);
        let inspector = renderer
            .render_to_rgba(&snapshot, &camera, 320, 240, None)
            .unwrap();
        assert!(
            changed(&inspector) > 1000,
            "inspector panel and text must be visible"
        );
        let gold = inspector
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 150 && p[1] > 100 && p[2] < 100)
            .count();
        assert!(gold > 50, "gold border and selection must be visible");
    }

    #[test]
    fn renders_2d_and_3d_snapshots_with_shadows_and_msaa() {
        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");

        let mut floor_2d = make_entity(
            EntityId::new(0, 1),
            "floor",
            [0.0, -2.0, 0.0],
            RenderPrimitive::Plane,
            [0.3, 0.35, 0.42, 1.0],
            [15.0, 0.1, 0.1],
        );
        floor_2d.roughness = 0.8;
        let ball_2d = make_entity(
            EntityId::new(1, 1),
            "ball",
            [0.0, 1.0, 0.0],
            RenderPrimitive::Circle,
            [0.95, 0.4, 0.25, 1.0],
            [0.8, 0.8, 0.8],
        );

        let snap_2d = WorldSnapshot {
            scene_name: "test-2d".into(),
            font: None,
            mode: PhysicsMode::Mode2D,
            tick: 10,
            elapsed_secs: 0.16,
            background: [0.05, 0.07, 0.12, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![floor_2d, ball_2d],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let px_2d = renderer
            .render_to_rgba(&snap_2d, &CameraDesc::default(), 256, 192, None)
            .unwrap();
        assert_eq!(px_2d.len(), 256 * 192 * 4);
        assert!(
            px_2d
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 200 && p[0] > p[1].saturating_add(40)),
            "expected warm coral ball pixels in 2D render"
        );

        let mut floor_3d = make_entity(
            EntityId::new(0, 1),
            "floor",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Plane,
            [0.35, 0.38, 0.42, 1.0],
            [12.0, 0.1, 12.0],
        );
        floor_3d.metallic = 0.05;
        floor_3d.roughness = 0.85;
        let mut crate_3d = make_entity(
            EntityId::new(1, 1),
            "crate",
            [0.0, 1.0, 0.0],
            RenderPrimitive::Box,
            [0.9, 0.65, 0.2, 1.0],
            [0.8, 0.8, 0.8],
        );
        crate_3d.metallic = 0.2;
        crate_3d.roughness = 0.4;
        crate_3d.cast_shadow = true;

        let snap_3d = WorldSnapshot {
            scene_name: "test-3d".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 10,
            elapsed_secs: 0.16,
            background: [0.08, 0.12, 0.18, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![floor_3d, crate_3d],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let px_3d = renderer
            .render_to_rgba(&snap_3d, &CameraDesc::default(), 256, 192, None)
            .unwrap();
        assert_eq!(px_3d.len(), 256 * 192 * 4);
        assert!(
            px_3d
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 140 && p[1] > 90)
        );
    }

    #[test]
    fn normal_map_and_skinned_animation_visibly_change_rendered_frames() {
        let dir = std::env::temp_dir().join("kardyn_render_pbr_skin_gpu_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Compare flat box vs strongly tilted normal-mapped box.
        let tilted_nrm = dir.join("tilted_nrm.png");
        // Tangent-space normal tilted strongly away from light: (-0.85, -0.45, 0.27) -> RGB (19, 70, 162).
        write_solid_png(&tilted_nrm, 4, 4, [19, 70, 162, 255]);

        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        let cam = CameraDesc {
            position: [0.0, 1.2, 4.5],
            target: [0.0, 1.0, 0.0],
            ..Default::default()
        };

        let base_box = make_entity(
            EntityId::new(0, 1),
            "panel",
            [0.0, 1.0, 0.0],
            RenderPrimitive::Box,
            [0.85, 0.85, 0.88, 1.0],
            [1.0, 1.0, 0.2],
        );
        let mut mapped_box = base_box.clone();
        mapped_box.normal_texture_path = Some("tilted_nrm.png".into());
        mapped_box.normal_scale = 1.5;

        let make_snap = |ent: EntitySnapshot| WorldSnapshot {
            scene_name: "pbr-test".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.05, 0.06, 0.09, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![ent],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };

        let px_flat = renderer
            .render_to_rgba(&make_snap(base_box), &cam, 128, 96, Some(&dir))
            .unwrap();
        let px_nrm = renderer
            .render_to_rgba(&make_snap(mapped_box), &cam, 128, 96, Some(&dir))
            .unwrap();
        let diff_pixels: usize = px_flat
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_nrm.as_chunks::<4>().0.iter())
            .filter(|(a, b)| {
                a[0].abs_diff(b[0]) > 10 || a[1].abs_diff(b[1]) > 10 || a[2].abs_diff(b[2]) > 10
            })
            .count();
        assert!(
            diff_pixels > 500,
            "normal map should significantly alter lit surface shading (changed {diff_pixels} px)"
        );

        // 2. Render a 2-bone skinned triangle at t=0.0 vs t=1.0 and verify pixel movement.
        let mut bin = Vec::new();
        let push_f32s = |bin: &mut Vec<u8>, data: &[f32]| -> (usize, usize) {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let off = bin.len();
            for &f in data {
                bin.extend_from_slice(&f.to_le_bytes());
            }
            (off, bin.len() - off)
        };
        let (pos_off, pos_len) =
            push_f32s(&mut bin, &[-0.4, 0.0, 0.0, 0.4, 0.0, 0.0, 0.0, 2.2, 0.0]);
        let (nrm_off, nrm_len) =
            push_f32s(&mut bin, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let j_off = bin.len();
        bin.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
        let j_len = bin.len() - j_off;
        let (w_off, w_len) = push_f32s(
            &mut bin,
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
        );
        let ibms: Vec<f32> = [
            Mat4::IDENTITY,
            Mat4::from_translation(Vec3::new(0.0, -0.8, 0.0)),
        ]
        .iter()
        .flat_map(|m| m.to_cols_array())
        .collect();
        let (ibm_off, ibm_len) = push_f32s(&mut bin, &ibms);
        let (t_off, t_len) = push_f32s(&mut bin, &[0.0, 1.0]);
        let q0 = Quat::IDENTITY.to_array();
        let q1 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array();
        let (r_off, r_len) = push_f32s(
            &mut bin,
            &[q0[0], q0[1], q0[2], q0[3], q1[0], q1[1], q1[2], q1[3]],
        );
        std::fs::write(dir.join("arm.bin"), &bin).unwrap();
        std::fs::write(
            dir.join("arm.gltf"),
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0, 1] }}],
  "nodes": [
    {{ "mesh": 0, "skin": 0 }},
    {{ "translation": [0, 0, 0], "children": [2] }},
    {{ "name": "elbow", "translation": [0, 0.8, 0] }}
  ],
  "skins": [{{ "joints": [1, 2], "inverseBindMatrices": 4 }}],
  "animations": [{{
    "name": "swing",
    "channels": [{{ "sampler": 0, "target": {{ "node": 2, "path": "rotation" }} }}],
    "samplers": [{{ "input": 5, "interpolation": "LINEAR", "output": 6 }}]
  }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "arm.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nrm_off}, "byteLength": {nrm_len} }},
    {{ "buffer": 0, "byteOffset": {j_off}, "byteLength": {j_len} }},
    {{ "buffer": 0, "byteOffset": {w_off}, "byteLength": {w_len} }},
    {{ "buffer": 0, "byteOffset": {ibm_off}, "byteLength": {ibm_len} }},
    {{ "buffer": 0, "byteOffset": {t_off}, "byteLength": {t_len} }},
    {{ "buffer": 0, "byteOffset": {r_off}, "byteLength": {r_len} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-0.4, 0, 0], "max": [0.4, 2.2, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5121, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 4, "componentType": 5126, "count": 2, "type": "MAT4" }},
    {{ "bufferView": 5, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1] }},
    {{ "bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC4" }}
  ]
}}"#,
                bin.len()
            ),
        )
        .unwrap();

        let mut arm_t0 = make_entity(
            EntityId::new(2, 1),
            "arm",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Mesh,
            [0.95, 0.45, 0.2, 1.0],
            [1.0, 1.0, 1.0],
        );
        arm_t0.mesh_path = Some("arm.gltf".into());
        arm_t0.animation = Some(AnimationState {
            clip: Some("swing".into()),
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.0,
            ..Default::default()
        });
        let mut arm_t1 = arm_t0.clone();
        arm_t1.animation.as_mut().unwrap().time = 0.5;
        let mut arm_t2 = arm_t0.clone();
        arm_t2.animation.as_mut().unwrap().looping = false;
        arm_t2.animation.as_mut().unwrap().time = 1.0;

        // A half-weight override at the end of this linear clip should render
        // the same elbow angle as playing the unmodified clip at its midpoint.
        let mut layered = arm_t0.clone();
        layered.animation.as_mut().unwrap().mix =
            Some(Box::new(kardyn_core::mixing::AnimationMix {
                tree: None,
                layers: vec![kardyn_core::mixing::AnimationLayer {
                    clip: "swing".into(),
                    bones: vec!["elbow".into()],
                    weight: 0.5,
                    speed: 0.,
                    offset: 1.,
                    looping: false,
                    descendants: false,
                }],
            }));
        let px_layer = renderer
            .render_to_rgba(&make_snap(layered), &cam, 128, 96, Some(&dir))
            .unwrap();
        let px_t0 = renderer
            .render_to_rgba(&make_snap(arm_t0), &cam, 128, 96, Some(&dir))
            .unwrap();
        let px_t1 = renderer
            .render_to_rgba(&make_snap(arm_t1), &cam, 128, 96, Some(&dir))
            .unwrap();
        let px_t2 = renderer
            .render_to_rgba(&make_snap(arm_t2), &cam, 128, 96, Some(&dir))
            .unwrap();
        let diff_count = |a: &[u8], b: &[u8]| -> usize {
            a.as_chunks::<4>()
                .0
                .iter()
                .zip(b.as_chunks::<4>().0.iter())
                .filter(|(p, q)| p[0].abs_diff(q[0]) > 20 || p[1].abs_diff(q[1]) > 20)
                .count()
        };
        assert!(diff_count(&px_layer, &px_t1) < 20);
        let moved_mid = diff_count(&px_t0, &px_t1);
        let moved_end = diff_count(&px_t0, &px_t2);
        assert!(
            moved_mid > 200 && moved_end > 200,
            "skinned animation pose change must visibly move rendered pixels (mid={moved_mid}, end={moved_end})"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_2d_scene_with_2500_tiles_and_entities_never_clips_player() {
        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");

        let mut tile_visuals = Vec::with_capacity(2000);
        for i in 0..2000 {
            let x = (i % 50) as f32 - 25.0;
            let y = (i / 50) as f32 - 20.0;
            tile_visuals.push(TileVisualQuad {
                position: [x, y],
                half_size: 0.45,
                color: [0.2, 0.25, 0.32, 1.0],
                texture_path: None,
                uv_rect: [0.0, 0.0, 1.0, 1.0],
            });
        }

        // Also place 1,500 off-center background entities BEFORE the player to verify bounded Z.
        let mut entities = Vec::with_capacity(1501);
        for i in 0..1500u32 {
            let mut bg = make_entity(
                EntityId::new(i, 1),
                &format!("bg_{i}"),
                [100.0 + i as f32, 100.0, 0.0],
                RenderPrimitive::Box,
                [0.3, 0.3, 0.3, 1.0],
                [0.2, 0.2, 0.1],
            );
            bg.roughness = 1.0;
            entities.push(bg);
        }
        let mut player = make_entity(
            EntityId::new(1500, 1),
            "player",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Circle,
            [0.98, 0.18, 0.18, 1.0],
            [1.2, 1.2, 1.2],
        );
        player.tags = vec!["player".into()];
        entities.push(player);

        let snap = WorldSnapshot {
            scene_name: "stress-2d".into(),
            font: None,
            mode: PhysicsMode::Mode2D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.05, 0.06, 0.10, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities,
            tile_visuals,
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };

        let px = renderer
            .render_to_rgba(&snap, &CameraDesc::default(), 256, 192, None)
            .unwrap();
        assert!(
            px.as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 220 && p[1] < 130 && p[2] < 130),
            "player at index 1500 with 2000 tiles must remain visible and unclipped"
        );
    }

    #[test]
    fn point_lights_sky_gradient_particles_and_hud_render_visibly() {
        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        let cam = CameraDesc {
            position: [0.0, 2.0, 5.0],
            target: [0.0, 0.8, 0.0],
            ..Default::default()
        };
        let mut floor = make_entity(
            EntityId::new(0, 1),
            "floor",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Plane,
            [0.5, 0.5, 0.5, 1.0],
            [10.0, 0.1, 10.0],
        );
        floor.roughness = 0.7;

        let dark_lighting = LightingDesc {
            direction: [0.2, 0.9, 0.2],
            color: [1.0, 1.0, 1.0],
            intensity: 0.05,
            shadows: false,
            sky_top: Some([0.05, 0.10, 0.28]),
            sky_horizon: Some([0.35, 0.22, 0.18]),
            ..Default::default()
        };

        let base_snap = WorldSnapshot {
            scene_name: "m4-render".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: cam.clone(),
            lighting: dark_lighting.clone(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![floor.clone()],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let px_dark = renderer
            .render_to_rgba(&base_snap, &cam, 160, 120, None)
            .unwrap();

        let mut lit_snap = base_snap.clone();
        lit_snap.point_lights.push(PointLightDesc {
            name: "forge".into(),
            position: [0.0, 1.2, 0.0],
            color: [1.0, 0.45, 0.1],
            intensity: 14.0,
            range: 8.0,
            direction: None,
            cone_deg: None,
            shadow_caster: false,
        });
        // Exercise the high bit of the second mask word with everything
        // else behind the eye. A truncated table would leave the floor dark.
        let mut dense = lit_snap.clone();
        let mut behind = dense.point_lights[0].clone();
        behind.position = [0., 0., 500.];
        dense
            .point_lights
            .splice(0..0, std::iter::repeat_n(behind, 63));
        let high = renderer
            .render_to_rgba(&dense, &cam, 160, 120, None)
            .unwrap();
        let single = renderer
            .render_to_rgba(&lit_snap, &cam, 160, 120, None)
            .unwrap();
        assert!(single != px_dark);
        assert!(high == single);
        lit_snap.particles.push(ParticleSnapshot {
            tail_offset: [0.0; 3],
            camera_space: false,
            position: [0.0, 1.4, 0.5],
            color: [0.2, 0.95, 1.0, 1.0],
            size: 0.5,
        });
        lit_snap.hud.push(HudItem::Text {
            x: 0.05,
            y: 0.05,
            text: "SCORE 100".into(),
            scale: 1.5,
            color: [0.1, 1.0, 0.2, 1.0],
            align: kardyn_core::TextAlign::Left,
        });
        let px_lit = renderer
            .render_to_rgba(&lit_snap, &cam, 160, 120, None)
            .unwrap();

        // Point light + particle + green HUD text must brighten many pixels.
        let brighter: usize = px_lit
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_dark.as_chunks::<4>().0.iter())
            .filter(|(a, b)| (a[0] as i32 - b[0] as i32) > 25 || (a[1] as i32 - b[1] as i32) > 25)
            .count();
        assert!(
            brighter > 1000,
            "expected point light, particle, and HUD text to illuminate > 1000 pixels, got {brighter}"
        );
        // Verify bright green HUD text pixels in top-left quadrant.
        let green_hud = px_lit
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] > 200 && p[0] < 90 && p[2] < 100)
            .count();
        assert!(
            green_hud > 50,
            "expected crisp green HUD text pixels, got {green_hud}"
        );
    }

    #[test]
    fn hdr_bloom_and_fog_visibly_affect_3d_output() {
        use kardyn_core::PostProcessDesc;

        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        let cam = CameraDesc {
            position: [0.0, 0.0, 8.0],
            target: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut orb = make_entity(
            EntityId::new(0, 1),
            "glow_orb",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Sphere,
            [1.0, 0.5, 0.1, 1.0],
            [0.6, 0.6, 0.6],
        );
        orb.emissive = [4.0, 2.0, 0.4];

        let mut snap = WorldSnapshot {
            scene_name: "bloom-test".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                intensity: 0.2,
                shadows: false,
                ..Default::default()
            },
            post_process: PostProcessDesc::default(),
            point_lights: vec![],
            entities: vec![orb],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![HudItem::Text {
                x: 0.05,
                y: 0.05,
                text: "HDR".into(),
                scale: 1.5,
                color: [0.2, 1.0, 0.3, 1.0],
                align: kardyn_core::TextAlign::Left,
            }],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };

        let px_no_bloom = renderer
            .render_to_rgba(&snap, &cam, 160, 120, None)
            .unwrap();
        let lit_no_bloom = px_no_bloom
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 10 && p[1] < 220)
            .count();

        snap.post_process = PostProcessDesc {
            tonemap: true,
            exposure: 1.05,
            bloom_intensity: 0.85,
            bloom_threshold: 0.85,
            fog_color: None,
            fog_start: 12.0,
            fog_end: 45.0,
            ..Default::default()
        };
        let px_bloom = renderer
            .render_to_rgba(&snap, &cam, 160, 120, None)
            .unwrap();
        let lit_bloom = px_bloom
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 10 && p[1] < 220)
            .count();
        assert!(
            lit_bloom > lit_no_bloom + 150,
            "HDR bloom halo should illuminate > 150 extra surrounding pixels (no_bloom={lit_no_bloom}, bloom={lit_bloom})"
        );
        // HUD drawn after HDR composite remains crisp bright green.
        let green_hud = px_bloom
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] > 200 && p[0] < 90)
            .count();
        assert!(
            green_hud > 20,
            "unbloomed HUD text must stay crisp in HDR path"
        );

        // Enable heavy cyan distance fog on a non-emissive distant sphere and verify center shifts strongly blue/cyan.
        snap.entities[0].emissive = [0.0, 0.0, 0.0];
        snap.entities[0].color = [0.6, 0.12, 0.05, 1.0];
        snap.post_process.bloom_intensity = 0.0;
        let px_no_fog = renderer
            .render_to_rgba(&snap, &cam, 160, 120, None)
            .unwrap();
        snap.post_process.fog_color = Some([0.1, 0.65, 0.95]);
        snap.post_process.fog_start = 1.0;
        snap.post_process.fog_end = 9.0;
        let px_fog = renderer
            .render_to_rgba(&snap, &cam, 160, 120, None)
            .unwrap();
        let center_idx = (60 * 160 + 80) * 4;
        assert!(
            px_fog[center_idx + 2] > px_no_fog[center_idx + 2].saturating_add(80),
            "distance fog should shift orb center toward cyan/blue: no_fog={} fog={}",
            px_no_fog[center_idx + 2],
            px_fog[center_idx + 2]
        );
    }

    #[test]
    fn spotlights_frustum_culling_and_debug_lines_render_correctly() {
        use kardyn_core::DebugLine;

        // 1. Frustum culling rejects spheres behind camera or far off-axis while keeping in-view spheres.
        let cam = CameraDesc {
            position: [0.0, 2.0, 8.0],
            target: [0.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_deg: 50.0,
            ..Default::default()
        };
        let vp = build_view_proj(PhysicsMode::Mode3D, &cam, 16.0 / 9.0);
        let frustum = Frustum::from_view_proj(vp);
        assert!(frustum.intersects_sphere(Vec3::ZERO, 0.5));
        assert!(!frustum.intersects_sphere(Vec3::new(0.0, 0.0, 20.0), 0.5));
        assert!(!frustum.intersects_sphere(Vec3::new(50.0, 0.0, 0.0), 0.5));

        // 2. Spotlight aimed straight down illuminates floor center while leaving off-cone area darker,
        // and world-space bright green debug gizmo lines render visibly.
        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        let floor = make_entity(
            EntityId::new(0, 1),
            "floor",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Plane,
            [0.5, 0.5, 0.5, 1.0],
            [12.0, 0.1, 12.0],
        );
        let mut snap = WorldSnapshot {
            scene_name: "spot-debug".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                intensity: 0.02,
                shadows: false,
                ..Default::default()
            },
            post_process: Default::default(),
            point_lights: vec![PointLightDesc {
                name: "spot".into(),
                position: [0.0, 3.0, 0.0],
                color: [1.0, 0.25, 0.1],
                intensity: 20.0,
                range: 10.0,
                direction: Some([0.0, -1.0, 0.0]),
                cone_deg: Some(20.0),
                shadow_caster: false,
            }],
            entities: vec![floor],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![DebugLine {
                start: [-2.0, 1.0, 0.0],
                end: [2.0, 1.0, 0.0],
                color: [0.1, 1.0, 0.2, 1.0],
            }],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let px_hit = renderer
            .render_to_rgba(&snap, &cam, 160, 120, None)
            .unwrap();
        let green_line: usize = px_hit
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] > 180 && p[0] < 90)
            .count();
        assert!(
            green_line > 20,
            "world-space debug line should render > 20 bright green pixels, got {green_line}"
        );

        // Aiming the spotlight straight UP away from the floor must extinguish floor illumination.
        snap.point_lights[0].direction = Some([0.0, 1.0, 0.0]);
        let px_away = renderer
            .render_to_rgba(&snap, &cam, 160, 120, None)
            .unwrap();
        let lit_delta: usize = px_hit
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_away.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a[0] > b[0].saturating_add(35))
            .count();
        assert!(
            lit_delta > 150,
            "spotlight aimed at floor should strongly brighten > 150 pixels vs aimed away, got {lit_delta}"
        );
    }

    #[test]
    fn every_pass_gets_exactly_its_visible_transforms() {
        let inputs: Vec<_> = (0..32)
            .rev()
            .map(|bits| {
                let mut raw = InstanceRaw::zeroed();
                raw.tint[0] = bits as f32;
                (Visibility(bits), raw)
            })
            .collect();
        let mut packed = vec![InstanceRaw::zeroed()];
        for (pass, range) in pack_passes(&inputs, &mut packed, &mut Default::default())
            .iter()
            .enumerate()
        {
            let actual: Vec<_> = packed[range.start as usize..range.end as usize]
                .iter()
                .map(|r| r.tint[0] as u8)
                .collect();
            let expected: Vec<_> = (0..32)
                .rev()
                .filter(|bits| bits & (1 << pass) != 0)
                .collect();
            assert_eq!(actual, expected);
        }
        packed.clear();
        let mut previous = Default::default();
        // inputs[24] has bits = 7 (passes 0, 1, 2).
        let shared = pack_passes(&inputs[24..25], &mut packed, &mut previous);
        assert_eq!(
            pack_passes(&inputs[24..25], &mut packed, &mut previous),
            shared
        );
        assert_eq!(shared, [0..1, 0..1, 0..1, 0..0, 0..0]);
        assert_eq!(packed.len(), 1);
    }

    #[test]
    fn instance_writes_skip_unchanged_chunks_and_merge_adjacent_changes() {
        let step = 32 * std::mem::size_of::<InstanceRaw>();
        let old = vec![0; 4 * step];
        let mut next = old.clone();
        assert_eq!(changed_ranges(&old, &next).count(), 0);
        next[0] = 1;
        next[step + 1] = 1;
        next.push(2);
        assert_eq!(
            changed_ranges(&old, &next).collect::<Vec<_>>(),
            vec![0..2 * step, 4 * step..next.len()]
        );
        assert_eq!(changed_ranges(&[], &next).next(), Some(0..next.len()));
    }

    #[test]
    fn pass_visibility_separates_offscreen_casters_from_camera_only_geometry() {
        let camera = Frustum::from_view_proj(Mat4::IDENTITY);
        let shadow = Frustum::from_view_proj(Mat4::from_translation(Vec3::X * 4.0));
        let views = [Some(camera), Some(shadow), None, None];
        let offscreen = Vec3::new(-4.0, 0.0, 0.5);
        let mask = Visibility::test(&views, None, offscreen, 0.3, true, false);
        assert_eq!(mask, Visibility(2));
        assert_eq!(
            Visibility::test(&views, None, offscreen, 0.3, false, false),
            Visibility(0)
        );
        assert_eq!(
            Visibility::test(&views, None, Vec3::ZERO, 0.3, false, false),
            Visibility(1)
        );
    }

    #[test]
    fn static_mesh_instancing_and_capsule_render_correctly() {
        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        let glb_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/foundry-3d");
        let cam = CameraDesc {
            position: [0.0, 5.5, 11.5],
            target: [0.0, 1.0, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_deg: 50.0,
            ..Default::default()
        };
        let mut entities = vec![make_entity(
            EntityId::new(0, 1),
            "hero_capsule",
            [0.0, 1.0, 2.0],
            RenderPrimitive::Capsule,
            [0.18, 0.86, 0.95, 1.0],
            [0.45, 0.75, 0.45],
        )];
        entities[0].cast_shadow = true;
        // 16 instanced copies of the static CAD prop rendered through the retained GPU mesh cache.
        for i in 0..16u32 {
            let col = (i % 4) as f32 - 1.5;
            let row = (i / 4) as f32 - 1.5;
            let mut e = make_entity(
                EntityId::new(i + 1, 1),
                &format!("prop_{i}"),
                [col * 2.2, 0.6, row * 2.2 - 1.5],
                RenderPrimitive::Mesh,
                [1.0, 0.72, 0.25, 1.0],
                [1.0, 1.0, 1.0],
            );
            e.mesh_path = Some("assets/forge_anvil.glb".into());
            e.cast_shadow = true;
            entities.push(e);
        }
        let snap = WorldSnapshot {
            scene_name: "instancing-capsule".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.04, 0.05, 0.08, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                shadows: true,
                intensity: 1.5,
                ..Default::default()
            },
            post_process: Default::default(),
            point_lights: vec![],
            entities,
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let px = renderer
            .render_to_rgba(&snap, &cam, 240, 160, Some(&glb_root))
            .unwrap();
        assert!(
            !renderer.core.static_meshes.is_empty(),
            "static glTF mesh must be cached in retained GPU buffers"
        );
        let first = renderer.instance_stats();
        let repeat = renderer
            .render_to_rgba(&snap, &cam, 240, 160, Some(&glb_root))
            .unwrap();
        assert_eq!(repeat, px);
        assert!(first.upload_bytes > 0);
        assert_eq!(renderer.instance_stats().upload_bytes, 0);

        // A fully opaque wall can remove camera geometry, never its shadows.
        let mut blocked = snap.clone();
        blocked.entities.push(make_entity(
            EntityId::new(99, 1),
            "wall",
            [0., 2.5, 5.],
            RenderPrimitive::Box,
            [1.; 4],
            [4., 4., 0.1],
        ));
        let render = |r: &mut HeadlessRenderer, scene: &WorldSnapshot| {
            r.render_to_rgba(scene, &cam, 240, 160, Some(&glb_root))
                .unwrap()
        };
        let hidden = render(&mut renderer, &blocked);
        let stats = renderer.instance_stats();
        assert!(stats.occluded_sections > 0);
        assert!(stats.triangles < first.triangles);
        renderer.set_reference_mode(true);
        assert!(render(&mut renderer, &blocked) == hidden);
        renderer.set_reference_mode(false);
        blocked.entities.last_mut().unwrap().alpha_mode = Some(AlphaMode::Mask);
        render(&mut renderer, &blocked);
        assert_eq!(renderer.instance_stats().occluded_sections, 0);

        // Different shadow flags may share a camera draw. Material overrides
        // and foreground depth must remain separate, and blends stay sorted.
        let mut mixed = snap.clone();
        mixed.entities.remove(0);
        mixed.entities.truncate(6);
        mixed.entities[1].cast_shadow = false;
        mixed.entities[2].alpha_mode = Some(AlphaMode::Mask);
        mixed.entities[3].camera_space = true;
        mixed.entities[3].cast_shadow = true;
        mixed.entities[3].position = [0., 0., -2.];
        for e in &mut mixed.entities[4..] {
            e.alpha_mode = Some(AlphaMode::Blend);
        }
        let views = [Some(Frustum::from_view_proj(
            Mat4::from_scale(Vec3::splat(0.01)) * Mat4::from_translation(Vec3::Z * 30.),
        )); 4];
        let scene = build_scene_batches(
            &mixed,
            &cam,
            [960, 640],
            FrameViews {
                frusta: &views,
                mirror: None,
                occluders: &[],
            },
            Some(&glb_root),
            &mut AssetCache::new(),
            &Default::default(),
        )
        .unwrap();
        let mut kinds = [0; 3];
        for batch in scene.instanced_batches {
            let kind = if batch.material_key.camera_space {
                2
            } else if batch.material_key.alpha_mode == AlphaMode::Mask {
                1
            } else {
                0
            };
            kinds[kind] += 1;
            let masks: Vec<_> = batch.instances.iter().map(|(mask, _)| mask.0).collect();
            assert_eq!(masks, [vec![15, 1], vec![15], vec![1]][kind]);
        }
        assert!(kinds[0] > 0);
        assert_eq!(kinds, [kinds[0]; 3]);
        assert_eq!(scene.transparent_batches.len(), kinds[0] * 2);
        assert!(
            scene
                .transparent_batches
                .windows(2)
                .all(|pair| pair[0].0 >= pair[1].0)
        );
        let cyan_capsule: usize = px
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[2] > 140 && p[1] > 120 && p[0] < 100)
            .count();
        let warm_instances: usize = px
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 110 && p[0] > p[2].saturating_add(30))
            .count();
        assert!(
            cyan_capsule > 120,
            "3D capsule should render visibly (>120 cyan pixels), got {cyan_capsule}"
        );
        assert!(
            warm_instances > 400,
            "16 instanced static glTF meshes should render visibly (>400 warm pixels), got {warm_instances}"
        );
    }

    #[test]
    fn milestone8_csm_spotlight_shadows_alpha_mask_blend_gpu_skinning_skybox_and_ssao() {
        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        let dir = std::env::temp_dir().join(format!("kardyn-m8-render-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Write a 64x32 warm-magenta equirectangular skybox PNG and a half-opaque/half-transparent alpha mask PNG.
        let sky_png = dir.join("sky.png");
        write_solid_png(&sky_png, 64, 32, [215, 70, 230, 255]);
        let mask_png = dir.join("mask.png");
        {
            let file = File::create(&mask_png).unwrap();
            let mut enc = png::Encoder::new(BufWriter::new(file), 32, 32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            let mut buf = Vec::with_capacity(32 * 32 * 4);
            for y in 0..32u32 {
                for x in 0..32u32 {
                    if x < 16 {
                        buf.extend_from_slice(&[20, 235, 60, 255]); // opaque green half
                    } else {
                        let _ = y;
                        buf.extend_from_slice(&[20, 235, 60, 40]); // alpha < 0.5 cutoff
                    }
                }
            }
            w.write_image_data(&buf).unwrap();
        }

        // 1. Spotlight shadow map casts real shadow from an occluder box onto the floor.
        let cam = CameraDesc {
            position: [0.0, 5.5, 8.5],
            target: [0.0, 0.5, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_deg: 48.0,
            ..Default::default()
        };
        let floor = make_entity(
            EntityId::new(0, 1),
            "floor",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Plane,
            [0.65, 0.65, 0.65, 1.0],
            [14.0, 0.1, 14.0],
        );
        let mut blocker = make_entity(
            EntityId::new(1, 1),
            "blocker",
            [0.0, 1.6, 0.0],
            RenderPrimitive::Box,
            [0.3, 0.3, 0.35, 1.0],
            [1.1, 0.25, 1.1],
        );
        blocker.cast_shadow = true;
        let mut spot_snap = WorldSnapshot {
            scene_name: "m8-spot-shadow".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.02, 0.02, 0.04, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                intensity: 0.05,
                shadows: true,
                ..Default::default()
            },
            post_process: Default::default(),
            point_lights: vec![PointLightDesc {
                name: "spot".into(),
                position: [0.0, 5.0, 0.0],
                color: [1.0, 0.92, 0.78],
                intensity: 34.0,
                range: 14.0,
                direction: Some([0.0, -1.0, 0.0]),
                cone_deg: Some(36.0),
                shadow_caster: false,
            }],
            entities: vec![floor.clone(), blocker.clone()],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let px_no_spot_shadow = renderer
            .render_to_rgba(&spot_snap, &cam, 180, 120, None)
            .unwrap();
        spot_snap.point_lights[0].shadow_caster = true;
        let px_spot_shadow = renderer
            .render_to_rgba(&spot_snap, &cam, 180, 120, None)
            .unwrap();
        let darkened_by_spot_shadow: usize = px_no_spot_shadow
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_spot_shadow.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a[0] > b[0].saturating_add(20))
            .count();
        assert!(
            darkened_by_spot_shadow > 120,
            "spotlight shadow map should visibly darken >120 occluded floor pixels, got {darkened_by_spot_shadow}"
        );

        // 2. Equirectangular skybox + AlphaMode::Mask cutoff + sorted AlphaMode::Blend glass + SSAO.
        let mut wall_back = make_entity(
            EntityId::new(2, 1),
            "wall_back",
            [0.0, 1.5, -2.0],
            RenderPrimitive::Box,
            [0.92, 0.92, 0.94, 1.0],
            [3.2, 1.6, 0.25],
        );
        wall_back.cast_shadow = true;
        let mut mask_card = make_entity(
            EntityId::new(3, 1),
            "mask_card",
            [-1.3, 1.2, 0.8],
            RenderPrimitive::Box,
            [1.0, 1.0, 1.0, 1.0],
            [0.9, 0.9, 0.04],
        );
        mask_card.texture_path = Some("mask.png".into());
        mask_card.alpha_mode = Some(AlphaMode::Mask);
        mask_card.alpha_cutoff = 0.5;
        mask_card.double_sided = true;

        let mut glass_pane = make_entity(
            EntityId::new(4, 1),
            "glass_pane",
            [1.3, 1.2, 1.4],
            RenderPrimitive::Box,
            [0.15, 0.65, 1.0, 0.42],
            [0.95, 0.95, 0.06],
        );
        glass_pane.alpha_mode = Some(AlphaMode::Blend);
        glass_pane.double_sided = true;

        let mut m8_snap = WorldSnapshot {
            scene_name: "m8-sky-alpha-ssao".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                intensity: 1.3,
                shadows: true,
                skybox: Some("sky.png".into()),
                ibl_intensity: 1.2,
                ..Default::default()
            },
            post_process: kardyn_core::PostProcessDesc {
                tonemap: true,
                exposure: 1.0,
                ssao_intensity: 0.0,
                ssao_radius: 0.85,
                ..Default::default()
            },
            point_lights: vec![],
            entities: vec![floor.clone(), wall_back, mask_card, glass_pane],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let px_no_ssao = renderer
            .render_to_rgba(&m8_snap, &cam, 200, 140, Some(&dir))
            .unwrap();
        let magenta_sky: usize = px_no_ssao
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 120 && p[2] > 120 && p[1] < 110)
            .count();
        assert!(
            magenta_sky > 1500,
            "equirectangular skybox dome should render visibly (>1500 magenta sky pixels), got {magenta_sky}"
        );
        let mut variant = m8_snap.clone();
        variant.post_process.decals.push(kardyn_core::scene::Decal {
            position: [0., 0., 1.5],
            normal: [0., 1., 0.],
            radius: 0.7,
            depth: 0.2,
            color: [1., 0., 0., 1.],
        });
        let mut render = |s: &WorldSnapshot| {
            renderer
                .render_to_rgba(s, &cam, 200, 140, Some(&dir))
                .unwrap()
        };
        let marked = render(&variant);
        let changed = marked
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_no_ssao.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            (20..800).contains(&changed),
            "unexpected decal footprint {changed}"
        );
        variant.post_process.decals[0].normal = [0., -1., 0.];
        assert_eq!(render(&variant), px_no_ssao, "back projection");
        variant.post_process.decals[0].normal = [0., 1., 0.];
        variant.post_process.decals[0].position[1] = 0.6;
        assert_eq!(render(&variant), px_no_ssao, "depth rejection");
        variant.post_process.decals.clear();
        variant.post_process.contact_shadows = 1.;
        let contact = render(&variant);
        assert!(
            contact
                .iter()
                .zip(&px_no_ssao)
                .any(|(a, b)| *a < b.saturating_sub(4))
        );
        variant.post_process.contact_shadows = 0.;
        assert_eq!(
            render(&variant),
            px_no_ssao,
            "disabled effects retain no history"
        );
        m8_snap.post_process.ssao_intensity = 1.4;
        let px_ssao = renderer
            .render_to_rgba(&m8_snap, &cam, 200, 140, Some(&dir))
            .unwrap();
        let ssao_darkened: usize = px_no_ssao
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_ssao.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a[0] > b[0].saturating_add(12))
            .count();
        assert!(
            ssao_darkened > 100,
            "SSAO should visibly darken >100 corner/crevice pixels, got {ssao_darkened}"
        );

        // 3. GPU skeletal skinning caches bind-pose skinned mesh buffers and deforms joints on GPU.
        let foundry_root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/foundry-3d");
        let mut arm = make_entity(
            EntityId::new(5, 1),
            "arm",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Mesh,
            [1.0, 1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
        );
        arm.mesh_path = Some("assets/robot_arm.gltf".into());
        arm.cast_shadow = true;
        arm.animation = Some(AnimationState {
            clip: Some("wave".into()),
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.45,
            ..Default::default()
        });
        let skin_snap = WorldSnapshot {
            scene_name: "m8-gpu-skinning".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.45,
            background: [0.05, 0.07, 0.12, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![floor, arm],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        let _ = renderer
            .render_to_rgba(&skin_snap, &cam, 180, 120, Some(&foundry_root))
            .unwrap();
        assert!(
            !renderer.core.static_skinned_meshes.is_empty(),
            "animated skinned glTF should route through retained GPU skinning buffers"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalidating_skybox_releases_uploaded_env_texture_view() {
        let dir =
            std::env::temp_dir().join(format!("kardyn-skybox-invalidate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sky_path = dir.join("sky.png");
        {
            let file = File::create(&sky_path).unwrap();
            let mut enc = png::Encoder::new(BufWriter::new(file), 256, 128);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            let data = vec![180u8; 256 * 128 * 4];
            writer.write_image_data(&data).unwrap();
        }

        let cam = CameraDesc {
            position: [0.0, 1.5, 4.0],
            target: [0.0, 0.5, 0.0],
            ..Default::default()
        };
        let mut snap = WorldSnapshot {
            scene_name: "skybox-invalidate".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.05, 0.07, 0.1, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                skybox: Some("sky.png".into()),
                ..Default::default()
            },
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };

        let mut renderer = HeadlessRenderer::new().unwrap();
        let default_size = (
            renderer.core.default_env_view.texture().width(),
            renderer.core.default_env_view.texture().height(),
        );
        assert_eq!(default_size, (128, 64));

        let _ = renderer
            .render_to_rgba(&snap, &cam, 64, 64, Some(&dir))
            .unwrap();
        assert_eq!(
            (
                renderer.core.env_view.texture().width(),
                renderer.core.env_view.texture().height(),
            ),
            (256, 128)
        );
        assert!(matches!(
            renderer.core.env_cache_key,
            EnvCacheKey::File(_, _)
        ));

        assert!(renderer.invalidate_asset(&sky_path));
        assert_eq!(renderer.core.env_cache_key, EnvCacheKey::Default);
        assert_eq!(
            (
                renderer.core.env_view.texture().width(),
                renderer.core.env_view.texture().height(),
            ),
            default_size
        );

        let _ = renderer
            .render_to_rgba(&snap, &cam, 64, 64, Some(&dir))
            .unwrap();
        assert_eq!(
            (
                renderer.core.env_view.texture().width(),
                renderer.core.env_view.texture().height(),
            ),
            (256, 128)
        );

        renderer.invalidate_all_assets();
        assert_eq!(renderer.core.env_cache_key, EnvCacheKey::Default);
        assert_eq!(
            (
                renderer.core.env_view.texture().width(),
                renderer.core.env_view.texture().height(),
            ),
            default_size
        );

        snap.lighting.skybox = None;
        let _ = renderer
            .render_to_rgba(&snap, &cam, 64, 64, Some(&dir))
            .unwrap();
        assert_eq!(
            (
                renderer.core.env_view.texture().width(),
                renderer.core.env_view.texture().height(),
            ),
            default_size
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unicode_hud_renders_real_glyphs_and_resizes_atlas_on_font_switch() {
        let dir = std::env::temp_dir().join(format!(
            "kardyn-unicode-font-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ascii_chars: Vec<char> = (32u8..=126u8).map(char::from).collect();
        let ascii_font_path = dir.join("ascii_only.ttf");
        std::fs::write(
            &ascii_font_path,
            font::tests::embedded_ttf_subset(&ascii_chars),
        )
        .unwrap();

        let cam = CameraDesc::default();
        let make_snap = |font: Option<&str>, text: &str| WorldSnapshot {
            scene_name: "unicode-hud".into(),
            font: font.map(str::to_owned),
            mode: PhysicsMode::Mode2D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc::default(),
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![
                HudItem::Rect {
                    x: 0.0,
                    y: 0.8,
                    w: 1.0,
                    h: 0.2,
                    color: [0.0, 0.0, 1.0, 1.0],
                },
                HudItem::Text {
                    x: 0.05,
                    y: 0.15,
                    text: text.into(),
                    scale: 2.0,
                    color: [1.0, 1.0, 1.0, 1.0],
                    align: kardyn_core::TextAlign::Left,
                },
            ],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };

        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        assert_eq!(
            (
                renderer.core.hud_atlas_tex.width(),
                renderer.core.hud_atlas_tex.height(),
            ),
            (1024, 1024)
        );

        let unicode_px = renderer
            .render_to_rgba(&make_snap(None, "éñΩЖ€"), &cam, 200, 100, Some(&dir))
            .unwrap();
        let qmarks_px = renderer
            .render_to_rgba(&make_snap(None, "?????"), &cam, 200, 100, Some(&dir))
            .unwrap();
        assert_ne!(
            unicode_px, qmarks_px,
            "supported Unicode glyphs should render distinct pixels from '?'"
        );
        // Bottom solid blue rect uses SOLID_UV and must sample full alpha on 1024x1024.
        let bottom_pixel = &unicode_px[(90 * 200 + 100) * 4..(90 * 200 + 100) * 4 + 4];
        assert!(
            bottom_pixel[2] > 240 && bottom_pixel[0] < 10 && bottom_pixel[1] < 10,
            "expected solid blue rect via SOLID_UV on 1024x1024, got {bottom_pixel:?}"
        );

        let missing_px = renderer
            .render_to_rgba(&make_snap(None, "🦊世"), &cam, 200, 100, Some(&dir))
            .unwrap();
        let fallback_px = renderer
            .render_to_rgba(&make_snap(None, "??"), &cam, 200, 100, Some(&dir))
            .unwrap();
        assert_eq!(
            missing_px, fallback_px,
            "unsupported scripts/emoji should match '?' fallback on GPU"
        );

        // Switch to the 512x512 ASCII-only font to exercise GPU atlas texture resize.
        let ascii_accent_px = renderer
            .render_to_rgba(
                &make_snap(Some("ascii_only.ttf"), "Renée"),
                &cam,
                200,
                100,
                Some(&dir),
            )
            .unwrap();
        assert_eq!(
            (
                renderer.core.hud_atlas_tex.width(),
                renderer.core.hud_atlas_tex.height(),
            ),
            (512, 512)
        );
        let ascii_qmark_px = renderer
            .render_to_rgba(
                &make_snap(Some("ascii_only.ttf"), "Ren?e"),
                &cam,
                200,
                100,
                Some(&dir),
            )
            .unwrap();
        assert_eq!(
            ascii_accent_px, ascii_qmark_px,
            "absent accent in ASCII-only custom font must fall back to '?'"
        );
        let bottom_pixel_512 = &ascii_accent_px[(90 * 200 + 100) * 4..(90 * 200 + 100) * 4 + 4];
        assert!(
            bottom_pixel_512[2] > 240 && bottom_pixel_512[0] < 10 && bottom_pixel_512[1] < 10,
            "expected solid blue rect via SOLID_UV on 512x512, got {bottom_pixel_512:?}"
        );

        // Switch back to embedded 1024x1024 default and verify real 'é' returns.
        let restored_accent_px = renderer
            .render_to_rgba(&make_snap(None, "Renée"), &cam, 200, 100, Some(&dir))
            .unwrap();
        assert_eq!(
            (
                renderer.core.hud_atlas_tex.width(),
                renderer.core.hud_atlas_tex.height(),
            ),
            (1024, 1024)
        );
        let restored_qmark_px = renderer
            .render_to_rgba(&make_snap(None, "Ren?e"), &cam, 200, 100, Some(&dir))
            .unwrap();
        assert_ne!(restored_accent_px, restored_qmark_px);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rigid_hierarchy_instancing_matches_cpu_evaluate_pose() {
        let glb_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/third-person-3d/assets/courier.glb");
        let mut assets = AssetCache::new();
        let (_, loaded) = assets.load_gltf(&glb_path).expect("load courier.glb");
        assert!(
            loaded.supports_gpu_rigid_hierarchy(),
            "courier.glb should use GPU rigid hierarchy instancing"
        );
        assert!(!loaded.supports_gpu_skinning());

        for (clip, time) in [("idle", 0.0f32), ("run", 0.35), ("strike", 0.18)] {
            let anim = AnimationState {
                clip: Some(clip.to_string()),
                playing: true,
                looping: true,
                speed: 1.0,
                time,
                ..Default::default()
            };
            let cpu_sections = loaded.evaluate(Some(&anim));
            let world_mats = loaded.compute_pose_world_matrices_for_render(Some(&anim));

            let cpu_tris: usize = cpu_sections.iter().map(|s| s.indices.len() / 3).sum();
            let inst_tris: usize = loaded
                .rigid_node_draws
                .iter()
                .map(|d| loaded.rigid_node_sections[d.section_idx].indices.len() / 3)
                .sum();
            assert_eq!(
                inst_tris, cpu_tris,
                "triangle count must match CPU evaluate for clip={clip}"
            );

            // Compare world-space transformed vertex positions between rigid_node_draws and evaluate().
            let mut inst_positions: Vec<Vec3> = Vec::new();
            for draw in &loaded.rigid_node_draws {
                let sec = &loaded.rigid_node_sections[draw.section_idx];
                let m = world_mats[draw.node_idx];
                for v in &sec.vertices {
                    inst_positions.push(m.transform_point3(Vec3::from_array(v.position)));
                }
            }
            let cpu_positions: Vec<Vec3> = cpu_sections
                .iter()
                .flat_map(|s| s.vertices.iter().map(|v| Vec3::from_array(v.position)))
                .collect();
            assert_eq!(inst_positions.len(), cpu_positions.len());
            let mut max_err = 0.0f32;
            for (a, b) in inst_positions.iter().zip(&cpu_positions) {
                max_err = max_err.max(a.distance(*b));
            }
            assert!(
                max_err < 1e-4,
                "rigid hierarchy vertex parity exceeded tolerance for clip={clip}: max_err={max_err}"
            );
        }
    }

    #[test]
    fn instanced_primitives_preserve_outward_winding_and_cache_shadows() {
        for (label, section) in [
            ("box", mesh::build_unit_box_section()),
            ("sphere", mesh::build_unit_sphere_section()),
        ] {
            let mut outward = 0usize;
            for tri in section.indices.as_chunks::<3>().0 {
                let p0 = Vec3::from_array(section.vertices[tri[0] as usize].position);
                let p1 = Vec3::from_array(section.vertices[tri[1] as usize].position);
                let p2 = Vec3::from_array(section.vertices[tri[2] as usize].position);
                let face_n = (p1 - p0).cross(p2 - p0);
                if face_n.length_squared() < 1e-10 {
                    continue;
                }
                let avg_n = Vec3::from_array(section.vertices[tri[0] as usize].normal)
                    + Vec3::from_array(section.vertices[tri[1] as usize].normal)
                    + Vec3::from_array(section.vertices[tri[2] as usize].normal);
                assert!(
                    face_n.dot(avg_n) > 0.0,
                    "{label} triangle must wind outward CCW"
                );
                outward += 1;
            }
            assert!(outward > 0);
        }

        let cam = CameraDesc {
            position: [0.0, 3.0, 7.0],
            target: [0.0, 0.5, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_deg: 55.0,
            ..Default::default()
        };
        let mut bx = make_entity(
            EntityId::new(1, 1),
            "crate",
            [-1.2, 0.5, 0.0],
            RenderPrimitive::Box,
            [0.8, 0.3, 0.2, 1.0],
            [0.6, 0.6, 0.6],
        );
        bx.cast_shadow = true;
        let mut sp = make_entity(
            EntityId::new(2, 1),
            "orb",
            [1.2, 0.6, 0.0],
            RenderPrimitive::Sphere,
            [0.2, 0.7, 0.9, 1.0],
            [0.5, 0.5, 0.5],
        );
        sp.cast_shadow = true;
        let snap = WorldSnapshot {
            scene_name: "instanced-prim-test".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.05, 0.07, 0.1, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                shadows: true,
                intensity: 2.0,
                ..Default::default()
            },
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![bx, sp],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };

        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
        assert!(
            !renderer
                .core
                .static_meshes
                .contains_key(&(PRIM_BOX_KEY.to_owned(), 0, false))
        );
        let f1 = renderer.render_to_rgba(&snap, &cam, 160, 90, None).unwrap();
        assert!(
            renderer
                .core
                .static_meshes
                .contains_key(&(PRIM_BOX_KEY.to_owned(), 0, false))
        );
        assert!(
            renderer
                .core
                .static_meshes
                .contains_key(&(PRIM_SPHERE_KEY.to_owned(), 0, false))
        );
        let sig_after_f1 = renderer.core.shadow_signatures;
        assert!(sig_after_f1[0].is_some() && sig_after_f1[1].is_some());

        // Second identical frame must reuse cached shadow layers (zero shadow draws).
        let f2 = renderer.render_to_rgba(&snap, &cam, 160, 90, None).unwrap();
        assert_eq!(f1, f2);
        let stats = renderer.instance_stats();
        assert_eq!(stats.draws[1], 0, "near shadow cascade should be cached");
        assert_eq!(stats.draws[2], 0, "far shadow cascade should be cached");
        assert!(
            stats.draws[0] >= 2,
            "camera pass should draw instanced box & sphere"
        );
    }

    #[test]
    fn ssao_depth_to_view_z_matches_full_inv_proj() {
        let proj_persp = perspective_rh(55.0f32.to_radians().tan() * 0.5, 16.0 / 9.0, 0.1, 200.0);
        let proj_ortho = orthographic_rh(-10.0, 10.0, -6.0, 6.0, -10.0, 10.0);
        let mut matrices = vec![proj_persp.inverse(), proj_ortho.inverse()];
        for world_min in [0.02f32, 0.05] {
            let mut remap = Mat4::IDENTITY;
            remap.z_axis.z = 1.0 - world_min;
            remap.w_axis.z = world_min;
            matrices.push((remap * proj_persp).inverse());
        }
        for inv_proj in matrices {
            let cols = inv_proj.to_cols_array_2d();
            for &nx in &[-0.9f32, -0.25, 0.0, 0.4, 0.95] {
                for &ny in &[-0.85f32, 0.0, 0.7] {
                    for &d in &[0.05f32, 0.25, 0.5, 0.85, 0.995] {
                        let full = inv_proj * glam::Vec4::new(nx, ny, d, 1.0);
                        let expected_z = full.z / full.w;
                        let fast_z = (cols[2][2] * d + cols[3][2]) / (cols[2][3] * d + cols[3][3]);
                        assert!(
                            (expected_z - fast_z).abs() < 1e-4,
                            "depth_to_view_z mismatch: expected={expected_z}, fast={fast_z}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn scene_build_scratch_recycles_and_caps_capacity() {
        let mut scratch = SceneBuildScratch::default();
        let mut batch = scratch.take_batch(MaterialKey::default(), false);
        batch.vertices.reserve(200_000);
        batch.indices.reserve(300_000);
        scratch.recycle_batch(batch);
        assert_eq!(scratch.opaque_batch_pool.len(), 1);
        assert!(scratch.opaque_batch_pool[0].vertices.capacity() <= 131_072);
        assert!(scratch.opaque_batch_pool[0].indices.capacity() <= 262_144);

        let mut vec = scratch.take_instance_vec();
        vec.reserve(80_000);
        scratch.recycle_instance_vec(vec);
        assert_eq!(scratch.instanced_vec_pool.len(), 1);
        assert!(scratch.instanced_vec_pool[0].capacity() <= 65_536);

        let reused = scratch.take_instance_vec();
        assert!(reused.is_empty());
        assert!(reused.capacity() >= 65_536);
    }

    #[test]
    fn compact_mesh_buffers_and_dirty_shadow_rects_preserve_geometry() {
        let mk = |pos: [f32; 3], nrm: [f32; 3], uv: [f32; 2], a: f32| Vertex {
            position: pos,
            normal: nrm,
            uv,
            color: [1.0, 1.0, 1.0, a],
            material: [0.0, 0.5],
            tangent: [1.0, 0.0, 0.0, 1.0],
        };
        // Two triangles sharing an edge whose vertices differ only in normal (hard seam).
        let section = MeshSection {
            vertices: vec![
                mk([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0], 1.0),
                mk([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0], 1.0),
                mk([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0], 1.0),
                mk([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0], 1.0),
                mk([1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0], 0.5),
                mk([0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0], 1.0),
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
            embedded_texture: None,
            embedded_normal_texture: None,
            embedded_mr_texture: None,
            embedded_emissive_texture: None,
            normal_scale: 1.0,
            emissive_factor: [0.0; 3],
            alpha_mode: AlphaMode::Mask,
            alpha_cutoff: 0.5,
            double_sided: true,
        };
        let (mask_verts, mask_indices) = mask_geometry(&section);
        assert_eq!(
            mask_verts.len(),
            4,
            "hard-normal seam should weld to 4 verts"
        );
        assert_eq!(mask_indices.len(), 6);

        let sk = |pos: [f32; 3], nrm: [f32; 3], j0: u32| SkinnedVertex {
            position: pos,
            normal: nrm,
            uv: [0.0, 0.0],
            color: [1.0; 4],
            material: [0.0, 0.5],
            tangent: [1.0, 0.0, 0.0, 1.0],
            joints: [j0, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        };
        let sk_sec = assets::SkinnedMeshSection {
            vertices: vec![
                sk([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0),
                sk([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 1),
                sk([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], 1),
                sk([1.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1),
                sk([1.0, 1.0, 0.0], [1.0, 0.0, 0.0], 1),
                sk([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], 1),
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
            skin_idx: 0,
            embedded_texture: None,
            embedded_normal_texture: None,
            embedded_mr_texture: None,
            embedded_emissive_texture: None,
            normal_scale: 1.0,
            emissive_factor: [0.0; 3],
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            double_sided: false,
        };
        let (sk_verts, sk_indices) = skinned_shadow_geometry(&sk_sec);
        assert_eq!(
            sk_verts.len(),
            4,
            "skinned shadow verts should weld normal seams"
        );
        assert_eq!(sk_indices.len(), 6);

        let ortho = orthographic_rh(-10.0, 10.0, -10.0, 10.0, -10.0, 10.0);
        // Two overlapping AABBs near center merge into one rect; one far-away AABB stays separate.
        let rects = shadow_dirty_rects_for_aabbs(
            ortho,
            512,
            &[
                (Vec3::new(0.0, 0.0, 0.0), Vec3::splat(0.5)),
                (Vec3::new(0.4, 0.2, 0.0), Vec3::splat(0.5)),
                (Vec3::new(8.0, 8.0, 0.0), Vec3::splat(0.5)),
            ],
        );
        assert_eq!(
            rects.len(),
            2,
            "overlapping rects merge, disjoint rect stays separate"
        );
        for [x, y, w, h] in rects {
            assert!(w > 0 && h > 0 && x + w <= 512 && y + h <= 512);
        }
    }

    #[test]
    fn shadow_static_cache_restores_dirty_rects_for_moving_and_vanishing_skinned_casters() {
        let dir = std::env::temp_dir().join("kardyn_render_shadow_static_cache_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut bin = Vec::new();
        let push_f32s = |bin: &mut Vec<u8>, data: &[f32]| -> (usize, usize) {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let off = bin.len();
            for &f in data {
                bin.extend_from_slice(&f.to_le_bytes());
            }
            (off, bin.len() - off)
        };
        let (pos_off, pos_len) =
            push_f32s(&mut bin, &[-0.6, 0.0, 0.0, 0.6, 0.0, 0.0, 0.0, 2.4, 0.0]);
        let (nrm_off, nrm_len) =
            push_f32s(&mut bin, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let j_off = bin.len();
        bin.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
        let j_len = bin.len() - j_off;
        let (w_off, w_len) = push_f32s(
            &mut bin,
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
        );
        let ibms: Vec<f32> = [
            Mat4::IDENTITY,
            Mat4::from_translation(Vec3::new(0.0, -0.8, 0.0)),
        ]
        .iter()
        .flat_map(|m| m.to_cols_array())
        .collect();
        let (ibm_off, ibm_len) = push_f32s(&mut bin, &ibms);
        let (t_off, t_len) = push_f32s(&mut bin, &[0.0, 1.0]);
        let q0 = Quat::IDENTITY.to_array();
        let q1 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4).to_array();
        let (r_off, r_len) = push_f32s(
            &mut bin,
            &[q0[0], q0[1], q0[2], q0[3], q1[0], q1[1], q1[2], q1[3]],
        );
        std::fs::write(dir.join("caster.bin"), &bin).unwrap();
        std::fs::write(
            dir.join("caster.gltf"),
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0, 1] }}],
  "nodes": [
    {{ "mesh": 0, "skin": 0 }},
    {{ "translation": [0, 0, 0], "children": [2] }},
    {{ "name": "top", "translation": [0, 0.8, 0] }}
  ],
  "skins": [{{ "joints": [1, 2], "inverseBindMatrices": 4 }}],
  "animations": [{{
    "name": "swing",
    "channels": [{{ "sampler": 0, "target": {{ "node": 2, "path": "rotation" }} }}],
    "samplers": [{{ "input": 5, "interpolation": "LINEAR", "output": 6 }}]
  }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "caster.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nrm_off}, "byteLength": {nrm_len} }},
    {{ "buffer": 0, "byteOffset": {j_off}, "byteLength": {j_len} }},
    {{ "buffer": 0, "byteOffset": {w_off}, "byteLength": {w_len} }},
    {{ "buffer": 0, "byteOffset": {ibm_off}, "byteLength": {ibm_len} }},
    {{ "buffer": 0, "byteOffset": {t_off}, "byteLength": {t_len} }},
    {{ "buffer": 0, "byteOffset": {r_off}, "byteLength": {r_len} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-0.6, 0, 0], "max": [0.6, 2.4, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5121, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 4, "componentType": 5126, "count": 2, "type": "MAT4" }},
    {{ "bufferView": 5, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1] }},
    {{ "bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC4" }}
  ]
}}"#,
                bin.len()
            ),
        )
        .unwrap();

        let cam = CameraDesc {
            position: [0.0, 6.5, 9.0],
            target: [0.0, 0.0, 0.0],
            fov_deg: 50.0,
            ..Default::default()
        };
        let build_snap = |pillar_x: f32, skinned_x: Option<f32>| {
            let mut ground = make_entity(
                EntityId::new(1, 1),
                "ground",
                [0.0, -0.25, 0.0],
                RenderPrimitive::Box,
                [0.75, 0.78, 0.72, 1.0],
                [16.0, 0.5, 16.0],
            );
            ground.cast_shadow = true;
            let mut pillar = make_entity(
                EntityId::new(2, 1),
                "pillar",
                [pillar_x, 1.0, 0.0],
                RenderPrimitive::Box,
                [0.65, 0.55, 0.45, 1.0],
                [0.8, 2.0, 0.8],
            );
            pillar.cast_shadow = true;
            let mut entities = vec![ground, pillar];
            if let Some(sx) = skinned_x {
                let mut sk = make_entity(
                    EntityId::new(3, 1),
                    "caster",
                    [sx, 0.0, 0.0],
                    RenderPrimitive::Mesh,
                    [0.9, 0.3, 0.2, 1.0],
                    [1.0, 1.0, 1.0],
                );
                sk.mesh_path = Some("caster.gltf".into());
                sk.cast_shadow = true;
                sk.animation = Some(AnimationState {
                    clip: Some("swing".into()),
                    playing: true,
                    looping: true,
                    speed: 1.0,
                    time: if sx > 1.0 { 0.8 } else { 0.2 },
                    ..Default::default()
                });
                entities.push(sk);
            }
            WorldSnapshot {
                scene_name: "shadow-static-cache".into(),
                font: None,
                mode: PhysicsMode::Mode3D,
                tick: 1,
                elapsed_secs: 0.016,
                background: [0.05, 0.07, 0.1, 1.0],
                camera: cam.clone(),
                lighting: LightingDesc {
                    shadows: true,
                    intensity: 2.0,
                    direction: [-0.4, -1.0, -0.2],
                    ..Default::default()
                },
                post_process: kardyn_core::PostProcessDesc {
                    ssao_intensity: 0.0,
                    contact_shadows: 0.0,
                    bloom_intensity: 0.0,
                    tonemap: true,
                    ..Default::default()
                },
                point_lights: vec![],
                entities,
                tile_visuals: vec![],
                particles: vec![],
                trails: vec![],
                debug_lines: vec![],
                hud: vec![],
                collisions: vec![],
                audio_events: vec![],
                state: Default::default(),
                inventories: Default::default(),
                impacts: Default::default(),
                components: Default::default(),
                events: Default::default(),
                persistent_entities: vec![],
                logs: vec![],
            }
        };

        let mut cached = HeadlessRenderer::new().expect("cached renderer");
        let fresh = || HeadlessRenderer::new().expect("fresh renderer");

        // Frames 1 & 2: stabilize rigid casters and bake the static rigid shadow cache.
        let s_pos_a = build_snap(-2.0, Some(0.0));
        let _ = cached
            .render_to_rgba(&s_pos_a, &cam, 160, 120, Some(&dir))
            .unwrap();
        let _ = cached
            .render_to_rgba(&s_pos_a, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert!(cached.core.shadow_static_tex.is_some());
        assert!(cached.core.shadow_static_signatures[0].is_some());

        // Frame 3: move skinned caster; static rigid cache hits (0 rigid shadow draws) with exact parity.
        let s_pos_b = build_snap(-2.0, Some(2.4));
        let cached_b = cached
            .render_to_rgba(&s_pos_b, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert_eq!(
            cached.instance_stats().draws[1],
            0,
            "near rigid shadow should be cached"
        );
        assert_eq!(
            cached.instance_stats().draws[2],
            0,
            "far rigid shadow should be cached"
        );
        let ref_b = fresh()
            .render_to_rgba(&s_pos_b, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert_eq!(
            cached_b, ref_b,
            "moving skinned caster must leave no stale shadow ghost"
        );

        // Frame 4: remove skinned caster completely; dirty rect must restore clean rigid depth.
        let s_rigid_only = build_snap(-2.0, None);
        let cached_none = cached
            .render_to_rgba(&s_rigid_only, &cam, 160, 120, Some(&dir))
            .unwrap();
        let ref_none = fresh()
            .render_to_rgba(&s_rigid_only, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert_eq!(
            cached_none, ref_none,
            "vanishing skinned caster must clear its shadow"
        );

        // Frame 5 -> Frame 6: move rigid pillar away and back to verify invalidation.
        let s_moved_rigid = build_snap(0.5, Some(2.4));
        let _ = cached
            .render_to_rgba(&s_moved_rigid, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert!(cached.core.shadow_static_signatures[0].is_none());
        let cached_back = cached
            .render_to_rgba(&s_pos_b, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert_eq!(
            cached_back, ref_b,
            "returning to prior rigid signature must stay exact"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn depth_prepass_ssao_resolve_and_planar_capture_modes_work_across_quality_presets() {
        let dir = std::env::temp_dir().join("kardyn_render_prepass_ssao_planar_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Alpha-masked cutout texture: opaque center, transparent border.
        {
            let file = File::create(dir.join("leaf.png")).unwrap();
            let mut enc = png::Encoder::new(BufWriter::new(file), 8, 8);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            let mut buf = Vec::with_capacity(8 * 8 * 4);
            for y in 0..8 {
                for x in 0..8 {
                    let inside = (2..6).contains(&x) && (2..6).contains(&y);
                    buf.extend_from_slice(if inside {
                        &[40, 180, 60, 255]
                    } else {
                        &[40, 180, 60, 0]
                    });
                }
            }
            w.write_image_data(&buf).unwrap();
        }

        let cam = CameraDesc {
            position: [0.0, 2.2, 6.0],
            target: [0.0, 0.4, 0.0],
            fov_deg: 55.0,
            ..Default::default()
        };
        let mut floor = make_entity(
            EntityId::new(1, 1),
            "floor",
            [0.0, -0.05, 0.0],
            RenderPrimitive::Box,
            [0.3, 0.35, 0.42, 1.0],
            [12.0, 0.1, 12.0],
        );
        floor.cast_shadow = false;
        let mut solid = make_entity(
            EntityId::new(2, 1),
            "solid",
            [-1.2, 0.8, 0.0],
            RenderPrimitive::Box,
            [0.85, 0.3, 0.25, 1.0],
            [1.0, 1.6, 1.0],
        );
        solid.cast_shadow = true;
        let mut cutout = make_entity(
            EntityId::new(3, 1),
            "cutout",
            [1.1, 1.0, 0.2],
            RenderPrimitive::Box,
            [1.0, 1.0, 1.0, 1.0],
            [1.2, 1.6, 0.2],
        );
        cutout.texture_path = Some("leaf.png".into());
        cutout.alpha_mode = Some(AlphaMode::Mask);
        cutout.alpha_cutoff = 0.5;
        cutout.double_sided = true;
        let mut glass = make_entity(
            EntityId::new(4, 1),
            "glass",
            [0.0, 0.9, 1.8],
            RenderPrimitive::Box,
            [0.4, 0.7, 0.95, 0.35],
            [1.8, 1.2, 0.05],
        );
        glass.alpha_mode = Some(AlphaMode::Blend);

        let snap = WorldSnapshot {
            scene_name: "prepass-ssao-planar".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.06, 0.09, 0.14, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                shadows: true,
                intensity: 1.5,
                planar_reflection: Some(kardyn_core::PlanarReflection {
                    center: [0.0, 0.0, 0.0],
                    half_extents: [5.5, 0.15, 5.5],
                    strength: 0.85,
                    ripple: 0.0,
                    water: false,
                }),
                ..Default::default()
            },
            post_process: kardyn_core::PostProcessDesc {
                ssao_intensity: 0.7,
                contact_shadows: 0.3,
                bloom_intensity: 0.2,
                tonemap: true,
                ..Default::default()
            },
            point_lights: vec![kardyn_core::PointLightDesc {
                name: "fill".into(),
                position: [1.5, 2.5, 2.0],
                color: [1.0, 0.85, 0.65],
                intensity: 8.0,
                range: 10.0,
                direction: None,
                cone_deg: None,
                shadow_caster: false,
            }],
            entities: vec![floor, solid, cutout, glass],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: vec![],
            logs: vec![],
        };

        // High preset (4x MSAA): exercises ssao_depth resolve, small direct capture, then resized large prepass capture.
        let mut high = HeadlessRenderer::with_quality(QualityPreset::High.settings()).unwrap();
        high.set_profiling_enabled(true);
        let small = high
            .render_to_rgba(&snap, &cam, 200, 150, Some(&dir))
            .unwrap();
        assert!(
            small
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 80 || p[1] > 80)
        );
        if high.gpu_timestamp_capabilities().supported {
            let names: Vec<_> = high
                .last_frame_profile()
                .unwrap()
                .gpu
                .as_ref()
                .unwrap()
                .passes
                .iter()
                .map(|p| p.name)
                .collect();
            assert!(names.contains(&"depth_prepass"));
            assert!(names.contains(&"ssao_depth"));
            assert!(names.contains(&"planar_reflection"));
            assert!(
                !names.contains(&"planar_reflection_depth"),
                "small mirror scissor should skip planar_reflection_depth"
            );
        }
        // Resize to 960x640 so the half-res mirror scissor crosses the prepass threshold and ssao_depth resizes cleanly.
        let large = high
            .render_to_rgba(&snap, &cam, 960, 640, Some(&dir))
            .unwrap();
        assert!(
            large
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 80 || p[1] > 80)
        );
        if high.gpu_timestamp_capabilities().supported {
            let names: Vec<_> = high
                .last_frame_profile()
                .unwrap()
                .gpu
                .as_ref()
                .unwrap()
                .passes
                .iter()
                .map(|p| p.name)
                .collect();
            assert!(names.contains(&"planar_reflection_depth"));
            assert!(names.contains(&"ssao_depth"));
        }

        // Medium preset (1x MSAA + SSAO enabled): exercises direct single-sample depth without ssao_depth pass.
        let med_settings = QualitySettings {
            anti_aliasing: AntiAliasing::Off,
            ssao: true,
            ..QualityPreset::Medium.settings()
        };
        let mut med = HeadlessRenderer::with_quality(med_settings).unwrap();
        med.set_profiling_enabled(true);
        let med_px = med
            .render_to_rgba(&snap, &cam, 200, 150, Some(&dir))
            .unwrap();
        assert!(
            med_px
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 80 || p[1] > 80)
        );
        if med.gpu_timestamp_capabilities().supported {
            let names: Vec<_> = med
                .last_frame_profile()
                .unwrap()
                .gpu
                .as_ref()
                .unwrap()
                .passes
                .iter()
                .map(|p| p.name)
                .collect();
            assert!(names.contains(&"depth_prepass"));
            assert!(names.contains(&"ssao"));
            assert!(
                !names.contains(&"ssao_depth"),
                "1x MSAA must sample depth directly without ssao_depth resolve"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shadow_static_cache_invalidates_on_asset_eviction_and_cull_mode_changes() {
        let dir = std::env::temp_dir().join(format!(
            "kardyn_render_shadow_invalidation_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let push_f32s = |bin: &mut Vec<u8>, data: &[f32]| -> (usize, usize) {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let off = bin.len();
            for &f in data {
                bin.extend_from_slice(&f.to_le_bytes());
            }
            (off, bin.len() - off)
        };
        let write_pillar = |dir: &Path, x_offset: f32| {
            let mut bin = Vec::new();
            let x0 = x_offset - 0.6;
            let x1 = x_offset + 0.6;
            let (pos_off, pos_len) = push_f32s(
                &mut bin,
                &[x0, 0.0, 0.0, x1, 0.0, 0.0, x1, 2.4, 0.0, x0, 2.4, 0.0],
            );
            let (nrm_off, nrm_len) = push_f32s(
                &mut bin,
                &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            );
            let idx_off = bin.len();
            for idx in [0u16, 1, 2, 0, 2, 3] {
                bin.extend_from_slice(&idx.to_le_bytes());
            }
            let idx_len = bin.len() - idx_off;
            std::fs::write(dir.join("pillar.bin"), &bin).unwrap();
            std::fs::write(
                dir.join("pillar.gltf"),
                format!(
                    r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1 }},
      "indices": 2,
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "pillar.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nrm_off}, "byteLength": {nrm_len} }},
    {{ "buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [{x0:.2}, 0.00, 0.00], "max": [{x1:.2}, 2.40, 0.00] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR" }}
  ]
}}"#,
                    bin.len()
                ),
            )
            .unwrap();
        };
        write_pillar(&dir, -2.0);

        let mut sk_bin = Vec::new();
        let (pos_off, pos_len) =
            push_f32s(&mut sk_bin, &[-0.5, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 2.0, 0.0]);
        let (nrm_off, nrm_len) =
            push_f32s(&mut sk_bin, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let j_off = sk_bin.len();
        sk_bin.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
        let j_len = sk_bin.len() - j_off;
        let (w_off, w_len) = push_f32s(
            &mut sk_bin,
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
        );
        let ibms: Vec<f32> = [
            Mat4::IDENTITY,
            Mat4::from_translation(Vec3::new(0.0, -0.8, 0.0)),
        ]
        .iter()
        .flat_map(|m| m.to_cols_array())
        .collect();
        let (ibm_off, ibm_len) = push_f32s(&mut sk_bin, &ibms);
        let (t_off, t_len) = push_f32s(&mut sk_bin, &[0.0, 1.0]);
        let q0 = Quat::IDENTITY.to_array();
        let q1 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4).to_array();
        let (r_off, r_len) = push_f32s(
            &mut sk_bin,
            &[q0[0], q0[1], q0[2], q0[3], q1[0], q1[1], q1[2], q1[3]],
        );
        std::fs::write(dir.join("caster.bin"), &sk_bin).unwrap();
        std::fs::write(
            dir.join("caster.gltf"),
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0, 1] }}],
  "nodes": [
    {{ "mesh": 0, "skin": 0 }},
    {{ "translation": [0, 0, 0], "children": [2] }},
    {{ "name": "top", "translation": [0, 0.8, 0] }}
  ],
  "skins": [{{ "joints": [1, 2], "inverseBindMatrices": 4 }}],
  "animations": [{{
    "name": "swing",
    "channels": [{{ "sampler": 0, "target": {{ "node": 2, "path": "rotation" }} }}],
    "samplers": [{{ "input": 5, "interpolation": "LINEAR", "output": 6 }}]
  }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "caster.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nrm_off}, "byteLength": {nrm_len} }},
    {{ "buffer": 0, "byteOffset": {j_off}, "byteLength": {j_len} }},
    {{ "buffer": 0, "byteOffset": {w_off}, "byteLength": {w_len} }},
    {{ "buffer": 0, "byteOffset": {ibm_off}, "byteLength": {ibm_len} }},
    {{ "buffer": 0, "byteOffset": {t_off}, "byteLength": {t_len} }},
    {{ "buffer": 0, "byteOffset": {r_off}, "byteLength": {r_len} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-0.5, 0, 0], "max": [0.5, 2.0, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5121, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 4, "componentType": 5126, "count": 2, "type": "MAT4" }},
    {{ "bufferView": 5, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1] }},
    {{ "bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC4" }}
  ]
}}"#,
                sk_bin.len()
            ),
        )
        .unwrap();

        let cam = CameraDesc {
            position: [0.0, 6.5, 9.0],
            target: [0.0, 0.0, 0.0],
            fov_deg: 50.0,
            ..Default::default()
        };
        let mut ground = make_entity(
            EntityId::new(1, 1),
            "ground",
            [0.0, -0.25, 0.0],
            RenderPrimitive::Box,
            [0.75, 0.78, 0.72, 1.0],
            [16.0, 0.5, 16.0],
        );
        ground.cast_shadow = true;
        let mut pillar = make_entity(
            EntityId::new(2, 1),
            "pillar",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Mesh,
            [0.65, 0.55, 0.45, 1.0],
            [1.0, 1.0, 1.0],
        );
        pillar.mesh_path = Some("pillar.gltf".into());
        pillar.cast_shadow = true;
        pillar.double_sided = true;
        let mut caster = make_entity(
            EntityId::new(3, 1),
            "caster",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Mesh,
            [0.9, 0.3, 0.2, 1.0],
            [1.0, 1.0, 1.0],
        );
        caster.mesh_path = Some("caster.gltf".into());
        caster.cast_shadow = true;
        caster.animation = Some(AnimationState {
            clip: Some("swing".into()),
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.2,
            ..Default::default()
        });
        let snap = WorldSnapshot {
            scene_name: "shadow-invalidation".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.05, 0.07, 0.1, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                shadows: true,
                intensity: 2.0,
                direction: [-0.4, -1.0, -0.2],
                ..Default::default()
            },
            post_process: kardyn_core::PostProcessDesc {
                ssao_intensity: 0.0,
                contact_shadows: 0.0,
                bloom_intensity: 0.0,
                tonemap: true,
                ..Default::default()
            },
            point_lights: vec![],
            entities: vec![ground.clone(), pillar, caster],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: vec![],
            logs: vec![],
        };

        let mut cached = HeadlessRenderer::new().expect("cached renderer");
        let _ = cached
            .render_to_rgba(&snap, &cam, 160, 120, Some(&dir))
            .unwrap();
        let _ = cached
            .render_to_rgba(&snap, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert!(cached.core.shadow_static_tex.is_some());
        assert!(cached.core.shadow_static_signatures[0].is_some());
        assert!(!cached.core.shadow_dirty_rects[0].is_empty());

        // Single-asset invalidation must clear all cached static shadow signatures and dirty rects.
        assert!(cached.invalidate_asset(dir.join("pillar.gltf")));
        assert_eq!(cached.core.shadow_signatures, [None; 3]);
        assert_eq!(cached.core.shadow_static_signatures, [None; 3]);
        assert_eq!(cached.core.shadow_prev_rigid_signatures, [None; 3]);
        assert!(cached.core.shadow_dirty_rects.iter().all(Vec::is_empty));

        write_pillar(&dir, 2.0);
        let after_reload = cached
            .render_to_rgba(&snap, &cam, 160, 120, Some(&dir))
            .unwrap();
        let mut fresh = HeadlessRenderer::new().expect("fresh renderer");
        let ref_px = fresh
            .render_to_rgba(&snap, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert_eq!(
            after_reload, ref_px,
            "reloaded rigid shadow caster must not reuse stale static shadow cache"
        );

        // Rebake static cache, then verify full asset invalidation drops the lazy static shadow texture.
        let _ = cached
            .render_to_rgba(&snap, &cam, 160, 120, Some(&dir))
            .unwrap();
        assert!(cached.core.shadow_static_signatures[0].is_some());
        cached.invalidate_all_assets();
        assert_eq!(cached.core.shadow_signatures, [None; 3]);
        assert_eq!(cached.core.shadow_static_signatures, [None; 3]);
        assert_eq!(cached.core.shadow_prev_rigid_signatures, [None; 3]);
        assert!(cached.core.shadow_dirty_rects.iter().all(Vec::is_empty));
        assert!(cached.core.shadow_static_tex.is_none());

        // Toggling double_sided on the sole rigid shadow caster changes its shadow pipeline
        // culling state without changing mesh_key, stamp, count, or transform, and must
        // invalidate the cached rigid shadow signature.
        let mut ground_no_shadow = ground;
        ground_no_shadow.cast_shadow = false;
        let mut bx = make_entity(
            EntityId::new(4, 1),
            "box",
            [0.0, 1.0, 0.0],
            RenderPrimitive::Box,
            [0.7, 0.4, 0.3, 1.0],
            [0.8, 1.0, 0.8],
        );
        bx.cast_shadow = true;
        bx.double_sided = false;
        let mut rigid_snap = WorldSnapshot {
            entities: vec![ground_no_shadow, bx],
            ..snap
        };
        let _ = cached
            .render_to_rgba(&rigid_snap, &cam, 160, 120, None)
            .unwrap();
        let sig_single = cached.core.shadow_signatures[0].expect("single-sided shadow signature");
        rigid_snap.entities[1].double_sided = true;
        let _ = cached
            .render_to_rgba(&rigid_snap, &cam, 160, 120, None)
            .unwrap();
        assert_ne!(
            cached.core.shadow_signatures[0],
            Some(sig_single),
            "changing double_sided must invalidate cached rigid shadow signature"
        );
        assert!(cached.instance_stats().draws[1] > 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn negative_skin_weights_render_and_cast_shadows_under_depth_prepass() {
        let dir = std::env::temp_dir().join(format!(
            "kardyn_render_neg_skin_weights_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut bin = Vec::new();
        let push_f32s = |bin: &mut Vec<u8>, data: &[f32]| -> (usize, usize) {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let off = bin.len();
            for &f in data {
                bin.extend_from_slice(&f.to_le_bytes());
            }
            (off, bin.len() - off)
        };
        // Rest triangle sits on the left half (x in [-1.5, -0.5]). With weights [1.5, -0.5]
        // and joint 1 translating by -6 on X, 1.5*p - 0.5*(p - 6) = p + 3 shifts it cleanly
        // into the right half (x in [+1.5, +2.5]). Dropping negative weights leaves it on the left.
        let (pos_off, pos_len) =
            push_f32s(&mut bin, &[-1.5, 0.2, 0.0, -0.5, 0.2, 0.0, -1.0, 1.8, 0.0]);
        let (nrm_off, nrm_len) =
            push_f32s(&mut bin, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let j_off = bin.len();
        bin.extend_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0]);
        let j_len = bin.len() - j_off;
        let (w_off, w_len) = push_f32s(
            &mut bin,
            &[
                1.5, -0.5, 0.0, 0.0, 1.5, -0.5, 0.0, 0.0, 1.5, -0.5, 0.0, 0.0,
            ],
        );
        let ibms: Vec<f32> = [Mat4::IDENTITY, Mat4::IDENTITY]
            .iter()
            .flat_map(|m| m.to_cols_array())
            .collect();
        let (ibm_off, ibm_len) = push_f32s(&mut bin, &ibms);
        let (t_off, t_len) = push_f32s(&mut bin, &[0.0, 1.0]);
        let (tr_off, tr_len) = push_f32s(&mut bin, &[-6.0, 0.0, 0.0, -6.0, 0.0, 0.0]);
        std::fs::write(dir.join("neg_skin.bin"), &bin).unwrap();
        let gltf_path = dir.join("neg_skin.gltf");
        std::fs::write(
            &gltf_path,
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0, 1] }}],
  "nodes": [
    {{ "mesh": 0, "skin": 0 }},
    {{ "translation": [0, 0, 0], "children": [2] }},
    {{ "name": "shift_joint", "translation": [-6, 0, 0] }}
  ],
  "skins": [{{ "joints": [1, 2], "inverseBindMatrices": 4 }}],
  "animations": [{{
    "name": "shift",
    "channels": [{{ "sampler": 0, "target": {{ "node": 2, "path": "translation" }} }}],
    "samplers": [{{ "input": 5, "interpolation": "LINEAR", "output": 6 }}]
  }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "neg_skin.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nrm_off}, "byteLength": {nrm_len} }},
    {{ "buffer": 0, "byteOffset": {j_off}, "byteLength": {j_len} }},
    {{ "buffer": 0, "byteOffset": {w_off}, "byteLength": {w_len} }},
    {{ "buffer": 0, "byteOffset": {ibm_off}, "byteLength": {ibm_len} }},
    {{ "buffer": 0, "byteOffset": {t_off}, "byteLength": {t_len} }},
    {{ "buffer": 0, "byteOffset": {tr_off}, "byteLength": {tr_len} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-1.5, 0.2, 0], "max": [-0.5, 1.8, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5121, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 4, "componentType": 5126, "count": 2, "type": "MAT4" }},
    {{ "bufferView": 5, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1] }},
    {{ "bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC3" }}
  ]
}}"#,
                bin.len()
            ),
        )
        .unwrap();

        let mut cache = AssetCache::new();
        let (_, loaded) = cache.load_gltf(&gltf_path).expect("load neg_skin.gltf");
        assert!(
            loaded.skinned_joint_bounds[0].is_none(),
            "negative weights must disable convex-hull joint bounds"
        );

        let cam = CameraDesc {
            position: [0.0, 1.5, 6.0],
            target: [0.0, 1.0, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_deg: 50.0,
            ..Default::default()
        };
        let mut ent = make_entity(
            EntityId::new(1, 1),
            "neg_skin",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Mesh,
            [1.0, 0.1, 0.1, 1.0],
            [1.0, 1.0, 1.0],
        );
        ent.mesh_path = Some("neg_skin.gltf".into());
        ent.cast_shadow = true;
        ent.double_sided = true;
        ent.animation = Some(AnimationState {
            clip: Some("shift".into()),
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.5,
            ..Default::default()
        });
        let mut snap = WorldSnapshot {
            scene_name: "neg-skin-weights".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.5,
            background: [0.0, 0.0, 0.0, 1.0],
            camera: cam.clone(),
            lighting: LightingDesc {
                shadows: true,
                intensity: 2.0,
                direction: [0.0, 0.5, 1.0],
                ..Default::default()
            },
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![ent],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: vec![],
            logs: vec![],
        };

        let mut renderer = HeadlessRenderer::new().expect("headless renderer");
        for tonemap in [true, false] {
            snap.post_process.tonemap = tonemap;
            let px = renderer
                .render_to_rgba(&snap, &cam, 160, 120, Some(&dir))
                .unwrap();
            let mut left_red = 0usize;
            let mut right_red = 0usize;
            for y in 0..120usize {
                for x in 0..160usize {
                    let i = (y * 160 + x) * 4;
                    if px[i] > px[i + 1].saturating_add(40) && px[i] > px[i + 2].saturating_add(40)
                    {
                        if x < 80 {
                            left_red += 1;
                        } else {
                            right_red += 1;
                        }
                    }
                }
            }
            assert_eq!(
                left_red, 0,
                "negative skin weight should move triangle out of left half (tonemap={tonemap})"
            );
            assert!(
                right_red > 100,
                "negative skin weight should render visibly in right half under depth prepass (tonemap={tonemap}, right_red={right_red})"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
