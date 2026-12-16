//! Headless offscreen `wgpu` renderer producing PNG captures of 2D and 3D scenes.

pub mod mesh;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};
use kardyn_core::{CameraDesc, PhysicsMode, RenderPrimitive, WorldSnapshot};
use mesh::{MeshBatch, Vertex};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use thiserror::Error;
use wgpu::util::DeviceExt;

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
    #[error("invalid render dimensions {0}x{1}")]
    InvalidDimensions(u32, u32),
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    light_dir: [f32; 4],
    mode_flags: [f32; 4],
}

/// Headless offscreen `wgpu` renderer.
pub struct HeadlessRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
}

impl HeadlessRenderer {
    pub fn new() -> Result<Self, RenderError> {
        pollster::block_on(Self::new_async())
    }

    async fn new_async() -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let adapter = match instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await
        {
            Ok(a) => a,
            Err(_) => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: true,
                    ..Default::default()
                })
                .await
                .map_err(|e| RenderError::NoAdapter(e.to_string()))?,
        };

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("kardyn-headless-device"),
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::Device(e.to_string()))?;

        let color_format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let depth_format = wgpu::TextureFormat::Depth32Float;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kardyn-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-uniform-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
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
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("kardyn-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(vertex_layout)],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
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
        });

        Ok(Self {
            device,
            queue,
            pipeline,
            bind_group_layout,
            color_format,
            depth_format,
        })
    }

    /// Render a [`WorldSnapshot`] offscreen to tight RGBA8 pixels (`width * height * 4`).
    pub fn render_to_rgba(
        &self,
        snapshot: &WorldSnapshot,
        camera: &CameraDesc,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, RenderError> {
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(RenderError::InvalidDimensions(width, height));
        }

        let aspect = width as f32 / height as f32;
        let view_proj = build_view_proj(snapshot.mode, camera, aspect);
        let is_3d = matches!(snapshot.mode, PhysicsMode::Mode3D);

        let batch = build_scene_mesh(snapshot);

        let uniforms = Uniforms {
            view_proj: view_proj.to_cols_array_2d(),
            light_dir: [0.45, 0.85, 0.55, 0.0],
            mode_flags: [if is_3d { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        };

        let uniform_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("kardyn-uniforms"),
                contents: bytemuck::bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kardyn-uniform-bg"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let color_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-color-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.color_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let depth_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-depth-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let vertex_buf = if !batch.vertices.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("kardyn-vb"),
                        contents: bytemuck::cast_slice(&batch.vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        } else {
            None
        };
        let index_buf = if !batch.indices.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("kardyn-ib"),
                        contents: bytemuck::cast_slice(&batch.indices),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
            )
        } else {
            None
        };

        let bytes_per_pixel = 4u32;
        let unpadded_bytes_per_row = width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;

        let staging_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-readback"),
            size: (padded_bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("kardyn-encoder"),
            });

        {
            let bg = snapshot.background;
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kardyn-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg[0] as f64,
                            g: bg[1] as f64,
                            b: bg[2] as f64,
                            a: bg[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let (Some(vb), Some(ib)) = (&vertex_buf, &index_buf) {
                rpass.set_pipeline(&self.pipeline);
                rpass.set_bind_group(0, &bind_group, &[]);
                rpass.set_vertex_buffer(0, vb.slice(..));
                rpass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..batch.indices.len() as u32, 0, 0..1);
            }
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &color_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging_buf,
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

        self.queue.submit(Some(encoder.finish()));

        let slice = staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        rx.recv()
            .map_err(|e| RenderError::Readback(e.to_string()))?
            .map_err(|e| RenderError::Readback(e.to_string()))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        let mut pixels = Vec::with_capacity((unpadded_bytes_per_row * height) as usize);
        for row in 0..height as usize {
            let start = row * padded_bytes_per_row as usize;
            let end = start + unpadded_bytes_per_row as usize;
            pixels.extend_from_slice(&mapped[start..end]);
        }
        drop(mapped);
        staging_buf.unmap();
        Ok(pixels)
    }

    /// Render a [`WorldSnapshot`] and save it to disk as an RGBA PNG.
    pub fn render_to_png(
        &self,
        snapshot: &WorldSnapshot,
        camera: &CameraDesc,
        width: u32,
        height: u32,
        out_path: impl AsRef<Path>,
    ) -> Result<(), RenderError> {
        let pixels = self.render_to_rgba(snapshot, camera, width, height)?;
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

fn build_view_proj(mode: PhysicsMode, cam: &CameraDesc, aspect: f32) -> Mat4 {
    match mode {
        PhysicsMode::Mode2D => {
            let half_h = cam.ortho_height * 0.5;
            let half_w = half_h * aspect;
            let cx = cam.target[0];
            let cy = cam.target[1];
            orthographic_rh(cx - half_w, cx + half_w, cy - half_h, cy + half_h, -10.0, 10.0)
        }
        PhysicsMode::Mode3D => {
            let eye = Vec3::from_array(cam.position);
            let target = Vec3::from_array(cam.target);
            let up = Vec3::from_array(cam.up).normalize_or(Vec3::Y);
            let view = look_at_rh(eye, target, up);
            let proj = perspective_rh(cam.fov_deg.to_radians(), aspect, 0.1, 200.0);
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
    let f = (target - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    Mat4::from_cols_array_2d(&[
        [s.x, u.x, -f.x, 0.0],
        [s.y, u.y, -f.y, 0.0],
        [s.z, u.z, -f.z, 0.0],
        [-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0],
    ])
}

fn perspective_rh(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let h = 1.0 / (fov_y_rad * 0.5).tan();
    let w = h / aspect;
    let r = far / (near - far);
    Mat4::from_cols_array_2d(&[
        [w, 0.0, 0.0, 0.0],
        [0.0, h, 0.0, 0.0],
        [0.0, 0.0, r, -1.0],
        [0.0, 0.0, r * near, 0.0],
    ])
}

fn build_scene_mesh(snapshot: &WorldSnapshot) -> MeshBatch {
    let mut batch = MeshBatch::default();

    for (idx, ent) in snapshot.entities.iter().enumerate() {
        let Some(prim) = ent.primitive else {
            continue;
        };
        let pos = Vec3::from_array(ent.position);
        let rot = Quat::from_array(ent.rotation).normalize();
        let size = Vec3::from_array(ent.render_size);
        let color = ent.color;

        match snapshot.mode {
            PhysicsMode::Mode2D => {
                // Slight Z stagger keeps overlapping 2D objects deterministic.
                let z = -2.0 + (idx as f32) * 0.05;
                match prim {
                    RenderPrimitive::Box => {
                        batch.append_rect_2d(pos, rot, size.x, size.y, color, z);
                    }
                    RenderPrimitive::Circle | RenderPrimitive::Sphere => {
                        batch.append_circle_2d(pos, rot, size.x.max(0.05), color, 40, z);
                    }
                    RenderPrimitive::Plane => {
                        batch.append_plane_2d(pos, size.x.max(10.0), color, -3.0);
                    }
                }
            }
            PhysicsMode::Mode3D => match prim {
                RenderPrimitive::Box => {
                    batch.append_box_3d(pos, rot, size, color);
                }
                RenderPrimitive::Sphere | RenderPrimitive::Circle => {
                    batch.append_sphere_3d(pos, rot, size.x.max(0.05), color, 20, 32);
                }
                RenderPrimitive::Plane => {
                    batch.append_plane_3d(pos, size.x.max(10.0), color);
                }
            },
        }
    }

    batch
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::{EntityId, EntitySnapshot};

    #[test]
    fn renders_2d_and_3d_snapshots_to_non_empty_pixels() {
        let renderer = HeadlessRenderer::new().expect("wgpu headless renderer");

        let snap_2d = WorldSnapshot {
            scene_name: "test-2d".into(),
            mode: PhysicsMode::Mode2D,
            tick: 10,
            elapsed_secs: 0.16,
            background: [0.05, 0.07, 0.12, 1.0],
            entities: vec![
                EntitySnapshot {
                    id: EntityId::new(0, 1),
                    name: "floor".into(),
                    position: [0.0, -2.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Plane),
                    color: [0.3, 0.35, 0.42, 1.0],
                    render_size: [15.0, 0.1, 0.1],
                },
                EntitySnapshot {
                    id: EntityId::new(1, 1),
                    name: "ball".into(),
                    position: [0.0, 1.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Circle),
                    color: [0.95, 0.4, 0.25, 1.0],
                    render_size: [0.8, 0.8, 0.8],
                },
            ],
            collisions: vec![],
            logs: vec![],
        };
        let px_2d = renderer
            .render_to_rgba(&snap_2d, &CameraDesc::default(), 256, 192)
            .unwrap();
        assert_eq!(px_2d.len(), 256 * 192 * 4);
        assert!(
            px_2d
                .chunks_exact(4)
                .any(|p| p[0] > 200 && p[0] > p[1].saturating_add(40)),
            "expected warm coral ball pixels in 2D render"
        );

        let snap_3d = WorldSnapshot {
            scene_name: "test-3d".into(),
            mode: PhysicsMode::Mode3D,
            tick: 10,
            elapsed_secs: 0.16,
            background: [0.08, 0.12, 0.18, 1.0],
            entities: vec![
                EntitySnapshot {
                    id: EntityId::new(0, 1),
                    name: "floor".into(),
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Plane),
                    color: [0.35, 0.38, 0.42, 1.0],
                    render_size: [12.0, 0.1, 12.0],
                },
                EntitySnapshot {
                    id: EntityId::new(1, 1),
                    name: "crate".into(),
                    position: [0.0, 1.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Box),
                    color: [0.9, 0.65, 0.2, 1.0],
                    render_size: [0.8, 0.8, 0.8],
                },
            ],
            collisions: vec![],
            logs: vec![],
        };
        let px_3d = renderer
            .render_to_rgba(&snap_3d, &CameraDesc::default(), 256, 192)
            .unwrap();
        assert_eq!(px_3d.len(), 256 * 192 * 4);
        assert!(px_3d.chunks_exact(4).any(|p| p[0] > 160 && p[1] > 100));
    }
}
