//! Procedural geometry builders for 2D and 3D primitives and mesh batching.

use crate::assets::{MeshSection, normal_matrix_from_mat4};
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Quat, Vec3};
use kardyn_core::AlphaMode;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub material: [f32; 2], // [metallic, roughness]
    pub tangent: [f32; 4],  // [tx, ty, tz, handedness]
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SkinnedVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub material: [f32; 2],
    pub tangent: [f32; 4],
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

/// Canonical material key for batching draw calls with identical PBR bindings and alpha state.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MaterialKey {
    pub albedo_key: Option<String>,
    pub normal_key: Option<String>,
    pub mr_key: Option<String>,
    pub emissive_key: Option<String>,
    pub camera_space: bool,
    pub normal_scale_bits: u32,
    pub emissive_bits: [u32; 3],
    pub metallic_bits: u32,
    pub roughness_bits: u32,
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff_bits: u32,
    pub double_sided: bool,
}

impl Default for MaterialKey {
    fn default() -> Self {
        Self::new(None, None, None, 0.0, [0.0; 3])
    }
}

impl MaterialKey {
    pub fn new(
        albedo_key: Option<String>,
        normal_key: Option<String>,
        mr_key: Option<String>,
        normal_scale: f32,
        emissive: [f32; 3],
    ) -> Self {
        Self::with_alpha(
            albedo_key,
            normal_key,
            mr_key,
            normal_scale,
            emissive,
            AlphaMode::Opaque,
            0.5,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_alpha(
        albedo_key: Option<String>,
        normal_key: Option<String>,
        mr_key: Option<String>,
        normal_scale: f32,
        emissive: [f32; 3],
        alpha_mode: AlphaMode,
        alpha_cutoff: f32,
        double_sided: bool,
    ) -> Self {
        let norm_bits = |v: f32| -> u32 {
            if v == 0.0 {
                0.0f32.to_bits()
            } else {
                v.to_bits()
            }
        };
        Self {
            albedo_key,
            normal_key,
            mr_key,
            emissive_key: None,
            camera_space: false,
            normal_scale_bits: norm_bits(normal_scale),
            emissive_bits: [
                norm_bits(emissive[0]),
                norm_bits(emissive[1]),
                norm_bits(emissive[2]),
            ],
            metallic_bits: 1.0f32.to_bits(),
            roughness_bits: 1.0f32.to_bits(),
            alpha_mode,
            alpha_cutoff_bits: norm_bits(alpha_cutoff.clamp(0.0, 1.0)),
            double_sided,
        }
    }

    pub fn set_pbr_factors(&mut self, metallic: f32, roughness: f32) {
        let norm_bits = |v: f32| {
            if v == 0.0 {
                0.0f32.to_bits()
            } else {
                v.to_bits()
            }
        };
        self.metallic_bits = norm_bits(metallic);
        self.roughness_bits = norm_bits(roughness);
    }

    pub fn metallic_factor(&self) -> f32 {
        f32::from_bits(self.metallic_bits)
    }

    pub fn roughness_factor(&self) -> f32 {
        f32::from_bits(self.roughness_bits)
    }

    pub fn normal_scale(&self) -> f32 {
        f32::from_bits(self.normal_scale_bits)
    }

    pub fn emissive(&self) -> [f32; 3] {
        [
            f32::from_bits(self.emissive_bits[0]),
            f32::from_bits(self.emissive_bits[1]),
            f32::from_bits(self.emissive_bits[2]),
        ]
    }

    pub fn alpha_cutoff(&self) -> f32 {
        f32::from_bits(self.alpha_cutoff_bits)
    }
}

#[derive(Debug, Default)]
pub struct MeshBatch {
    pub material_key: MaterialKey,
    pub cast_shadow: bool,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

pub(crate) fn fallback_tangent(n: Vec3) -> Vec3 {
    let ref_axis = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    ref_axis.cross(n).normalize_or(Vec3::X)
}

impl MeshBatch {
    pub fn new(material_key: MaterialKey, cast_shadow: bool) -> Self {
        Self {
            material_key,
            cast_shadow,
            vertices: Vec::new(),
            indices: Vec::new(),
        }
    }

    pub fn push_tri(&mut self, a: Vertex, b: Vertex, c: Vertex) {
        let base = self.vertices.len() as u32;
        self.vertices.push(a);
        self.vertices.push(b);
        self.vertices.push(c);
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    pub fn push_quad(&mut self, v0: Vertex, v1: Vertex, v2: Vertex, v3: Vertex) {
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(&[v0, v1, v2, v3]);
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    pub fn append_mesh_section(
        &mut self,
        section: &MeshSection,
        pos: Vec3,
        rot: Quat,
        scale: Vec3,
        tint: [f32; 4],
    ) {
        let model = Mat4::from_scale_rotation_translation(scale, rot, pos);
        self.append_mesh_section_mat4(section, model, tint);
    }

    pub fn append_mesh_section_mat4(&mut self, section: &MeshSection, model: Mat4, tint: [f32; 4]) {
        let linear = Mat3::from_mat4(model);
        let normal_mat = normal_matrix_from_mat4(model);
        let flip_winding = model.determinant() < 0.0;
        let base = self.vertices.len() as u32;
        for v in &section.vertices {
            let p = model.transform_point3(Vec3::from_array(v.position));
            let n = (normal_mat * Vec3::from_array(v.normal)).normalize_or(Vec3::Y);
            let t_raw = linear * Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]);
            let t_ortho = t_raw - n * n.dot(t_raw);
            let t = if t_ortho.length_squared() > 1e-8 {
                t_ortho.normalize()
            } else {
                fallback_tangent(n)
            };
            let sign = if v.tangent[3] < 0.0 { -1.0 } else { 1.0 };
            let handedness = if flip_winding { -sign } else { sign };
            self.vertices.push(Vertex {
                position: p.to_array(),
                normal: n.to_array(),
                uv: v.uv,
                color: [
                    v.color[0] * tint[0],
                    v.color[1] * tint[1],
                    v.color[2] * tint[2],
                    v.color[3] * tint[3],
                ],
                material: v.material,
                tangent: [t.x, t.y, t.z, handedness],
            });
        }
        for tri in section.indices.as_chunks::<3>().0 {
            if flip_winding {
                self.indices
                    .extend_from_slice(&[base + tri[0], base + tri[2], base + tri[1]]);
            } else {
                self.indices
                    .extend_from_slice(&[base + tri[0], base + tri[1], base + tri[2]]);
            }
        }
    }

    pub fn append_box_3d(
        &mut self,
        pos: Vec3,
        rot: Quat,
        half_extents: Vec3,
        color: [f32; 4],
        material: [f32; 2],
    ) {
        let model = Mat4::from_rotation_translation(rot, pos);
        let hx = half_extents.x;
        let hy = half_extents.y;
        let hz = half_extents.z;

        let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        // Each tuple: (corners, local_normal, local_tangent along +u; cross(N, T) aligns with +Y image up).
        let faces: [([Vec3; 4], Vec3, Vec3); 6] = [
            (
                [
                    Vec3::new(-hx, -hy, hz),
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(hx, hy, hz),
                    Vec3::new(-hx, hy, hz),
                ],
                Vec3::Z,
                Vec3::X,
            ),
            (
                [
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(-hx, hy, -hz),
                    Vec3::new(hx, hy, -hz),
                ],
                Vec3::NEG_Z,
                Vec3::NEG_X,
            ),
            (
                [
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(hx, hy, -hz),
                    Vec3::new(hx, hy, hz),
                ],
                Vec3::X,
                Vec3::NEG_Z,
            ),
            (
                [
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(-hx, -hy, hz),
                    Vec3::new(-hx, hy, hz),
                    Vec3::new(-hx, hy, -hz),
                ],
                Vec3::NEG_X,
                Vec3::Z,
            ),
            (
                [
                    Vec3::new(-hx, hy, hz),
                    Vec3::new(hx, hy, hz),
                    Vec3::new(hx, hy, -hz),
                    Vec3::new(-hx, hy, -hz),
                ],
                Vec3::Y,
                Vec3::X,
            ),
            (
                [
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(-hx, -hy, hz),
                ],
                Vec3::NEG_Y,
                Vec3::X,
            ),
        ];

        for (corners, local_n, local_t) in faces {
            let n = (rot * local_n).normalize_or(Vec3::Y);
            let t = (rot * local_t).normalize_or(Vec3::X);
            let tangent = [t.x, t.y, t.z, 1.0];
            let vs: [Vertex; 4] = std::array::from_fn(|i| {
                let p = model.transform_point3(corners[i]);
                Vertex {
                    position: p.to_array(),
                    normal: n.to_array(),
                    uv: uvs[i],
                    color,
                    material,
                    tangent,
                }
            });
            self.push_quad(vs[0], vs[1], vs[2], vs[3]);
        }
    }

    pub fn append_sphere_3d(
        &mut self,
        pos: Vec3,
        rot: Quat,
        radii: Vec3,
        color: [f32; 4],
        material: [f32; 2],
        segments: (u32, u32),
    ) {
        let rx = radii.x.abs().max(0.01);
        let ry = radii.y.abs().max(0.01);
        let rz = radii.z.abs().max(0.01);
        let (stacks, slices) = segments;
        let base = self.vertices.len() as u32;
        for i in 0..=stacks {
            let v = i as f32 / stacks as f32;
            let phi = v * std::f32::consts::PI;
            let sin_phi = phi.sin();
            let cos_phi = phi.cos();

            for j in 0..=slices {
                let u = j as f32 / slices as f32;
                let theta = u * std::f32::consts::TAU;
                let unit = Vec3::new(sin_phi * theta.cos(), cos_phi, sin_phi * theta.sin());
                let local_p = Vec3::new(unit.x * rx, unit.y * ry, unit.z * rz);
                let local_n =
                    Vec3::new(unit.x / rx, unit.y / ry, unit.z / rz).normalize_or(Vec3::Y);
                let local_t =
                    Vec3::new(-theta.sin() * rx, 0.0, theta.cos() * rz).normalize_or(Vec3::X);
                let world_n = (rot * local_n).normalize_or(Vec3::Y);
                let world_t = (rot * local_t).normalize_or(Vec3::X);
                let world_p = pos + rot * local_p;
                self.vertices.push(Vertex {
                    position: world_p.to_array(),
                    normal: world_n.to_array(),
                    uv: [u, v],
                    color,
                    material,
                    tangent: [world_t.x, world_t.y, world_t.z, -1.0],
                });
            }
        }

        let stride = slices + 1;
        for i in 0..stacks {
            for j in 0..slices {
                let a = base + i * stride + j;
                let b = base + (i + 1) * stride + j;
                let c = base + (i + 1) * stride + (j + 1);
                let d = base + i * stride + (j + 1);
                self.indices.extend_from_slice(&[a, b, c, a, c, d]);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_capsule_2d(
        &mut self,
        pos: Vec3,
        rot: Quat,
        radius: f32,
        half_height: f32,
        color: [f32; 4],
        segments: u32,
        z: f32,
    ) {
        let r = radius.abs().max(0.02);
        let hh = half_height.abs().max(0.01);
        self.append_rect_2d(pos, rot, [r, hh], color, [0.0, 0.0, 1.0, 1.0], z);
        let top = pos + rot * Vec3::new(0.0, hh, 0.0);
        let bot = pos + rot * Vec3::new(0.0, -hh, 0.0);
        self.append_circle_2d(top, rot, r, color, segments, z);
        self.append_circle_2d(bot, rot, r, color, segments, z);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_capsule_3d(
        &mut self,
        pos: Vec3,
        rot: Quat,
        radius: f32,
        half_height: f32,
        color: [f32; 4],
        material: [f32; 2],
        segments: (u32, u32),
    ) {
        let r = radius.abs().max(0.02);
        let hh = half_height.abs().max(0.01);
        let (hemi_stacks, slices) = (segments.0.max(4) / 2, segments.1.max(12));
        let total_rings = hemi_stacks * 2 + 1;
        let base = self.vertices.len() as u32;

        for ring in 0..=total_rings {
            let (y_offset, phi) = if ring <= hemi_stacks {
                let frac = ring as f32 / hemi_stacks as f32;
                (hh, frac * std::f32::consts::FRAC_PI_2)
            } else {
                let frac = (ring - hemi_stacks - 1) as f32 / hemi_stacks as f32;
                (
                    -hh,
                    std::f32::consts::FRAC_PI_2 + frac * std::f32::consts::FRAC_PI_2,
                )
            };
            let v = ring as f32 / total_rings as f32;
            let sin_phi = phi.sin();
            let cos_phi = phi.cos();

            for j in 0..=slices {
                let u = j as f32 / slices as f32;
                let theta = u * std::f32::consts::TAU;
                let local_n = Vec3::new(sin_phi * theta.cos(), cos_phi, sin_phi * theta.sin());
                let local_p = Vec3::new(local_n.x * r, y_offset + local_n.y * r, local_n.z * r);
                let local_t = Vec3::new(-theta.sin(), 0.0, theta.cos());
                let world_n = (rot * local_n).normalize_or(Vec3::Y);
                let world_t = (rot * local_t).normalize_or(Vec3::X);
                let world_p = pos + rot * local_p;
                self.vertices.push(Vertex {
                    position: world_p.to_array(),
                    normal: world_n.to_array(),
                    uv: [u, v],
                    color,
                    material,
                    tangent: [world_t.x, world_t.y, world_t.z, -1.0],
                });
            }
        }

        let stride = slices + 1;
        for i in 0..total_rings {
            for j in 0..slices {
                let a = base + i * stride + j;
                let b = base + (i + 1) * stride + j;
                let c = base + (i + 1) * stride + (j + 1);
                let d = base + i * stride + (j + 1);
                self.indices.extend_from_slice(&[a, b, c, a, c, d]);
            }
        }
    }

    pub fn append_plane_3d(
        &mut self,
        pos: Vec3,
        half_extent: f32,
        base_color: [f32; 4],
        material: [f32; 2],
    ) {
        let vis_extent = half_extent.min(18.0);
        let tiles = 16i32;
        let tile_size = (vis_extent * 2.0) / tiles as f32;
        let n = [0.0, 1.0, 0.0];
        let tangent = [1.0, 0.0, 0.0, 1.0];
        for ix in 0..tiles {
            for iz in 0..tiles {
                let x0 = pos.x - vis_extent + ix as f32 * tile_size;
                let x1 = x0 + tile_size;
                let z0 = pos.z - vis_extent + iz as f32 * tile_size;
                let z1 = z0 + tile_size;
                let shade = if (ix + iz) % 2 == 0 { 1.0 } else { 0.84 };
                let color = [
                    base_color[0] * shade,
                    base_color[1] * shade,
                    base_color[2] * shade,
                    base_color[3],
                ];
                let y = pos.y;
                self.push_quad(
                    Vertex {
                        position: [x0, y, z1],
                        normal: n,
                        uv: [0.0, 1.0],
                        color,
                        material,
                        tangent,
                    },
                    Vertex {
                        position: [x1, y, z1],
                        normal: n,
                        uv: [1.0, 1.0],
                        color,
                        material,
                        tangent,
                    },
                    Vertex {
                        position: [x1, y, z0],
                        normal: n,
                        uv: [1.0, 0.0],
                        color,
                        material,
                        tangent,
                    },
                    Vertex {
                        position: [x0, y, z0],
                        normal: n,
                        uv: [0.0, 0.0],
                        color,
                        material,
                        tangent,
                    },
                );
            }
        }
    }

    pub fn append_rect_2d(
        &mut self,
        pos: Vec3,
        rot: Quat,
        half_extents: [f32; 2],
        color: [f32; 4],
        uv_rect: [f32; 4],
        z: f32,
    ) {
        let [half_w, half_h] = half_extents;
        let model = Mat4::from_rotation_translation(rot, Vec3::new(pos.x, pos.y, z));
        let n = [0.0, 0.0, 1.0];
        let material = [0.0, 1.0];
        let tangent = [1.0, 0.0, 0.0, 1.0];
        let corners = [
            Vec3::new(-half_w, -half_h, 0.0),
            Vec3::new(half_w, -half_h, 0.0),
            Vec3::new(half_w, half_h, 0.0),
            Vec3::new(-half_w, half_h, 0.0),
        ];
        let [u0, v0, u1, v1] = uv_rect;
        let uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
        let vs: [Vertex; 4] = std::array::from_fn(|i| Vertex {
            position: model.transform_point3(corners[i]).to_array(),
            normal: n,
            uv: uvs[i],
            color,
            material,
            tangent,
        });
        self.push_quad(vs[0], vs[1], vs[2], vs[3]);
    }

    pub fn append_circle_2d(
        &mut self,
        pos: Vec3,
        rot: Quat,
        radius: f32,
        color: [f32; 4],
        segments: u32,
        z: f32,
    ) {
        let model = Mat4::from_rotation_translation(rot, Vec3::new(pos.x, pos.y, z));
        let n = [0.0, 0.0, 1.0];
        let material = [0.0, 1.0];
        let tangent = [1.0, 0.0, 0.0, 1.0];
        let center = Vertex {
            position: model.transform_point3(Vec3::ZERO).to_array(),
            normal: n,
            uv: [0.5, 0.5],
            color,
            material,
            tangent,
        };
        for i in 0..segments {
            let a0 = (i as f32 / segments as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32 / segments as f32) * std::f32::consts::TAU;
            let p0 = model.transform_point3(Vec3::new(a0.cos() * radius, a0.sin() * radius, 0.0));
            let p1 = model.transform_point3(Vec3::new(a1.cos() * radius, a1.sin() * radius, 0.0));
            self.push_tri(
                center,
                Vertex {
                    position: p0.to_array(),
                    normal: n,
                    uv: [0.5 + 0.5 * a0.cos(), 0.5 - 0.5 * a0.sin()],
                    color,
                    material,
                    tangent,
                },
                Vertex {
                    position: p1.to_array(),
                    normal: n,
                    uv: [0.5 + 0.5 * a1.cos(), 0.5 - 0.5 * a1.sin()],
                    color,
                    material,
                    tangent,
                },
            );
        }

        let marker_color = [
            (color[0] * 0.45).min(1.0),
            (color[1] * 0.45).min(1.0),
            (color[2] * 0.45).min(1.0),
            color[3],
        ];
        let strip_h = (radius * 0.14).max(0.03);
        let strip_corners = [
            Vec3::new(0.0, -strip_h, 0.0005),
            Vec3::new(radius * 0.88, -strip_h, 0.0005),
            Vec3::new(radius * 0.88, strip_h, 0.0005),
            Vec3::new(0.0, strip_h, 0.0005),
        ];
        let vs = strip_corners.map(|c| Vertex {
            position: model.transform_point3(c).to_array(),
            normal: n,
            uv: [0.5, 0.5],
            color: marker_color,
            material,
            tangent,
        });
        self.push_quad(vs[0], vs[1], vs[2], vs[3]);
    }

    pub fn append_plane_2d(&mut self, pos: Vec3, half_extent: f32, color: [f32; 4], z: f32) {
        let thickness = 0.6;
        self.append_rect_2d(
            Vec3::new(pos.x, pos.y - thickness * 0.5, 0.0),
            Quat::IDENTITY,
            [half_extent, thickness * 0.5],
            color,
            [0.0, 0.0, 1.0, 1.0],
            z,
        );
        let top_color = [
            (color[0] + 0.18).min(1.0),
            (color[1] + 0.18).min(1.0),
            (color[2] + 0.18).min(1.0),
            color[3],
        ];
        self.append_rect_2d(
            Vec3::new(pos.x, pos.y - 0.03, 0.0),
            Quat::IDENTITY,
            [half_extent, 0.03],
            top_color,
            [0.0, 0.0, 1.0, 1.0],
            z + 0.005,
        );
    }

    /// Append an unlit ribbon quad with independent endpoint colors and widths.
    pub fn append_ribbon(&mut self, segment: &kardyn_core::TrailSegment, view: Vec3) {
        let a = Vec3::from_array(segment.start);
        let b = Vec3::from_array(segment.end);
        let tangent = (b - a).normalize_or(Vec3::Y);
        let side = tangent.cross(view).normalize_or(Vec3::X);
        let corners = [
            a - side * segment.widths[0] * 0.5,
            a + side * segment.widths[0] * 0.5,
            b + side * segment.widths[1] * 0.5,
            b - side * segment.widths[1] * 0.5,
        ];
        let vertices: [Vertex; 4] = std::array::from_fn(|i| Vertex {
            position: corners[i].to_array(),
            normal: (-view).to_array(),
            uv: [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]][i],
            color: segment.colors[usize::from(i >= 2)],
            material: [-1.0, 0.0],
            tangent: [side.x, side.y, side.z, 1.0],
        });
        self.push_quad(vertices[0], vertices[1], vertices[2], vertices[3]);
    }

    /// Emit a camera-facing self-lit 3D glowing particle billboard (`material.y == 0.0`).
    pub fn append_billboard_3d(
        &mut self,
        pos: Vec3,
        cam_right: Vec3,
        cam_up: Vec3,
        half_size: f32,
        color: [f32; 4],
    ) {
        let r = cam_right * half_size;
        let u = cam_up * half_size;
        let n = cam_right.cross(cam_up).normalize_or(Vec3::Z).to_array();
        let tangent = [cam_right.x, cam_right.y, cam_right.z, 1.0];
        let material = [0.0, 0.0];
        let corners = [pos - r - u, pos + r - u, pos + r + u, pos - r + u];
        let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        let vs: [Vertex; 4] = std::array::from_fn(|i| Vertex {
            position: corners[i].to_array(),
            normal: n,
            uv: uvs[i],
            color,
            material,
            tangent,
        });
        self.push_quad(vs[0], vs[1], vs[2], vs[3]);
    }
}

/// Build a canonical unit 3D box section (half-extents `[1, 1, 1]`, white tint, unit PBR factors)
/// suitable for GPU instancing across arbitrary per-instance transforms, tints, and materials.
pub fn build_unit_box_section() -> MeshSection {
    let mut batch = MeshBatch::new(MaterialKey::default(), true);
    batch.append_box_3d(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, [1.0; 4], [1.0, 1.0]);
    MeshSection {
        vertices: batch.vertices,
        indices: batch.indices,
        embedded_texture: None,
        embedded_normal_texture: None,
        embedded_mr_texture: None,
        embedded_emissive_texture: None,
        normal_scale: 1.0,
        emissive_factor: [0.0; 3],
        alpha_mode: AlphaMode::Opaque,
        alpha_cutoff: 0.5,
        double_sided: false,
    }
}

/// Build a canonical unit 3D sphere section (radii `[1, 1, 1]`, 24x36 segments, white tint, unit PBR
/// factors) matching `MeshBatch::append_sphere_3d` for GPU instancing.
pub fn build_unit_sphere_section() -> MeshSection {
    let mut batch = MeshBatch::new(MaterialKey::default(), true);
    batch.append_sphere_3d(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::ONE,
        [1.0; 4],
        [1.0, 1.0],
        (24, 36),
    );
    // `append_sphere_3d` winds triangles clockwise from outside (historically rendered un-culled);
    // flip to outward CCW so instanced opaque spheres can use back-face culling and Early-Z.
    for tri in batch.indices.as_chunks_mut::<3>().0 {
        tri.swap(1, 2);
    }
    MeshSection {
        vertices: batch.vertices,
        indices: batch.indices,
        embedded_texture: None,
        embedded_normal_texture: None,
        embedded_mr_texture: None,
        embedded_emissive_texture: None,
        normal_scale: 1.0,
        emissive_factor: [0.0; 3],
        alpha_mode: AlphaMode::Opaque,
        alpha_cutoff: 0.5,
        double_sided: false,
    }
}

/// Build a smooth terrain surface with one UV tile per grid cell.
pub fn build_heightfield_mesh(
    shape: &kardyn_core::ColliderShape,
    color: [f32; 4],
    material: [f32; 2],
) -> Option<MeshSection> {
    let (positions, triangles) = shape.heightfield_geometry()?;
    let kardyn_core::ColliderShape::Heightfield { rows, cols, .. } = shape else {
        return None;
    };
    let point = |r: u32, c: u32| Vec3::from_array(positions[(r * cols + c) as usize]);
    let mut vertices = Vec::with_capacity(positions.len());
    for r in 0..*rows {
        for c in 0..*cols {
            let dx = point(r, (c + 1).min(cols - 1)) - point(r, c.saturating_sub(1));
            let dz = point((r + 1).min(rows - 1), c) - point(r.saturating_sub(1), c);
            let normal = dz.cross(dx).normalize_or(Vec3::Y);
            let tangent = dx.normalize_or(Vec3::X);
            vertices.push(Vertex {
                position: point(r, c).to_array(),
                normal: normal.to_array(),
                uv: [c as f32, r as f32],
                color,
                material,
                tangent: [tangent.x, tangent.y, tangent.z, -1.0],
            });
        }
    }
    Some(MeshSection {
        vertices,
        indices: triangles.into_iter().flatten().collect(),
        embedded_texture: None,
        embedded_normal_texture: None,
        embedded_mr_texture: None,
        embedded_emissive_texture: None,
        normal_scale: 1.0,
        emissive_factor: [0.0; 3],
        alpha_mode: AlphaMode::Opaque,
        alpha_cutoff: 0.5,
        double_sided: false,
    })
}
