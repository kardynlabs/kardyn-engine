//! Headless and windowed `wgpu` renderer with directional PCF shadows, PBR shading,
//! 4x MSAA, textured 2D sprites/tilemaps, glTF 3D meshes, and persistent GPU buffers.

pub mod assets;
pub mod mesh;
pub mod window;

use assets::{AssetCache, RgbaImage};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};
use kardyn_core::{CameraDesc, PhysicsMode, RenderPrimitive, WorldSnapshot};
use mesh::{MeshBatch, Vertex};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use wgpu::util::DeviceExt;

pub use window::{WindowConfig, WindowHost, run_windowed};

const SHADOW_MAP_SIZE: u32 = 2048;
const MSAA_SAMPLES: u32 = 4;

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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MainUniforms {
    view_proj: [[f32; 4]; 4],
    light_view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    light_dir: [f32; 4],
    light_color: [f32; 4],
    mode_flags: [f32; 4],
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

/// Shared GPU pipeline, persistent uniform & vertex buffers, shadow map, MSAA targets,
/// and canonical-path texture cache used by headless captures and windowed rendering.
pub(crate) struct RenderCore {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_view: wgpu::TextureView,
    shadow_ubuf: wgpu::Buffer,
    shadow_bg: wgpu::BindGroup,
    main_pipeline: wgpu::RenderPipeline,
    main_ubuf: wgpu::Buffer,
    main_frame_bg: wgpu::BindGroup,
    material_bgl: wgpu::BindGroupLayout,
    albedo_sampler: wgpu::Sampler,
    white_material_bg: wgpu::BindGroup,
    gpu_textures: HashMap<String, (u64, wgpu::BindGroup)>,
    batch_pool: Vec<DynamicBatchBuffer>,
    assets: AssetCache,
    pub color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    msaa_color_view: Option<wgpu::TextureView>,
    msaa_depth_view: Option<wgpu::TextureView>,
    cached_size: (u32, u32),
}

impl RenderCore {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        color_format: wgpu::TextureFormat,
    ) -> Self {
        let depth_format = wgpu::TextureFormat::Depth32Float;

        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-shadow-map"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let shadow_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());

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
                        view_dimension: wgpu::TextureViewDimension::D2,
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

        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kardyn-shadow-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shadow.wgsl").into()),
        });

        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("kardyn-shadow-layout"),
                bind_group_layouts: &[Some(&shadow_bgl)],
                immediate_size: 0,
            });

        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("kardyn-shadow-pipeline"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_shadow"),
                buffers: &[Some(shadow_vertex_layout)],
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
        });

        let main_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kardyn-main-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let main_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-main-layout"),
            bind_group_layouts: &[Some(&main_frame_bgl), Some(&material_bgl)],
            immediate_size: 0,
        });

        let main_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("kardyn-main-pipeline"),
            layout: Some(&main_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &main_shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(vertex_layout)],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &main_shader,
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
            multisample: wgpu::MultisampleState {
                count: MSAA_SAMPLES,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        });

        let shadow_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-shadow-ubuf"),
            size: std::mem::size_of::<ShadowUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kardyn-shadow-bg"),
            layout: &shadow_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_ubuf.as_entire_binding(),
            }],
        });

        let main_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-main-ubuf"),
            size: std::mem::size_of::<MainUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let main_frame_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kardyn-main-frame-bg"),
            layout: &main_frame_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: main_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
            ],
        });

        let white_img = RgbaImage {
            width: 1,
            height: 1,
            pixels: vec![255, 255, 255, 255],
        };
        let white_material_bg = upload_texture_bg(
            &device,
            &queue,
            &material_bgl,
            &albedo_sampler,
            "kardyn-white-1x1",
            &white_img,
        );

        Self {
            device,
            queue,
            shadow_pipeline,
            shadow_view,
            shadow_ubuf,
            shadow_bg,
            main_pipeline,
            main_ubuf,
            main_frame_bg,
            material_bgl,
            albedo_sampler,
            white_material_bg,
            gpu_textures: HashMap::new(),
            batch_pool: Vec::new(),
            assets: AssetCache::new(),
            color_format,
            depth_format,
            msaa_color_view: None,
            msaa_depth_view: None,
            cached_size: (0, 0),
        }
    }

    fn ensure_msaa_targets(&mut self, width: u32, height: u32) {
        if self.cached_size == (width, height)
            && self.msaa_color_view.is_some()
            && self.msaa_depth_view.is_some()
        {
            return;
        }
        let msaa_color = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-msaa-color"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: MSAA_SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: self.color_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let msaa_depth = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-msaa-depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: MSAA_SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: self.depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.msaa_color_view =
            Some(msaa_color.create_view(&wgpu::TextureViewDescriptor::default()));
        self.msaa_depth_view =
            Some(msaa_depth.create_view(&wgpu::TextureViewDescriptor::default()));
        self.cached_size = (width, height);
    }

    fn ensure_gpu_texture(&mut self, key: &str, stamp: u64, img: &RgbaImage) {
        let up_to_date = self
            .gpu_textures
            .get(key)
            .is_some_and(|(cached_stamp, _)| *cached_stamp == stamp);
        if !up_to_date {
            let bg = upload_texture_bg(
                &self.device,
                &self.queue,
                &self.material_bgl,
                &self.albedo_sampler,
                key,
                img,
            );
            self.gpu_textures.insert(key.to_string(), (stamp, bg));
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
        self.ensure_msaa_targets(width, height);

        let aspect = width as f32 / height as f32;
        let BuiltScene {
            batches,
            pending_textures,
        } = build_scene_batches(snapshot, camera, aspect, asset_root, &mut self.assets)?;
        for (key, stamp, img) in pending_textures {
            self.ensure_gpu_texture(&key, stamp, &img);
        }

        let view_proj = build_view_proj(snapshot.mode, camera, aspect);
        let is_3d = matches!(snapshot.mode, PhysicsMode::Mode3D);
        let light = &snapshot.lighting;
        let light_dir = Vec3::from_array(light.direction).normalize_or(Vec3::new(0.45, 0.85, 0.55));
        let light_center = Vec3::from_array(camera.target);
        let light_view_proj = build_light_view_proj(light_dir, light_center, 16.0);

        let shadow_uniforms = ShadowUniforms {
            light_view_proj: light_view_proj.to_cols_array_2d(),
        };
        self.queue
            .write_buffer(&self.shadow_ubuf, 0, bytemuck::bytes_of(&shadow_uniforms));

        let main_uniforms = MainUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            light_view_proj: light_view_proj.to_cols_array_2d(),
            camera_pos: [
                camera.position[0],
                camera.position[1],
                camera.position[2],
                1.0,
            ],
            light_dir: [light_dir.x, light_dir.y, light_dir.z, light.intensity],
            light_color: [
                light.color[0],
                light.color[1],
                light.color[2],
                if is_3d && light.shadows { 1.0 } else { 0.0 },
            ],
            mode_flags: [if is_3d { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.main_ubuf, 0, bytemuck::bytes_of(&main_uniforms));

        struct DrawSlot {
            pool_idx: usize,
            texture_key: Option<String>,
            cast_shadow: bool,
            index_count: u32,
        }

        let mut draw_slots = Vec::new();
        for b in batches.into_iter().filter(|b| !b.indices.is_empty()) {
            let pool_idx = draw_slots.len();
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
            draw_slots.push(DrawSlot {
                pool_idx,
                texture_key: b.texture_key,
                cast_shadow: b.cast_shadow,
                index_count: b.indices.len() as u32,
            });
        }

        // Pass 1: Directional shadow depth pass.
        {
            let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kardyn-shadow-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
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
            if is_3d && light.shadows {
                spass.set_pipeline(&self.shadow_pipeline);
                spass.set_bind_group(0, &self.shadow_bg, &[]);
                for slot in &draw_slots {
                    if !slot.cast_shadow {
                        continue;
                    }
                    let bufs = &self.batch_pool[slot.pool_idx];
                    spass.set_vertex_buffer(0, bufs.vb.slice(..));
                    spass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                    spass.draw_indexed(0..slot.index_count, 0, 0..1);
                }
            }
        }

        // Pass 2: Main 4x MSAA render pass resolved to `resolve_view`.
        let msaa_color_view = self.msaa_color_view.as_ref().unwrap();
        let msaa_depth_view = self.msaa_depth_view.as_ref().unwrap();
        {
            let bg = snapshot.background;
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kardyn-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: msaa_color_view,
                    depth_slice: None,
                    resolve_target: Some(resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg[0] as f64,
                            g: bg[1] as f64,
                            b: bg[2] as f64,
                            a: bg[3] as f64,
                        }),
                        store: wgpu::StoreOp::Discard,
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
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            rpass.set_pipeline(&self.main_pipeline);
            rpass.set_bind_group(0, &self.main_frame_bg, &[]);
            for slot in &draw_slots {
                let mat_bg = slot
                    .texture_key
                    .as_deref()
                    .and_then(|k| self.gpu_textures.get(k).map(|(_, bg)| bg))
                    .unwrap_or(&self.white_material_bg);
                let bufs = &self.batch_pool[slot.pool_idx];
                rpass.set_bind_group(1, mat_bg, &[]);
                rpass.set_vertex_buffer(0, bufs.vb.slice(..));
                rpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..slot.index_count, 0, 0..1);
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

/// Headless offscreen `wgpu` renderer with reusable readback targets.
pub struct HeadlessRenderer {
    core: RenderCore,
    target: Option<HeadlessTarget>,
}

impl HeadlessRenderer {
    pub fn new() -> Result<Self, RenderError> {
        pollster::block_on(Self::new_async())
    }

    async fn new_async() -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = request_best_adapter(&instance, None).await?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("kardyn-headless-device"),
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::Device(e.to_string()))?;

        let core = RenderCore::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb);
        Ok(Self { core, target: None })
    }

    fn ensure_target(&mut self, width: u32, height: u32) {
        if self
            .target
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

        self.target = Some(HeadlessTarget {
            width,
            height,
            padded_bytes_per_row,
            resolve_tex,
            resolve_view,
            staging_buf,
        });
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
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(RenderError::InvalidDimensions(width, height));
        }

        self.ensure_target(width, height);
        let unpadded_bytes_per_row = width * 4;
        let target = self.target.as_ref().unwrap();
        let padded_bytes_per_row = target.padded_bytes_per_row;

        let mut encoder =
            self.core
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("kardyn-encoder"),
                });

        self.core.render_into_view(
            &mut encoder,
            &target.resolve_view,
            width,
            height,
            snapshot,
            camera,
            asset_root,
        )?;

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

        self.core.queue.submit(Some(encoder.finish()));

        let slice = target.staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.core
            .device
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
        target.staging_buf.unmap();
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

fn upload_texture_bg(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    label: &str,
    img: &RgbaImage,
) -> wgpu::BindGroup {
    let tex = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: img.width.max(1),
                height: img.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &img.pixels,
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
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
    })
}

fn resolve_asset_path(rel: &str, asset_root: Option<&Path>) -> PathBuf {
    let p = Path::new(rel);
    if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(root) = asset_root {
        root.join(p)
    } else {
        p.to_path_buf()
    }
}

struct BuiltScene {
    batches: Vec<MeshBatch>,
    pending_textures: Vec<(String, u64, Arc<RgbaImage>)>,
}

fn build_scene_batches(
    snapshot: &WorldSnapshot,
    camera: &CameraDesc,
    aspect: f32,
    asset_root: Option<&Path>,
    assets: &mut AssetCache,
) -> Result<BuiltScene, RenderError> {
    let mut batches: Vec<MeshBatch> = Vec::new();
    let mut batch_index: HashMap<(Option<String>, bool), usize> = HashMap::new();
    let mut pending_textures: Vec<(String, u64, Arc<RgbaImage>)> = Vec::new();

    let resolve_png_key = |tex_rel: &str,
                           assets: &mut AssetCache,
                           pending: &mut Vec<(String, u64, Arc<RgbaImage>)>|
     -> Result<String, RenderError> {
        let full = resolve_asset_path(tex_rel, asset_root);
        let ((canon, stamp), img) = assets.load_png(&full)?;
        let key = canon.display().to_string();
        pending.push((key.clone(), stamp, img));
        Ok(key)
    };

    let get_batch = |batches: &mut Vec<MeshBatch>,
                     index: &mut HashMap<(Option<String>, bool), usize>,
                     tex: Option<String>,
                     cast_shadow: bool|
     -> usize {
        let key = (tex.clone(), cast_shadow);
        if let Some(&i) = index.get(&key) {
            i
        } else {
            let i = batches.len();
            batches.push(MeshBatch::new(tex, cast_shadow));
            index.insert(key, i);
            i
        }
    };

    // In 2D mode, emit static tilemap quads at bounded background depth with camera-frustum culling.
    if snapshot.mode == PhysicsMode::Mode2D && !snapshot.tile_visuals.is_empty() {
        let half_h = camera.ortho_height * 0.5;
        let half_w = half_h * aspect;
        let min_x = camera.target[0] - half_w;
        let max_x = camera.target[0] + half_w;
        let min_y = camera.target[1] - half_h;
        let max_y = camera.target[1] + half_h;

        for tile in &snapshot.tile_visuals {
            let tx = tile.position[0];
            let ty = tile.position[1];
            let hs = tile.half_size;
            if tx + hs < min_x || tx - hs > max_x || ty + hs < min_y || ty - hs > max_y {
                continue;
            }
            let tex_key = match &tile.texture_path {
                Some(rel) => Some(resolve_png_key(rel, assets, &mut pending_textures)?),
                None => None,
            };
            let bi = get_batch(&mut batches, &mut batch_index, tex_key, false);
            batches[bi].append_rect_2d(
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
        let Some(prim) = ent.primitive else {
            continue;
        };
        let pos = Vec3::from_array(ent.position);
        let rot = Quat::from_array(ent.rotation).normalize();
        let size = Vec3::from_array(ent.render_size);
        let scale = Vec3::from_array(ent.scale);
        let color = ent.color;
        let material = [ent.metallic, ent.roughness];

        match snapshot.mode {
            PhysicsMode::Mode2D => {
                // Bounded painter's order in [-0.30, +0.50] so arbitrary entity counts never clip.
                let z = -0.30 + 0.80 * (idx as f32 / entity_count);
                let tex_key = match &ent.texture_path {
                    Some(rel) => Some(resolve_png_key(rel, assets, &mut pending_textures)?),
                    None => None,
                };
                let bi = get_batch(&mut batches, &mut batch_index, tex_key, false);
                let batch = &mut batches[bi];
                match prim {
                    RenderPrimitive::Box | RenderPrimitive::Sprite | RenderPrimitive::Mesh => {
                        batch.append_rect_2d(pos, rot, [size.x, size.y], color, ent.uv_rect, z);
                    }
                    RenderPrimitive::Circle | RenderPrimitive::Sphere => {
                        batch.append_circle_2d(pos, rot, size.x.max(0.05), color, 40, z);
                    }
                    RenderPrimitive::Plane => {
                        batch.append_plane_2d(pos, size.x.max(10.0), color, -0.50);
                    }
                }
            }
            PhysicsMode::Mode3D => match prim {
                RenderPrimitive::Mesh => {
                    if let Some(mesh_rel) = &ent.mesh_path {
                        let full = resolve_asset_path(mesh_rel, asset_root);
                        let ((canon, stamp), loaded) = assets.load_gltf(&full)?;
                        let explicit_tex = match &ent.texture_path {
                            Some(rel) => Some(resolve_png_key(rel, assets, &mut pending_textures)?),
                            None => None,
                        };
                        let effective_scale =
                            Vec3::new(scale.x * size.x, scale.y * size.y, scale.z * size.z);
                        for (sec_idx, section) in loaded.sections.iter().enumerate() {
                            let tex_key = if let Some(et) = &explicit_tex {
                                Some(et.clone())
                            } else if let Some(emb) = &section.embedded_texture {
                                let k = format!("__gltf_emb::{}#sec{sec_idx}", canon.display());
                                pending_textures.push((k.clone(), stamp, emb.clone()));
                                Some(k)
                            } else {
                                None
                            };
                            let bi =
                                get_batch(&mut batches, &mut batch_index, tex_key, ent.cast_shadow);
                            batches[bi].append_mesh_section(
                                section,
                                pos,
                                rot,
                                effective_scale,
                                color,
                            );
                        }
                    }
                }
                RenderPrimitive::Box | RenderPrimitive::Sprite => {
                    let tex_key = match &ent.texture_path {
                        Some(rel) => Some(resolve_png_key(rel, assets, &mut pending_textures)?),
                        None => None,
                    };
                    let bi = get_batch(&mut batches, &mut batch_index, tex_key, ent.cast_shadow);
                    batches[bi].append_box_3d(pos, rot, size, color, material);
                }
                RenderPrimitive::Sphere | RenderPrimitive::Circle => {
                    let tex_key = match &ent.texture_path {
                        Some(rel) => Some(resolve_png_key(rel, assets, &mut pending_textures)?),
                        None => None,
                    };
                    let bi = get_batch(&mut batches, &mut batch_index, tex_key, ent.cast_shadow);
                    batches[bi].append_sphere_3d(
                        pos,
                        rot,
                        size.x.max(0.05),
                        color,
                        material,
                        (24, 36),
                    );
                }
                RenderPrimitive::Plane => {
                    let tex_key = match &ent.texture_path {
                        Some(rel) => Some(resolve_png_key(rel, assets, &mut pending_textures)?),
                        None => None,
                    };
                    let bi = get_batch(&mut batches, &mut batch_index, tex_key, false);
                    batches[bi].append_plane_3d(pos, size.x.max(10.0), color, material);
                }
            },
        }
    }

    Ok(BuiltScene {
        batches,
        pending_textures,
    })
}

fn build_light_view_proj(light_dir: Vec3, center: Vec3, extent: f32) -> Mat4 {
    let dir = light_dir.normalize_or(Vec3::new(0.45, 0.85, 0.55));
    let eye = center + dir * 24.0;
    let up = if dir.y.abs() > 0.95 { Vec3::Z } else { Vec3::Y };
    let view = look_at_rh(eye, center, up);
    let proj = orthographic_rh(-extent, extent, -extent, extent, 1.0, 64.0);
    proj * view
}

fn build_view_proj(mode: PhysicsMode, cam: &CameraDesc, aspect: f32) -> Mat4 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::{EntityId, EntitySnapshot, LightingDesc, TileVisualQuad};

    #[test]
    fn renders_2d_and_3d_snapshots_with_shadows_and_msaa() {
        let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");

        let snap_2d = WorldSnapshot {
            scene_name: "test-2d".into(),
            mode: PhysicsMode::Mode2D,
            tick: 10,
            elapsed_secs: 0.16,
            background: [0.05, 0.07, 0.12, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            entities: vec![
                EntitySnapshot {
                    id: EntityId::new(0, 1),
                    name: "floor".into(),
                    tags: vec![],
                    position: [0.0, -2.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Plane),
                    color: [0.3, 0.35, 0.42, 1.0],
                    render_size: [15.0, 0.1, 0.1],
                    mesh_path: None,
                    texture_path: None,
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    metallic: 0.0,
                    roughness: 0.8,
                    cast_shadow: false,
                },
                EntitySnapshot {
                    id: EntityId::new(1, 1),
                    name: "ball".into(),
                    tags: vec![],
                    position: [0.0, 1.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Circle),
                    color: [0.95, 0.4, 0.25, 1.0],
                    render_size: [0.8, 0.8, 0.8],
                    mesh_path: None,
                    texture_path: None,
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    metallic: 0.0,
                    roughness: 0.5,
                    cast_shadow: false,
                },
            ],
            tile_visuals: vec![],
            collisions: vec![],
            audio_events: vec![],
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

        let snap_3d = WorldSnapshot {
            scene_name: "test-3d".into(),
            mode: PhysicsMode::Mode3D,
            tick: 10,
            elapsed_secs: 0.16,
            background: [0.08, 0.12, 0.18, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            entities: vec![
                EntitySnapshot {
                    id: EntityId::new(0, 1),
                    name: "floor".into(),
                    tags: vec![],
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Plane),
                    color: [0.35, 0.38, 0.42, 1.0],
                    render_size: [12.0, 0.1, 12.0],
                    mesh_path: None,
                    texture_path: None,
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    metallic: 0.05,
                    roughness: 0.85,
                    cast_shadow: false,
                },
                EntitySnapshot {
                    id: EntityId::new(1, 1),
                    name: "crate".into(),
                    tags: vec![],
                    position: [0.0, 1.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    primitive: Some(RenderPrimitive::Box),
                    color: [0.9, 0.65, 0.2, 1.0],
                    render_size: [0.8, 0.8, 0.8],
                    mesh_path: None,
                    texture_path: None,
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    metallic: 0.2,
                    roughness: 0.4,
                    cast_shadow: true,
                },
            ],
            tile_visuals: vec![],
            collisions: vec![],
            audio_events: vec![],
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
            entities.push(EntitySnapshot {
                id: EntityId::new(i, 1),
                name: format!("bg_{i}"),
                tags: vec![],
                position: [100.0 + i as f32, 100.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                primitive: Some(RenderPrimitive::Box),
                color: [0.3, 0.3, 0.3, 1.0],
                render_size: [0.2, 0.2, 0.1],
                mesh_path: None,
                texture_path: None,
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                metallic: 0.0,
                roughness: 1.0,
                cast_shadow: false,
            });
        }
        entities.push(EntitySnapshot {
            id: EntityId::new(1500, 1),
            name: "player".into(),
            tags: vec!["player".into()],
            position: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            primitive: Some(RenderPrimitive::Circle),
            color: [0.98, 0.18, 0.18, 1.0],
            render_size: [1.2, 1.2, 1.2],
            mesh_path: None,
            texture_path: None,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            cast_shadow: false,
        });

        let snap = WorldSnapshot {
            scene_name: "stress-2d".into(),
            mode: PhysicsMode::Mode2D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.05, 0.06, 0.10, 1.0],
            camera: CameraDesc::default(),
            lighting: LightingDesc::default(),
            entities,
            tile_visuals,
            collisions: vec![],
            audio_events: vec![],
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
}
