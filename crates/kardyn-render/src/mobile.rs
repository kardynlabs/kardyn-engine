//! Mobile 2D shares the native scene batcher and font atlas. One color pass,
//! one sampled texture per draw, no depth, storage buffers or shadow targets.
use super::*;

pub struct MobileRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    flat: Option<Flat>,
    spatial: Option<Box<RenderCore>>,
}

impl MobileRenderer {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self {
            device,
            queue,
            format,
            flat: None,
            spatial: None,
        }
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Initialize or resize the active pipeline set ahead of the first frame so
    /// reattaching a surface does not stall the frame loop on shader or target setup.
    pub fn prepare(&mut self, mode: PhysicsMode, size: [u32; 2]) -> Result<(), RenderError> {
        if size[0] == 0 || size[1] == 0 {
            return Err(RenderError::InvalidDimensions(size[0], size[1]));
        }
        match mode {
            PhysicsMode::Mode2D => {
                self.spatial = None;
                self.flat
                    .get_or_insert_with(|| Flat::new(&self.device, &self.queue, self.format));
            }
            PhysicsMode::Mode3D => {
                if !wgpu::Limits::default().check_limits(&self.device.limits()) {
                    return Err(RenderError::Device(
                        "3D requires the standard WebGPU limits".into(),
                    ));
                }
                self.flat = None;
                let core = self.spatial.get_or_insert_with(|| {
                    Box::new(RenderCore::new(
                        self.device.clone(),
                        self.queue.clone(),
                        self.format,
                    ))
                });
                core.ensure_msaa_targets(size[0], size[1]);
            }
        }
        Ok(())
    }

    pub fn render(
        &mut self,
        view: &wgpu::TextureView,
        size: [u32; 2],
        scene: &WorldSnapshot,
        root: &Path,
    ) -> Result<(), RenderError> {
        self.prepare(scene.mode, size)?;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        match scene.mode {
            PhysicsMode::Mode2D => {
                self.flat
                    .as_mut()
                    .unwrap()
                    .draw(&mut encoder, view, size, scene, root)?;
            }
            PhysicsMode::Mode3D => {
                self.spatial.as_mut().unwrap().render_into_view(
                    &mut encoder,
                    view,
                    size[0],
                    size[1],
                    scene,
                    &scene.camera,
                    Some(root),
                )?;
            }
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }
}

struct Flat {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    atlas: FontAtlas,
    font_stamp: Option<assets::AssetStamp>,
    font: wgpu::BindGroup,
    white: wgpu::BindGroup,
    textures: HashMap<String, (u64, wgpu::BindGroup)>,
    assets: AssetCache,
    buffer: DynamicBatchBuffer,
}

fn binding(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    view: &wgpu::TextureView,
    filter: wgpu::FilterMode,
) -> wgpu::BindGroup {
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: filter,
        min_filter: filter,
        ..Default::default()
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    })
}

fn font_image(atlas: &FontAtlas) -> RgbaImage {
    RgbaImage {
        width: atlas.width,
        height: atlas.height,
        pixels: atlas
            .pixels
            .iter()
            .flat_map(|&a| [255, 255, 255, a])
            .collect(),
    }
}

impl Flat {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("mobile.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mobile 2D"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<HudVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0=>Float32x2,1=>Float32x4,2=>Float32x2],
                })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            depth_stencil: None,
            multiview_mask: None,
            cache: None,
        });
        let atlas = FontAtlas::embedded_default();
        let upload = |image| {
            binding(
                device,
                &pipeline,
                &upload_texture_view(
                    device,
                    queue,
                    "mobile atlas",
                    &image,
                    wgpu::TextureFormat::Rgba8Unorm,
                ),
                wgpu::FilterMode::Linear,
            )
        };
        let font = upload(font_image(&atlas));
        let white = upload(RgbaImage {
            width: 1,
            height: 1,
            pixels: vec![255; 4],
        });
        Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            atlas,
            font_stamp: None,
            font,
            white,
            textures: HashMap::new(),
            assets: AssetCache::new(),
            buffer: DynamicBatchBuffer::new(device, 4096, 2048),
        }
    }

    fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        size: [u32; 2],
        scene: &WorldSnapshot,
        root: &Path,
    ) -> Result<(), RenderError> {
        if let Some((atlas, stamp)) =
            changed_font(scene.font.as_deref(), Some(root), self.font_stamp.as_ref())?
        {
            let view = upload_texture_view(
                &self.device,
                &self.queue,
                "mobile font",
                &font_image(&atlas),
                wgpu::TextureFormat::Rgba8Unorm,
            );
            self.font = binding(
                &self.device,
                &self.pipeline,
                &view,
                wgpu::FilterMode::Linear,
            );
            self.atlas = atlas;
            self.font_stamp = stamp;
        }
        let [w, h] = size;
        let vp = build_view_proj(scene.mode, &scene.camera, w as f32 / h as f32);
        let built = build_scene_batches(
            scene,
            &scene.camera,
            size,
            FrameViews {
                frusta: &[None, None, None, None],
                mirror: None,
                occluders: &[],
            },
            Some(root),
            &mut self.assets,
            &Default::default(),
        )?;
        for (key, srgb, stamp, image) in built.pending_textures {
            if !srgb || self.textures.get(&key).is_some_and(|(s, _)| *s == stamp) {
                continue;
            }
            let tex = match image {
                MaterialImage::Rgba(img) => upload_texture_view(
                    &self.device,
                    &self.queue,
                    &key,
                    &img,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                ),
                MaterialImage::Bc7(img) => img.upload(&self.device, &self.queue, &key)?,
            };
            // Match desktop sprite sampling. Blending neighbors also leaks adjacent atlas cells.
            let group = binding(
                &self.device,
                &self.pipeline,
                &tex,
                wgpu::FilterMode::Nearest,
            );
            self.textures.insert(key, (stamp, group));
        }
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut draws = Vec::new();
        for batch in built
            .opaque_batches
            .into_iter()
            .chain(built.transparent_batches.into_iter().map(|(_, b)| b))
        {
            let base = vertices.len() as u32;
            let start = indices.len() as u32;
            vertices.extend(batch.vertices.iter().map(|v| HudVertex {
                pos_ndc: vp.transform_point3(v.position.into()).truncate().to_array(),
                color: v.color,
                uv: v.uv,
            }));
            indices.extend(batch.indices.iter().map(|i| base + i));
            let texture = batch
                .material_key
                .albedo_key
                .as_ref()
                .and_then(|k| self.textures.get(k))
                .map_or(&self.white, |(_, bg)| bg);
            draws.push((start..indices.len() as u32, texture));
        }
        let (hud, ix) = build_hud_geometry(&scene.hud, w, h, &self.atlas);
        let base = vertices.len() as u32;
        let start = indices.len() as u32;
        vertices.extend(hud);
        indices.extend(ix.iter().map(|i| base + i));
        draws.push((start..indices.len() as u32, &self.font));
        if !indices.is_empty() {
            self.buffer.upload(
                &self.device,
                &self.queue,
                bytemuck::cast_slice(&vertices),
                bytemuck::cast_slice(&indices),
            );
        }
        let [r, g, b, a] = scene.background.map(f64::from);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.buffer.vb.slice(..));
        pass.set_index_buffer(self.buffer.ib.slice(..), wgpu::IndexFormat::Uint32);
        for (range, bg) in draws {
            if !range.is_empty() {
                pass.set_bind_group(0, bg, &[]);
                pass.draw_indexed(range, 0, 0..1);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_device(limits: wgpu::Limits) -> Option<(wgpu::Device, wgpu::Queue)> {
        let mut descriptor = native_instance_descriptor();
        if cfg!(target_os = "linux") {
            descriptor
                .flags
                .insert(wgpu::InstanceFlags::DISCARD_HAL_LABELS);
        }
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        let available = adapter.limits();
        let required = limits
            .using_resolution(available.clone())
            .using_alignment(available.clone());
        if !required.check_limits(&available) {
            return None;
        }
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: required,
            ..Default::default()
        }))
        .ok()
    }

    #[test]
    fn mobile_renderer_prepare_reuses_3d_core_across_resizes() {
        let Some((device, queue)) = test_device(wgpu::Limits::default()) else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = MobileRenderer::new(device, queue, format);
        assert_eq!(renderer.format(), format);

        renderer.prepare(PhysicsMode::Mode3D, [320, 480]).unwrap();
        let first_ptr = renderer.spatial.as_deref().map(std::ptr::from_ref);
        assert!(first_ptr.is_some());
        assert_eq!(renderer.spatial.as_ref().unwrap().cached_size, (320, 480));

        // Rotating to landscape resizes targets while keeping compiled pipelines and caches.
        renderer.prepare(PhysicsMode::Mode3D, [480, 320]).unwrap();
        assert_eq!(
            renderer.spatial.as_deref().map(std::ptr::from_ref),
            first_ptr
        );
        assert_eq!(renderer.spatial.as_ref().unwrap().cached_size, (480, 320));

        // Same-size resume keeps the same core and target size.
        renderer.prepare(PhysicsMode::Mode3D, [480, 320]).unwrap();
        assert_eq!(
            renderer.spatial.as_deref().map(std::ptr::from_ref),
            first_ptr
        );
        assert_eq!(renderer.spatial.as_ref().unwrap().cached_size, (480, 320));

        assert!(matches!(
            renderer.prepare(PhysicsMode::Mode3D, [0, 320]),
            Err(RenderError::InvalidDimensions(0, 320))
        ));
        assert!(matches!(
            renderer.prepare(PhysicsMode::Mode3D, [320, 0]),
            Err(RenderError::InvalidDimensions(320, 0))
        ));
    }

    #[test]
    fn mobile_renderer_prepare_rejects_3d_at_downlevel_limits_and_reuses_2d_pipeline() {
        let Some((device, queue)) = test_device(wgpu::Limits::downlevel_webgl2_defaults()) else {
            return;
        };
        let mut renderer = MobileRenderer::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert!(matches!(
            renderer.prepare(PhysicsMode::Mode3D, [320, 240]),
            Err(RenderError::Device(_))
        ));
        renderer.prepare(PhysicsMode::Mode2D, [320, 240]).unwrap();
        let first_ptr = renderer.flat.as_ref().map(std::ptr::from_ref);
        assert!(first_ptr.is_some());

        renderer.prepare(PhysicsMode::Mode2D, [240, 320]).unwrap();
        assert_eq!(renderer.flat.as_ref().map(std::ptr::from_ref), first_ptr);
    }
}
