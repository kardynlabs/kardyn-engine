//! One game per host. Platform callbacks are serialized on the main thread.
//! Detaching a view drops all GPU resources, leaving the simulation intact.
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

use anyhow::{Result, ensure};
use kardyn_audio::LiveAudioMixer;
use kardyn_core::touch::{Touch, TouchInput, Viewport};
use kardyn_core::{
    HudItem, InputState,
    menu::{Action, Menu, MenuSpec, Widget},
};
use kardyn_render::mobile::MobileRenderer;
use kardyn_runtime::Simulation;
use std::path::Path;

#[derive(Default)]
struct Clock {
    last: Option<u64>,
    carry: f64,
}

impl Clock {
    fn advance(&mut self, nanos: u64) {
        let previous = self.last.replace(nanos).unwrap_or(nanos);
        self.carry += nanos.saturating_sub(previous).min(100_000_000) as f64 * 1.0e-9;
    }
}

pub struct Game {
    sim: Simulation,
    mixer: LiveAudioMixer,
    pause: Option<Menu>,
    menu_input: InputState,
    display: Option<Display>,
    clock: Clock,
    controls: TouchInput,
    tick: u64,
}

struct Display {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: MobileRenderer,
    size: [u32; 2],
    // The native window must outlive the swap chain.
    #[cfg(target_os = "android")]
    _window: android::Window,
}

impl Game {
    pub fn load(scene: &Path) -> Result<Self> {
        let mut sim = Simulation::from_scene_file(scene)?;
        let mut mixer = LiveAudioMixer::new(48_000);
        mixer.load_clips(&sim.audio_clips(), Some(sim.base_dir()))?;
        for event in sim.drain_live_audio() {
            mixer.trigger(&event);
        }
        let mut controls = TouchInput::default();
        controls.set_menu(sim.has_menu());
        Ok(Self {
            sim,
            mixer,
            pause: None,
            menu_input: InputState::new(),
            display: None,
            clock: Clock::default(),
            controls,
            tick: 0,
        })
    }

    pub fn suspend(&mut self) {
        self.display = None;
        self.clock = Clock::default();
        self.cancel();
    }

    pub fn mix(&mut self, samples: &mut [i16]) {
        if self.pause.is_some() {
            samples.fill(0);
        } else {
            self.mixer.render_stereo_i16(samples);
        }
    }

    pub fn touch(&mut self, touch: Touch) {
        if self.display.is_some() {
            self.controls.event(touch);
        }
    }

    pub fn cancel(&mut self) {
        self.controls.cancel_all();
        self.menu_input = InputState::new();
    }

    /// # Safety
    /// The host must retain the supplied view through suspend. Android transfers
    /// its acquired native window reference to the display on success.
    pub unsafe fn attach(
        &mut self,
        viewport: Viewport,
        backend: wgpu::Backends,
        target: wgpu::SurfaceTargetUnsafe,
        #[cfg(target_os = "android")] window: android::Window,
    ) -> Result<()> {
        self.suspend();
        ensure!(viewport.controls().is_some(), "Invalid mobile viewport");
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backend;
        let instance = wgpu::Instance::new(descriptor);
        // SAFETY: The platform host retains the surface owner until suspend.
        let surface = unsafe { instance.create_surface_unsafe(target)? };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))?;
        let available = adapter.limits();
        let limits = if self.sim.render_snapshot().mode == kardyn_core::PhysicsMode::Mode3D {
            ensure!(
                adapter.get_downlevel_capabilities().is_webgpu_compliant(),
                "3D needs a WebGPU capable adapter"
            );
            wgpu::Limits::default()
        } else {
            wgpu::Limits::downlevel_webgl2_defaults()
        }
        .using_resolution(available.clone())
        .using_alignment(available.clone());
        ensure!(
            limits.check_limits(&available)
                && viewport.width.max(viewport.height) <= available.max_texture_dimension_2d,
            "Insufficient graphics limits"
        );
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: limits,
                ..Default::default()
            }))?;
        let mut config = surface
            .get_default_config(&adapter, viewport.width, viewport.height)
            .ok_or_else(|| anyhow::anyhow!("No mobile surface format"))?;
        if let Some(srgb) = surface
            .get_capabilities(&adapter)
            .formats
            .into_iter()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                )
            })
        {
            config.format = srgb;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);
        let renderer = MobileRenderer::new(device.clone(), queue.clone(), config.format);
        self.controls.resize(viewport);
        self.display = Some(Display {
            surface,
            device,
            queue,
            renderer,
            size: [viewport.width, viewport.height],
            #[cfg(target_os = "android")]
            _window: window,
        });
        Ok(())
    }

    fn advance(&mut self, nanos: u64) -> Result<()> {
        self.clock.advance(nanos);
        for _ in 0..6 {
            let dt = f64::from(self.sim.fixed_dt());
            if self.clock.carry < dt {
                return Ok(());
            }
            self.clock.carry -= dt;
            if self.controls.take_pause() {
                self.controls.set_menu(true);
                self.pause = Menu::new(MenuSpec {
                    width: 288,
                    height: 168,
                    pause: true,
                    root: Widget::Flex {
                        row: false,
                        gap: 12,
                        weights: vec![],
                        children: vec![
                            Widget::Label {
                                text: "Paused".into(),
                                size: 24,
                            },
                            Widget::Button {
                                id: "resume".into(),
                                text: "Resume".into(),
                            },
                        ],
                    },
                });
            }
            let f = self.controls.frame(self.tick + 1);
            if let Some(menu) = &mut self.pause {
                self.menu_input
                    .advance_full(f.keys_down, f.axes, f.mouse_pos, f.scroll_delta);
                if matches!(menu.update(&self.menu_input), Some(Action::Press { .. })) {
                    self.pause = None;
                    self.controls.set_menu(false);
                    self.menu_input = InputState::new();
                    self.clock.carry = 0.;
                    return Ok(());
                }
                continue;
            }
            self.sim
                .step_once_with_full_input(f.keys_down, f.axes, f.mouse_pos, f.scroll_delta)?;
            self.controls.set_menu(self.sim.has_menu());
            if self.sim.take_scene_transitioned() {
                self.mixer
                    .load_clips(&self.sim.audio_clips(), Some(self.sim.base_dir()))?;
            }
            for event in self.sim.drain_live_audio() {
                self.mixer.trigger(&event);
            }
            self.tick += 1;
        }
        self.clock.carry %= f64::from(self.sim.fixed_dt());
        Ok(())
    }

    /// Returns the simulation tick, -1 for surface loss, -2 on fatal error
    /// in the platform wrapper, or -3 when the compositor skipped this frame.
    pub fn frame(&mut self, nanos: u64) -> Result<i64> {
        if self.display.is_none() {
            return Ok(-1);
        }
        self.advance(nanos)?;
        let display = self.display.as_mut().unwrap();
        let frame = match display.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                return Ok(-1);
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(-3);
            }
            wgpu::CurrentSurfaceTexture::Validation => anyhow::bail!("Surface validation failed"),
        };
        let view = frame.texture.create_view(&Default::default());
        let mut scene = self.sim.render_snapshot();
        if let Some(menu) = &self.pause {
            scene.hud.push(HudItem::Menu {
                state: Box::new(menu.clone()),
            });
        }
        self.controls.draw(&mut scene.hud);
        display
            .renderer
            .render(&view, display.size, &scene, self.sim.base_dir())?;
        display.queue.present(frame);
        let _ = display.device.poll(wgpu::PollType::Poll);
        Ok(self.tick as i64)
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn event(game: &mut Game, id: u64, phase: i32, x: f32, y: f32) {
    use kardyn_core::touch::Phase;
    let phase = match phase {
        0 => Phase::Down,
        1 => Phase::Move,
        2 => Phase::Up,
        3 => Phase::Cancel,
        _ => return game.cancel(),
    };
    game.touch(Touch {
        id,
        phase,
        position: [x, y],
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suspend_discards_time_without_resetting_game() {
        let mut game = Game::load(Path::new("../../examples/bounce-2d/scene.toml")).unwrap();
        game.advance(0).unwrap();
        game.advance(1_000_000_000).unwrap();
        let tick = game.tick;
        assert!((1..=6).contains(&tick));
        game.suspend();
        assert_eq!(game.frame(50_000_000_000).unwrap(), -1);
        game.advance(70_000_000_000).unwrap();
        assert_eq!(game.tick, tick);
        game.advance(70_020_000_000).unwrap();
        assert_eq!(game.tick, tick + 1);
    }

    #[test]
    fn platformer_jump_and_run_together_then_cancel() {
        use kardyn_core::touch::Phase;
        let mut game = Game::load(Path::new("../../examples/platformer-2d/scene.toml")).unwrap();
        let screen = Viewport {
            width: 2160,
            height: 1080,
            scale: 2.5,
            insets: [40., 60., 40., 10.],
        };
        let ui = screen.controls().unwrap();
        game.controls.resize(screen);
        let mut now = 0;
        let advance = |game: &mut Game, time: &mut u64, n| {
            for _ in 0..n {
                *time += 16_666_669;
                game.advance(*time).unwrap();
            }
        };
        let player = |game: &Game| {
            game.sim
                .snapshot()
                .entities
                .into_iter()
                .find(|e| e.name == "player")
                .unwrap()
                .position
        };
        advance(&mut game, &mut now, 55);
        let start = player(&game);
        game.controls.event(Touch {
            id: 8,
            phase: Phase::Down,
            position: [ui.stick.x + ui.radius * 0.95, ui.stick.y],
        });
        game.controls.event(Touch {
            id: 4,
            phase: Phase::Down,
            position: ui.button.to_array(),
        });
        advance(&mut game, &mut now, 12);
        let mid = player(&game);
        let mut pcm = [0; 4096];
        game.mix(&mut pcm);
        assert!(pcm.iter().any(|&x| x != 0), "jump sound");
        assert!(
            mid[0] > start[0] + 0.3 && mid[1] > start[1] + 0.5,
            "{start:?} {mid:?}"
        );
        game.suspend();
        advance(&mut game, &mut now, 70);
        let end = player(&game);
        assert!(
            (start[1] - end[1]).abs() < 0.1 && end[0] < mid[0] + 0.6,
            "{end:?}"
        );
    }

    #[test]
    fn quick_pause_freezes_ticks_and_resumes_inside_safe_area() {
        use kardyn_core::touch::Phase;
        let mut game = Game::load(Path::new("../../examples/platformer-2d/scene.toml")).unwrap();
        let view = Viewport {
            width: 1080,
            height: 2160,
            scale: 3.,
            insets: [100., 240., 20., 0.],
        };
        game.controls.resize(view);
        let tap = |game: &mut Game, position| {
            for phase in [Phase::Down, Phase::Up] {
                game.controls.event(Touch {
                    id: 8,
                    phase,
                    position,
                });
            }
        };
        game.advance(0).unwrap();
        tap(&mut game, view.controls().unwrap().pause.to_array());
        game.advance(50_000_000).unwrap();
        game.suspend();
        game.advance(500_000_000).unwrap();
        game.advance(550_000_000).unwrap();
        assert_eq!(game.tick, 0);
        let layout = game.pause.as_ref().unwrap().layout(view.width, view.height);
        let button = layout.cells.last().unwrap().bounds;
        assert_eq!(button.x + button.w / 2., 580.);
        tap(&mut game, [580., 1299.]);
        game.advance(580_000_000).unwrap();
        assert!(game.pause.is_none());
        game.advance(600_000_000).unwrap();
        assert_eq!(game.tick, 1);
    }

    #[test]
    fn portable_pass_draws_platformer_at_downlevel_limits() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_alignment(adapter.limits()),
            ..Default::default()
        }))
        .unwrap();
        let mut game = Game::load(Path::new("../../examples/platformer-2d/scene.toml")).unwrap();
        let mut scene = game.sim.render_snapshot();
        game.controls.resize(Viewport {
            width: 512,
            height: 256,
            scale: 1.,
            insets: [0.; 4],
        });
        game.controls.draw(&mut scene.hud);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let size = wgpu::Extent3d {
            width: 512,
            height: 256,
            depth_or_array_layers: 1,
        };
        let out = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            format,
            dimension: wgpu::TextureDimension::D2,
            mip_level_count: 1,
            sample_count: 1,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mut renderer = MobileRenderer::new(device.clone(), queue.clone(), format);
        renderer
            .render(
                &out.create_view(&Default::default()),
                [512, 256],
                &scene,
                game.sim.base_dir(),
            )
            .unwrap();
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 512 * 256 * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            out.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(2048),
                    rows_per_image: None,
                },
            },
            size,
        );
        queue.submit(Some(encoder.finish()));
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let image = slice.get_mapped_range().unwrap();
        let unique = |row: &[u8]| {
            row.as_chunks::<4>()
                .0
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        };
        // The middle strip contains the background and untinted, hard-edged atlas art.
        // Interpolating between its texels creates hundreds of intermediate colors.
        let (_, atlas) = kardyn_render::AssetCache::new()
            .load_png(&game.sim.base_dir().join("assets/atlas.png"))
            .unwrap();
        let colors = unique(&image[2048 * 64..2048 * 160]);
        assert!(colors > 8, "sprite atlas");
        assert!(
            colors <= unique(&atlas.pixels) + 1,
            "blurred atlas ({colors} colors)"
        );
        assert!(unique(&image[2048 * 160..]) > 8, "touch overlay");
    }
}
