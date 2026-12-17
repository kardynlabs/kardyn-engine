//! Headless and windowed `wgpu` renderer with directional PCF shadows, PBR shading,
//! 4x MSAA, textured 2D sprites/tilemaps, glTF 3D meshes, and persistent GPU buffers.

pub mod assets;
pub mod font;
pub mod gamepad;
pub mod mesh;
pub mod window;

use bytemuck::{Pod, Zeroable};
use font::{HudVertex, build_hud_geometry, build_sky_quad};
use glam::{Mat4, Quat, Vec3};
use kardyn_core::{CameraDesc, PhysicsMode, RenderPrimitive, WorldSnapshot};
use mesh::{MaterialKey, MeshBatch, Vertex};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use wgpu::util::DeviceExt;

pub use assets::{AssetCache, LoadedMesh, MeshSection, RgbaImage};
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

const MAX_POINT_LIGHTS: usize = 8;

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
    light_view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    light_dir: [f32; 4],
    light_color: [f32; 4],
    mode_flags: [f32; 4],
    fog_color: [f32; 4],
    fog_params: [f32; 4],
    sky_top_col: [f32; 4],
    sky_horizon_col: [f32; 4],
    point_lights: [GpuPointLight; MAX_POINT_LIGHTS],
}

/// Six normalized view-frustum planes extracted via Gribb-Hartmann from a view-projection matrix.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frustum {
    planes: [glam::Vec4; 6],
}

impl Frustum {
    pub fn from_view_proj(vp: Mat4) -> Self {
        let r0 = vp.row(0);
        let r1 = vp.row(1);
        let r2 = vp.row(2);
        let r3 = vp.row(3);
        let raw = [
            r3 + r0, // left
            r3 - r0, // right
            r3 + r1, // bottom
            r3 - r1, // top
            r2,      // near (WebGPU z in [0, 1])
            r3 - r2, // far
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

struct StaticGpuMesh {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    index_count: u32,
}

/// Shared GPU pipeline, persistent uniform & vertex buffers, shadow map, MSAA targets,
/// retained static GPU mesh cache + hardware instancing, and canonical-path texture cache.
pub(crate) struct RenderCore {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    shadow_pipeline: wgpu::RenderPipeline,
    instanced_shadow_pipeline: wgpu::RenderPipeline,
    shadow_view: wgpu::TextureView,
    shadow_ubuf: wgpu::Buffer,
    shadow_bg: wgpu::BindGroup,
    main_pipeline: wgpu::RenderPipeline,
    main_hdr_pipeline: wgpu::RenderPipeline,
    instanced_main_pipeline: wgpu::RenderPipeline,
    instanced_hdr_pipeline: wgpu::RenderPipeline,
    debug_pipeline: wgpu::RenderPipeline,
    debug_hdr_pipeline: wgpu::RenderPipeline,
    hud_pipeline: wgpu::RenderPipeline,
    sky_hdr_pipeline: wgpu::RenderPipeline,
    hud_final_pipeline: wgpu::RenderPipeline,
    post_bgl: wgpu::BindGroupLayout,
    post_sampler: wgpu::Sampler,
    post_bright_pipeline: wgpu::RenderPipeline,
    post_blur_pipeline: wgpu::RenderPipeline,
    post_composite_pipeline: wgpu::RenderPipeline,
    post_ubuf_extract: wgpu::Buffer,
    post_ubuf_blur_h: wgpu::Buffer,
    post_ubuf_blur_v: wgpu::Buffer,
    post_ubuf_comp: wgpu::Buffer,
    main_ubuf: wgpu::Buffer,
    main_frame_bg: wgpu::BindGroup,
    material_bgl: wgpu::BindGroupLayout,
    albedo_sampler: wgpu::Sampler,
    pbr_sampler: wgpu::Sampler,
    white_albedo_view: wgpu::TextureView,
    flat_normal_view: wgpu::TextureView,
    white_mr_view: wgpu::TextureView,
    default_material_bg: wgpu::BindGroup,
    gpu_textures: HashMap<(String, bool), (u64, wgpu::TextureView)>,
    material_bgs: HashMap<MaterialKey, (u64, wgpu::BindGroup)>,
    static_meshes: HashMap<(String, usize), (u64, StaticGpuMesh)>,
    instance_buf: wgpu::Buffer,
    instance_cap: u64,
    batch_pool: Vec<DynamicBatchBuffer>,
    debug_buf: DynamicBatchBuffer,
    sky_buf: DynamicBatchBuffer,
    hud_buf: DynamicBatchBuffer,
    assets: AssetCache,
    pub color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    msaa_color_view: Option<wgpu::TextureView>,
    msaa_depth_view: Option<wgpu::TextureView>,
    hdr_msaa_view: Option<wgpu::TextureView>,
    hdr_resolve_view: Option<wgpu::TextureView>,
    bloom_a_view: Option<wgpu::TextureView>,
    bloom_b_view: Option<wgpu::TextureView>,
    post_bg_extract: Option<wgpu::BindGroup>,
    post_bg_blur_h: Option<wgpu::BindGroup>,
    post_bg_blur_v: Option<wgpu::BindGroup>,
    post_bg_comp: Option<wgpu::BindGroup>,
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
        });

        let instanced_shadow_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-instanced-shadow-pipeline"),
                layout: Some(&shadow_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_shadow_instanced"),
                    buffers: &[Some(shadow_vertex_layout), Some(shadow_instance_layout)],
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

        let make_main_pipeline = |label: &str, target_fmt: wgpu::TextureFormat, instanced: bool| {
            let bufs: Vec<Option<wgpu::VertexBufferLayout<'_>>> = if instanced {
                vec![Some(vertex_layout.clone()), Some(instance_layout.clone())]
            } else {
                vec![Some(vertex_layout.clone())]
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                    entry_point: Some("fs_main"),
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
            })
        };
        let hdr_format = wgpu::TextureFormat::Rgba16Float;
        let main_pipeline = make_main_pipeline("kardyn-main-pipeline", color_format, false);
        let main_hdr_pipeline = make_main_pipeline("kardyn-main-hdr-pipeline", hdr_format, false);
        let instanced_main_pipeline =
            make_main_pipeline("kardyn-instanced-main-pipeline", color_format, true);
        let instanced_hdr_pipeline =
            make_main_pipeline("kardyn-instanced-hdr-pipeline", hdr_format, true);

        let debug_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kardyn-debug-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("debug.wgsl").into()),
        });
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
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                    count: MSAA_SAMPLES,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let debug_pipeline = make_debug_pipeline("kardyn-debug-pipeline", color_format);
        let debug_hdr_pipeline = make_debug_pipeline("kardyn-debug-hdr-pipeline", hdr_format);
        let debug_buf = DynamicBatchBuffer::new(&device, 4096, 64);

        let hud_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kardyn-hud-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("hud.wgsl").into()),
        });
        let hud_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-hud-layout"),
            bind_group_layouts: &[],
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
            ],
        };
        let make_hud_pipeline =
            |label: &str, target_fmt: wgpu::TextureFormat, samples: u32, with_depth: bool| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                })
            };
        let hud_pipeline =
            make_hud_pipeline("kardyn-hud-pipeline", color_format, MSAA_SAMPLES, true);
        let sky_hdr_pipeline =
            make_hud_pipeline("kardyn-sky-hdr-pipeline", hdr_format, MSAA_SAMPLES, true);
        let hud_final_pipeline =
            make_hud_pipeline("kardyn-hud-final-pipeline", color_format, 1, false);

        // HDR bloom + ACES filmic tone-mapping pipelines.
        let post_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kardyn-post-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
        });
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
            ],
        });
        let post_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-post-layout"),
            bind_group_layouts: &[Some(&post_bgl)],
            immediate_size: 0,
        });
        let make_post_pipeline = |label: &str, entry: &str, target_fmt: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
            })
        };
        let post_bright_pipeline =
            make_post_pipeline("kardyn-post-bright", "fs_bright_extract", hdr_format);
        let post_blur_pipeline = make_post_pipeline("kardyn-post-blur", "fs_blur", hdr_format);
        let post_composite_pipeline =
            make_post_pipeline("kardyn-post-composite", "fs_composite", color_format);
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
        let sky_buf = DynamicBatchBuffer::new(&device, 256, 64);
        let hud_buf = DynamicBatchBuffer::new(&device, 4096, 2048);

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
            &pbr_sampler,
            0.0,
            [0.0; 3],
            "kardyn-default-material",
        );

        let instance_cap = (std::mem::size_of::<InstanceRaw>() * 64) as u64;
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-instance-buf"),
            size: instance_cap,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            device,
            queue,
            shadow_pipeline,
            instanced_shadow_pipeline,
            shadow_view,
            shadow_ubuf,
            shadow_bg,
            main_pipeline,
            main_hdr_pipeline,
            instanced_main_pipeline,
            instanced_hdr_pipeline,
            debug_pipeline,
            debug_hdr_pipeline,
            hud_pipeline,
            sky_hdr_pipeline,
            hud_final_pipeline,
            post_bgl,
            post_sampler,
            post_bright_pipeline,
            post_blur_pipeline,
            post_composite_pipeline,
            post_ubuf_extract,
            post_ubuf_blur_h,
            post_ubuf_blur_v,
            post_ubuf_comp,
            main_ubuf,
            main_frame_bg,
            material_bgl,
            albedo_sampler,
            pbr_sampler,
            white_albedo_view,
            flat_normal_view,
            white_mr_view,
            default_material_bg,
            gpu_textures: HashMap::new(),
            material_bgs: HashMap::new(),
            static_meshes: HashMap::new(),
            instance_buf,
            instance_cap,
            batch_pool: Vec::new(),
            debug_buf,
            sky_buf,
            hud_buf,
            assets: AssetCache::new(),
            color_format,
            depth_format,
            msaa_color_view: None,
            msaa_depth_view: None,
            hdr_msaa_view: None,
            hdr_resolve_view: None,
            bloom_a_view: None,
            bloom_b_view: None,
            post_bg_extract: None,
            post_bg_blur_h: None,
            post_bg_blur_v: None,
            post_bg_comp: None,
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

        let hdr_format = wgpu::TextureFormat::Rgba16Float;
        let hdr_msaa = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-hdr-msaa"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: MSAA_SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: hdr_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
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
        let bw = (width / 2).max(1);
        let bh = (height / 2).max(1);
        let make_bloom_tex = |label: &str| {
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
        let hdr_msaa_view = hdr_msaa.create_view(&wgpu::TextureViewDescriptor::default());
        let hdr_resolve_view = hdr_resolve.create_view(&wgpu::TextureViewDescriptor::default());
        let bloom_a_view =
            make_bloom_tex("kardyn-bloom-a").create_view(&wgpu::TextureViewDescriptor::default());
        let bloom_b_view =
            make_bloom_tex("kardyn-bloom-b").create_view(&wgpu::TextureViewDescriptor::default());

        let make_post_bg =
            |label: &str, src: &wgpu::TextureView, aux: &wgpu::TextureView, ubuf: &wgpu::Buffer| {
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
                    ],
                })
            };

        self.post_bg_extract = Some(make_post_bg(
            "kardyn-post-bg-extract",
            &hdr_resolve_view,
            &bloom_b_view,
            &self.post_ubuf_extract,
        ));
        self.post_bg_blur_h = Some(make_post_bg(
            "kardyn-post-bg-blur-h",
            &bloom_a_view,
            &hdr_resolve_view,
            &self.post_ubuf_blur_h,
        ));
        self.post_bg_blur_v = Some(make_post_bg(
            "kardyn-post-bg-blur-v",
            &bloom_b_view,
            &hdr_resolve_view,
            &self.post_ubuf_blur_v,
        ));
        self.post_bg_comp = Some(make_post_bg(
            "kardyn-post-bg-comp",
            &hdr_resolve_view,
            &bloom_a_view,
            &self.post_ubuf_comp,
        ));
        self.hdr_msaa_view = Some(hdr_msaa_view);
        self.hdr_resolve_view = Some(hdr_resolve_view);
        self.bloom_a_view = Some(bloom_a_view);
        self.bloom_b_view = Some(bloom_b_view);
        self.cached_size = (width, height);
    }

    fn ensure_gpu_texture(&mut self, key: &str, is_srgb: bool, stamp: u64, img: &RgbaImage) {
        let map_key = (key.to_string(), is_srgb);
        let up_to_date = self
            .gpu_textures
            .get(&map_key)
            .is_some_and(|(cached_stamp, _)| *cached_stamp == stamp);
        if !up_to_date {
            let format = if is_srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            };
            let view = upload_texture_view(&self.device, &self.queue, key, img, format);
            self.gpu_textures.insert(map_key, (stamp, view));
        }
    }

    fn ensure_material_bg(&mut self, key: &MaterialKey) {
        if *key == MaterialKey::default() {
            return;
        }
        let lookup_stamp = |tex_key: &Option<String>, is_srgb: bool| -> u64 {
            tex_key
                .as_ref()
                .and_then(|k| {
                    self.gpu_textures
                        .get(&(k.clone(), is_srgb))
                        .map(|(s, _)| *s)
                })
                .unwrap_or(0)
        };
        let combined_stamp = lookup_stamp(&key.albedo_key, true)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ lookup_stamp(&key.normal_key, false).wrapping_mul(0xbf58_476d_1ce4_e5b9)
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
            .as_ref()
            .and_then(|k| self.gpu_textures.get(&(k.clone(), true)).map(|(_, v)| v))
            .unwrap_or(&self.white_albedo_view);
        let normal_view = key
            .normal_key
            .as_ref()
            .and_then(|k| self.gpu_textures.get(&(k.clone(), false)).map(|(_, v)| v))
            .unwrap_or(&self.flat_normal_view);
        let mr_view = key
            .mr_key
            .as_ref()
            .and_then(|k| self.gpu_textures.get(&(k.clone(), false)).map(|(_, v)| v))
            .unwrap_or(&self.white_mr_view);

        let bg = create_material_bg(
            &self.device,
            &self.material_bgl,
            albedo_view,
            &self.albedo_sampler,
            normal_view,
            mr_view,
            &self.pbr_sampler,
            key.normal_scale(),
            key.emissive(),
            "kardyn-material-bg",
        );
        self.material_bgs.insert(key.clone(), (combined_stamp, bg));
    }

    fn ensure_static_meshes(&mut self, canon_key: &str, stamp: u64, loaded: &LoadedMesh) {
        for (sec_idx, section) in loaded.sections.iter().enumerate() {
            if section.indices.is_empty() {
                continue;
            }
            let key = (canon_key.to_string(), sec_idx);
            let up_to_date = self
                .static_meshes
                .get(&key)
                .is_some_and(|(cached_stamp, _)| *cached_stamp == stamp);
            if up_to_date {
                continue;
            }
            let vb = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("kardyn-static-mesh-vb"),
                    contents: bytemuck::cast_slice(&section.vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            let ib = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("kardyn-static-mesh-ib"),
                    contents: bytemuck::cast_slice(&section.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
            self.static_meshes.insert(
                key,
                (
                    stamp,
                    StaticGpuMesh {
                        vb,
                        ib,
                        index_count: section.indices.len() as u32,
                    },
                ),
            );
        }
    }

    fn upload_instances(&mut self, instances: &[InstanceRaw]) {
        if instances.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(instances);
        if bytes.len() as u64 > self.instance_cap {
            self.instance_cap = (bytes.len() as u64).next_power_of_two();
            self.instance_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kardyn-instance-buf"),
                size: self.instance_cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        self.queue.write_buffer(&self.instance_buf, 0, bytes);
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
        let view_proj = build_view_proj(snapshot.mode, camera, aspect);
        let is_3d = matches!(snapshot.mode, PhysicsMode::Mode3D);
        let light = &snapshot.lighting;
        let light_dir = Vec3::from_array(light.direction).normalize_or(Vec3::new(0.45, 0.85, 0.55));
        let light_center = Vec3::from_array(camera.target);
        let light_view_proj = build_light_view_proj(light_dir, light_center, 16.0);

        let frustum_pair = is_3d.then(|| {
            (
                Frustum::from_view_proj(view_proj),
                Frustum::from_view_proj(light_view_proj),
            )
        });
        let BuiltScene {
            batches,
            instanced_batches,
            pending_textures,
            pending_static_meshes,
        } = build_scene_batches(
            snapshot,
            camera,
            aspect,
            frustum_pair,
            asset_root,
            &mut self.assets,
        )?;
        for (key, is_srgb, stamp, img) in pending_textures {
            self.ensure_gpu_texture(&key, is_srgb, stamp, &img);
        }
        for (canon_key, stamp, loaded) in pending_static_meshes {
            self.ensure_static_meshes(&canon_key, stamp, &loaded);
        }

        let shadow_uniforms = ShadowUniforms {
            light_view_proj: light_view_proj.to_cols_array_2d(),
        };
        self.queue
            .write_buffer(&self.shadow_ubuf, 0, bytemuck::bytes_of(&shadow_uniforms));

        let mut gpu_lights = [GpuPointLight::zeroed(); MAX_POINT_LIGHTS];
        let active_lights = snapshot.point_lights.len().min(MAX_POINT_LIGHTS);
        for (dst, pl) in gpu_lights.iter_mut().zip(snapshot.point_lights.iter()) {
            dst.pos_range = [pl.position[0], pl.position[1], pl.position[2], pl.range];
            dst.color_intensity = [pl.color[0], pl.color[1], pl.color[2], pl.intensity];
            dst.spot_dir_cos = if let Some(dir) = pl.direction {
                let d = Vec3::from_array(dir).normalize_or(Vec3::NEG_Y);
                let cos_cone = pl
                    .cone_deg
                    .unwrap_or(35.0)
                    .clamp(1.0, 178.0)
                    .to_radians()
                    .cos();
                [d.x, d.y, d.z, cos_cone]
            } else {
                [0.0, -1.0, 0.0, -2.0]
            };
        }

        let pp = &snapshot.post_process;
        let use_post =
            is_3d && (pp.bloom_intensity > 0.0 || pp.tonemap || (pp.exposure - 1.0).abs() > 1e-4);
        let fog_linear = pp
            .fog_color
            .map(|c| [c[0].powf(2.2), c[1].powf(2.2), c[2].powf(2.2), 1.0])
            .unwrap_or([0.0; 4]);
        let has_sky_ibl = is_3d && (light.sky_top.is_some() || light.sky_horizon.is_some());
        let bg_s = snapshot.background;
        let top_s = light.sky_top.unwrap_or([bg_s[0], bg_s[1], bg_s[2]]);
        let hor_s = light.sky_horizon.unwrap_or([bg_s[0], bg_s[1], bg_s[2]]);
        let sky_top_col = [
            top_s[0].powf(2.2),
            top_s[1].powf(2.2),
            top_s[2].powf(2.2),
            if has_sky_ibl { 1.0 } else { 0.0 },
        ];
        let sky_horizon_col = [
            hor_s[0].powf(2.2),
            hor_s[1].powf(2.2),
            hor_s[2].powf(2.2),
            0.0,
        ];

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
            mode_flags: [
                if is_3d { 1.0 } else { 0.0 },
                active_lights as f32,
                0.0,
                0.0,
            ],
            fog_color: fog_linear,
            fog_params: [
                pp.fog_start,
                pp.fog_end,
                if use_post { 1.0 } else { 0.0 },
                0.0,
            ],
            sky_top_col,
            sky_horizon_col,
            point_lights: gpu_lights,
        };
        self.queue
            .write_buffer(&self.main_ubuf, 0, bytemuck::bytes_of(&main_uniforms));

        let debug_vertex_count = if !snapshot.debug_lines.is_empty() {
            let mut dverts = Vec::with_capacity(snapshot.debug_lines.len() * 2);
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
            dverts.len() as u32
        } else {
            0
        };

        // Prepare optional 3D procedural sky gradient and 2D screen-space HUD buffers.
        let has_sky = is_3d && (light.sky_top.is_some() || light.sky_horizon.is_some());
        if has_sky {
            let bg = snapshot.background;
            let top = light.sky_top.unwrap_or([bg[0], bg[1], bg[2]]);
            let horizon = light.sky_horizon.unwrap_or([bg[0], bg[1], bg[2]]);
            let (sv, si) = build_sky_quad(top, horizon);
            self.sky_buf.upload(
                &self.device,
                &self.queue,
                bytemuck::cast_slice(&sv),
                bytemuck::cast_slice(&si),
            );
        }
        let hud_index_count = if !snapshot.hud.is_empty() {
            let (hv, hi) = build_hud_geometry(&snapshot.hud, width, height);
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
            index_count: u32,
        }

        let mut draw_slots = Vec::new();
        for b in batches.into_iter().filter(|b| !b.indices.is_empty()) {
            self.ensure_material_bg(&b.material_key);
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
                material_key: b.material_key,
                cast_shadow: b.cast_shadow,
                index_count: b.indices.len() as u32,
            });
        }

        struct InstancedDrawSlot {
            mesh_key: (String, usize),
            material_key: MaterialKey,
            cast_shadow: bool,
            instance_range: std::ops::Range<u32>,
        }

        let mut all_instances: Vec<InstanceRaw> = Vec::new();
        let mut instanced_slots: Vec<InstancedDrawSlot> = Vec::new();
        for ib in instanced_batches {
            if ib.instances.is_empty() || !self.static_meshes.contains_key(&ib.mesh_key) {
                continue;
            }
            self.ensure_material_bg(&ib.material_key);
            let start = all_instances.len() as u32;
            all_instances.extend_from_slice(&ib.instances);
            let end = all_instances.len() as u32;
            instanced_slots.push(InstancedDrawSlot {
                mesh_key: ib.mesh_key,
                material_key: ib.material_key,
                cast_shadow: ib.cast_shadow,
                instance_range: start..end,
            });
        }
        self.upload_instances(&all_instances);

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
                if !instanced_slots.is_empty() {
                    spass.set_pipeline(&self.instanced_shadow_pipeline);
                    spass.set_bind_group(0, &self.shadow_bg, &[]);
                    spass.set_vertex_buffer(1, self.instance_buf.slice(..));
                    for slot in &instanced_slots {
                        if !slot.cast_shadow {
                            continue;
                        }
                        if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                            spass.set_vertex_buffer(0, mesh.vb.slice(..));
                            spass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                            spass.draw_indexed(0..mesh.index_count, 0, slot.instance_range.clone());
                        }
                    }
                }
            }
        }

        // Pass 2+: Main 4x MSAA render pass (with optional HDR bloom + ACES composite).
        let msaa_depth_view = self.msaa_depth_view.as_ref().unwrap();
        let bg = snapshot.background;
        if use_post {
            let hdr_msaa_view = self.hdr_msaa_view.as_ref().unwrap();
            let hdr_resolve_view = self.hdr_resolve_view.as_ref().unwrap();
            let bloom_a_view = self.bloom_a_view.as_ref().unwrap();
            let bloom_b_view = self.bloom_b_view.as_ref().unwrap();

            let bw = (width / 2).max(1) as f32;
            let bh = (height / 2).max(1) as f32;
            let params0 = [
                pp.exposure,
                pp.bloom_intensity,
                pp.bloom_threshold,
                if pp.tonemap || pp.bloom_intensity > 0.0 {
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
                params1: [0.0; 4],
            };
            self.queue
                .write_buffer(&self.post_ubuf_extract, 0, bytemuck::bytes_of(&u_extract));
            self.queue
                .write_buffer(&self.post_ubuf_blur_h, 0, bytemuck::bytes_of(&u_blur_h));
            self.queue
                .write_buffer(&self.post_ubuf_blur_v, 0, bytemuck::bytes_of(&u_blur_v));
            self.queue
                .write_buffer(&self.post_ubuf_comp, 0, bytemuck::bytes_of(&u_comp));

            // 2a. Render sky + 3D PBR scene into 4x MSAA Rgba16Float HDR buffer.
            {
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kardyn-hdr-main-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: hdr_msaa_view,
                        depth_slice: None,
                        resolve_target: Some(hdr_resolve_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: bg[0].powf(2.2) as f64,
                                g: bg[1].powf(2.2) as f64,
                                b: bg[2].powf(2.2) as f64,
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

                if has_sky {
                    rpass.set_pipeline(&self.sky_hdr_pipeline);
                    rpass.set_vertex_buffer(0, self.sky_buf.vb.slice(..));
                    rpass.set_index_buffer(self.sky_buf.ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..6, 0, 0..1);
                }

                rpass.set_pipeline(&self.main_hdr_pipeline);
                rpass.set_bind_group(0, &self.main_frame_bg, &[]);
                for slot in &draw_slots {
                    let mat_bg = self
                        .material_bgs
                        .get(&slot.material_key)
                        .map(|(_, bg)| bg)
                        .unwrap_or(&self.default_material_bg);
                    let bufs = &self.batch_pool[slot.pool_idx];
                    rpass.set_bind_group(1, mat_bg, &[]);
                    rpass.set_vertex_buffer(0, bufs.vb.slice(..));
                    rpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..slot.index_count, 0, 0..1);
                }

                if !instanced_slots.is_empty() {
                    rpass.set_pipeline(&self.instanced_hdr_pipeline);
                    rpass.set_bind_group(0, &self.main_frame_bg, &[]);
                    rpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                    for slot in &instanced_slots {
                        if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                            let mat_bg = self
                                .material_bgs
                                .get(&slot.material_key)
                                .map(|(_, bg)| bg)
                                .unwrap_or(&self.default_material_bg);
                            rpass.set_bind_group(1, mat_bg, &[]);
                            rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                            rpass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                            rpass.draw_indexed(0..mesh.index_count, 0, slot.instance_range.clone());
                        }
                    }
                }

                if debug_vertex_count > 0 {
                    rpass.set_pipeline(&self.debug_hdr_pipeline);
                    rpass.set_bind_group(0, &self.main_frame_bg, &[]);
                    rpass.set_vertex_buffer(0, self.debug_buf.vb.slice(..));
                    rpass.draw(0..debug_vertex_count, 0..1);
                }
            }

            // 2b. Bright-pass extract into half-res bloom_a.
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
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if pp.bloom_intensity > 0.0 {
                    bpass.set_pipeline(&self.post_bright_pipeline);
                    bpass.set_bind_group(0, self.post_bg_extract.as_ref().unwrap(), &[]);
                    bpass.draw(0..3, 0..1);
                }
            }

            // 2c. Two ping-pong separable Gaussian blur iterations (bloom_a <-> bloom_b).
            if pp.bloom_intensity > 0.0 {
                for _ in 0..2 {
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
                            timestamp_writes: None,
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
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        vpass.set_pipeline(&self.post_blur_pipeline);
                        vpass.set_bind_group(0, self.post_bg_blur_v.as_ref().unwrap(), &[]);
                        vpass.draw(0..3, 0..1);
                    }
                }
            }

            // 2d. Composite HDR + Bloom -> ACES filmic tone-map -> crisp unbloomed HUD overlay.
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
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                cpass.set_pipeline(&self.post_composite_pipeline);
                cpass.set_bind_group(0, self.post_bg_comp.as_ref().unwrap(), &[]);
                cpass.draw(0..3, 0..1);

                if hud_index_count > 0 {
                    cpass.set_pipeline(&self.hud_final_pipeline);
                    cpass.set_vertex_buffer(0, self.hud_buf.vb.slice(..));
                    cpass.set_index_buffer(self.hud_buf.ib.slice(..), wgpu::IndexFormat::Uint32);
                    cpass.draw_indexed(0..hud_index_count, 0, 0..1);
                }
            }
        } else {
            let msaa_color_view = self.msaa_color_view.as_ref().unwrap();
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

            if has_sky {
                rpass.set_pipeline(&self.hud_pipeline);
                rpass.set_vertex_buffer(0, self.sky_buf.vb.slice(..));
                rpass.set_index_buffer(self.sky_buf.ib.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..6, 0, 0..1);
            }

            rpass.set_pipeline(&self.main_pipeline);
            rpass.set_bind_group(0, &self.main_frame_bg, &[]);
            for slot in &draw_slots {
                let mat_bg = self
                    .material_bgs
                    .get(&slot.material_key)
                    .map(|(_, bg)| bg)
                    .unwrap_or(&self.default_material_bg);
                let bufs = &self.batch_pool[slot.pool_idx];
                rpass.set_bind_group(1, mat_bg, &[]);
                rpass.set_vertex_buffer(0, bufs.vb.slice(..));
                rpass.set_index_buffer(bufs.ib.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..slot.index_count, 0, 0..1);
            }

            if !instanced_slots.is_empty() {
                rpass.set_pipeline(&self.instanced_main_pipeline);
                rpass.set_bind_group(0, &self.main_frame_bg, &[]);
                rpass.set_vertex_buffer(1, self.instance_buf.slice(..));
                for slot in &instanced_slots {
                    if let Some((_, mesh)) = self.static_meshes.get(&slot.mesh_key) {
                        let mat_bg = self
                            .material_bgs
                            .get(&slot.material_key)
                            .map(|(_, bg)| bg)
                            .unwrap_or(&self.default_material_bg);
                        rpass.set_bind_group(1, mat_bg, &[]);
                        rpass.set_vertex_buffer(0, mesh.vb.slice(..));
                        rpass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                        rpass.draw_indexed(0..mesh.index_count, 0, slot.instance_range.clone());
                    }
                }
            }

            if debug_vertex_count > 0 {
                rpass.set_pipeline(&self.debug_pipeline);
                rpass.set_bind_group(0, &self.main_frame_bg, &[]);
                rpass.set_vertex_buffer(0, self.debug_buf.vb.slice(..));
                rpass.draw(0..debug_vertex_count, 0..1);
            }

            if hud_index_count > 0 {
                rpass.set_pipeline(&self.hud_pipeline);
                rpass.set_vertex_buffer(0, self.hud_buf.vb.slice(..));
                rpass.set_index_buffer(self.hud_buf.ib.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..hud_index_count, 0, 0..1);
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

fn upload_texture_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    img: &RgbaImage,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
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
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &img.pixels,
    );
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
    pbr_sampler: &wgpu::Sampler,
    normal_scale: f32,
    emissive: [f32; 3],
    label: &str,
) -> wgpu::BindGroup {
    let uniforms = MaterialUniforms {
        emissive_and_normal_scale: [emissive[0], emissive[1], emissive[2], normal_scale],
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
                binding: 5,
                resource: ubuf.as_entire_binding(),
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

struct InstancedBatch {
    mesh_key: (String, usize),
    material_key: MaterialKey,
    cast_shadow: bool,
    instances: Vec<InstanceRaw>,
}

struct BuiltScene {
    batches: Vec<MeshBatch>,
    instanced_batches: Vec<InstancedBatch>,
    pending_textures: Vec<(String, bool, u64, Arc<RgbaImage>)>,
    pending_static_meshes: Vec<(String, u64, Arc<LoadedMesh>)>,
}

fn build_scene_batches(
    snapshot: &WorldSnapshot,
    camera: &CameraDesc,
    aspect: f32,
    frustum_3d: Option<(Frustum, Frustum)>,
    asset_root: Option<&Path>,
    assets: &mut AssetCache,
) -> Result<BuiltScene, RenderError> {
    let mut batches: Vec<MeshBatch> = Vec::new();
    let mut batch_index: HashMap<(MaterialKey, bool), usize> = HashMap::new();
    let mut instanced_batches: Vec<InstancedBatch> = Vec::new();
    let mut instanced_index: HashMap<((String, usize), MaterialKey, bool), usize> = HashMap::new();
    let mut pending_textures: Vec<(String, bool, u64, Arc<RgbaImage>)> = Vec::new();
    let mut pending_static_meshes: Vec<(String, u64, Arc<LoadedMesh>)> = Vec::new();
    let mut seen_static_meshes: std::collections::HashSet<String> =
        std::collections::HashSet::new();

    let resolve_png_key = |tex_rel: &str,
                           is_srgb: bool,
                           assets: &mut AssetCache,
                           pending: &mut Vec<(String, bool, u64, Arc<RgbaImage>)>|
     -> Result<String, RenderError> {
        let full = resolve_asset_path(tex_rel, asset_root);
        let ((canon, stamp), img) = assets.load_png(&full)?;
        let key = canon.display().to_string();
        pending.push((key.clone(), is_srgb, stamp, img));
        Ok(key)
    };

    let get_batch = |batches: &mut Vec<MeshBatch>,
                     index: &mut HashMap<(MaterialKey, bool), usize>,
                     mat_key: MaterialKey,
                     cast_shadow: bool|
     -> usize {
        let key = (mat_key.clone(), cast_shadow);
        if let Some(&i) = index.get(&key) {
            i
        } else {
            let i = batches.len();
            batches.push(MeshBatch::new(mat_key, cast_shadow));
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
                Some(rel) => Some(resolve_png_key(rel, true, assets, &mut pending_textures)?),
                None => None,
            };
            let mat_key = MaterialKey::new(tex_key, None, None, 0.0, [0.0; 3]);
            let bi = get_batch(&mut batches, &mut batch_index, mat_key, false);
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
                    Some(rel) => Some(resolve_png_key(rel, true, assets, &mut pending_textures)?),
                    None => None,
                };
                let mat_key = MaterialKey::new(tex_key, None, None, 0.0, [0.0; 3]);
                let bi = get_batch(&mut batches, &mut batch_index, mat_key, false);
                let batch = &mut batches[bi];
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
                    RenderPrimitive::Plane => {
                        batch.append_plane_2d(pos, size.x.max(10.0), color, -0.50);
                    }
                }
            }
            PhysicsMode::Mode3D => {
                // Conservative 3D frustum culling (keeps planes and anything inside camera or shadow frustum).
                if prim != RenderPrimitive::Plane
                    && let Some((cam_frustum, shadow_frustum)) = frustum_3d
                {
                    let max_extent = Vec3::new(
                        (size.x * scale.x).abs(),
                        (size.y * scale.y).abs(),
                        (size.z * scale.z).abs(),
                    )
                    .length();
                    let radius = if prim == RenderPrimitive::Mesh {
                        (max_extent * 6.0).max(6.0)
                    } else {
                        max_extent.max(0.5)
                    };
                    let in_cam = cam_frustum.intersects_sphere(pos, radius);
                    let in_shadow =
                        ent.cast_shadow && shadow_frustum.intersects_sphere(pos, radius);
                    if !in_cam && !in_shadow {
                        continue;
                    }
                }
                let explicit_albedo = match &ent.texture_path {
                    Some(rel) => Some(resolve_png_key(rel, true, assets, &mut pending_textures)?),
                    None => None,
                };
                let explicit_normal = match &ent.normal_texture_path {
                    Some(rel) => Some(resolve_png_key(rel, false, assets, &mut pending_textures)?),
                    None => None,
                };
                let explicit_mr = match &ent.metallic_roughness_texture_path {
                    Some(rel) => Some(resolve_png_key(rel, false, assets, &mut pending_textures)?),
                    None => None,
                };

                match prim {
                    RenderPrimitive::Mesh => {
                        if let Some(mesh_rel) = &ent.mesh_path {
                            let full = resolve_asset_path(mesh_rel, asset_root);
                            let ((canon, stamp), loaded) = assets.load_gltf(&full)?;
                            let canon_str = canon.display().to_string();
                            let effective_scale =
                                Vec3::new(scale.x * size.x, scale.y * size.y, scale.z * size.z);
                            let is_static = loaded.is_static(ent.animation.as_ref());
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
                            let model_mat =
                                Mat4::from_scale_rotation_translation(effective_scale, rot, pos)
                                    .to_cols_array_2d();
                            for (sec_idx, section) in evaluated.iter().enumerate() {
                                if section.indices.is_empty() {
                                    continue;
                                }
                                let albedo_key = if let Some(et) = &explicit_albedo {
                                    Some(et.clone())
                                } else if let Some(emb) = &section.embedded_texture {
                                    let k = format!("__gltf_emb::{canon_str}#sec{sec_idx}");
                                    pending_textures.push((k.clone(), true, stamp, emb.clone()));
                                    Some(k)
                                } else {
                                    None
                                };
                                let (normal_key, eff_normal_scale) = if let Some(en) =
                                    &explicit_normal
                                {
                                    (Some(en.clone()), ent.normal_scale)
                                } else if let Some(emb) = &section.embedded_normal_texture {
                                    let k = format!("__gltf_nrm::{canon_str}#sec{sec_idx}");
                                    pending_textures.push((k.clone(), false, stamp, emb.clone()));
                                    (Some(k), section.normal_scale * ent.normal_scale)
                                } else {
                                    (None, 0.0)
                                };
                                let mr_key = if let Some(emr) = &explicit_mr {
                                    Some(emr.clone())
                                } else if let Some(emb) = &section.embedded_mr_texture {
                                    let k = format!("__gltf_mr::{canon_str}#sec{sec_idx}");
                                    pending_textures.push((k.clone(), false, stamp, emb.clone()));
                                    Some(k)
                                } else {
                                    None
                                };
                                let emissive = [
                                    section.emissive_factor[0] + ent.emissive[0],
                                    section.emissive_factor[1] + ent.emissive[1],
                                    section.emissive_factor[2] + ent.emissive[2],
                                ];
                                let mat_key = MaterialKey::new(
                                    albedo_key,
                                    normal_key,
                                    mr_key,
                                    eff_normal_scale,
                                    emissive,
                                );
                                if is_static {
                                    let mesh_key = (canon_str.clone(), sec_idx);
                                    let group_key =
                                        (mesh_key.clone(), mat_key.clone(), ent.cast_shadow);
                                    let gi = if let Some(&i) = instanced_index.get(&group_key) {
                                        i
                                    } else {
                                        let i = instanced_batches.len();
                                        instanced_batches.push(InstancedBatch {
                                            mesh_key,
                                            material_key: mat_key,
                                            cast_shadow: ent.cast_shadow,
                                            instances: Vec::new(),
                                        });
                                        instanced_index.insert(group_key, i);
                                        i
                                    };
                                    instanced_batches[gi].instances.push(InstanceRaw {
                                        model: model_mat,
                                        tint: color,
                                    });
                                } else {
                                    let bi = get_batch(
                                        &mut batches,
                                        &mut batch_index,
                                        mat_key,
                                        ent.cast_shadow,
                                    );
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
                    }
                    RenderPrimitive::Box | RenderPrimitive::Sprite => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let mat_key = MaterialKey::new(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                        );
                        let bi =
                            get_batch(&mut batches, &mut batch_index, mat_key, ent.cast_shadow);
                        let eff_size = Vec3::new(
                            (size.x * scale.x).abs(),
                            (size.y * scale.y).abs(),
                            (size.z * scale.z).abs(),
                        );
                        batches[bi].append_box_3d(pos, rot, eff_size, color, material);
                    }
                    RenderPrimitive::Sphere | RenderPrimitive::Circle => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let mat_key = MaterialKey::new(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                        );
                        let bi =
                            get_batch(&mut batches, &mut batch_index, mat_key, ent.cast_shadow);
                        let eff_radii = Vec3::new(
                            (size.x * scale.x).abs().max(0.01),
                            (size.y * scale.y).abs().max(0.01),
                            (size.z * scale.z).abs().max(0.01),
                        );
                        batches[bi].append_sphere_3d(
                            pos,
                            rot,
                            eff_radii,
                            color,
                            material,
                            (24, 36),
                        );
                    }
                    RenderPrimitive::Capsule => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let mat_key = MaterialKey::new(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                        );
                        let bi =
                            get_batch(&mut batches, &mut batch_index, mat_key, ent.cast_shadow);
                        batches[bi].append_capsule_3d(
                            pos,
                            rot,
                            (size.x * scale.x).abs().max(0.02),
                            (size.y * scale.y).abs().max(0.01),
                            color,
                            material,
                            (16, 28),
                        );
                    }
                    RenderPrimitive::Plane => {
                        let eff_ns = if explicit_normal.is_some() {
                            ent.normal_scale
                        } else {
                            0.0
                        };
                        let mat_key = MaterialKey::new(
                            explicit_albedo,
                            explicit_normal,
                            explicit_mr,
                            eff_ns,
                            ent.emissive,
                        );
                        let bi = get_batch(&mut batches, &mut batch_index, mat_key, false);
                        batches[bi].append_plane_3d(pos, size.x.max(10.0), color, material);
                    }
                }
            }
        }
    }

    // Render deterministic particles last (camera-facing glowing billboards in 3D, unlit quads in 2D).
    if !snapshot.particles.is_empty() {
        let bi = get_batch(
            &mut batches,
            &mut batch_index,
            MaterialKey::default(),
            false,
        );
        let batch = &mut batches[bi];
        match snapshot.mode {
            PhysicsMode::Mode2D => {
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
                let eye = Vec3::from_array(camera.position);
                let target = Vec3::from_array(camera.target);
                let forward = (target - eye).normalize_or(-Vec3::Z);
                let up_hint = Vec3::from_array(camera.up).normalize_or(Vec3::Y);
                let right = forward.cross(up_hint).normalize_or(Vec3::X);
                let cam_up = right.cross(forward).normalize_or(Vec3::Y);
                for p in &snapshot.particles {
                    let hs = (p.size * 0.5).max(0.01);
                    batch.append_billboard_3d(
                        Vec3::from_array(p.position),
                        right,
                        cam_up,
                        hs,
                        p.color,
                    );
                }
            }
        }
    }

    Ok(BuiltScene {
        batches,
        instanced_batches,
        pending_textures,
        pending_static_meshes,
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
            id,
            name: name.into(),
            tags: vec![],
            position,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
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
            cast_shadow: false,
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
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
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
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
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
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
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
    {{ "translation": [0, 0.8, 0] }}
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
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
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
        };

        let base_snap = WorldSnapshot {
            scene_name: "m4-render".into(),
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
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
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
        });
        lit_snap.particles.push(ParticleSnapshot {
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
            debug_lines: vec![],
            hud: vec![HudItem::Text {
                x: 0.05,
                y: 0.05,
                text: "HDR".into(),
                scale: 1.5,
                color: [0.2, 1.0, 0.3, 1.0],
            }],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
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
            }],
            entities: vec![floor],
            tile_visuals: vec![],
            particles: vec![],
            debug_lines: vec![DebugLine {
                start: [-2.0, 1.0, 0.0],
                end: [2.0, 1.0, 0.0],
                color: [0.1, 1.0, 0.2, 1.0],
            }],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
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
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            logs: vec![],
        };
        let px = renderer
            .render_to_rgba(&snap, &cam, 240, 160, Some(&glb_root))
            .unwrap();
        assert!(
            !renderer.core.static_meshes.is_empty(),
            "static glTF mesh must be cached in retained GPU buffers"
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
}
