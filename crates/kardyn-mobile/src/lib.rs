//! One game per host. Platform callbacks are serialized on the main thread.
//! Detaching a view drops the active surface and native window while retaining
//! compatible GPU resources for fast reattach.
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

use anyhow::{Result, ensure};
use kardyn_audio::LiveAudioMixer;
use kardyn_core::touch::{Touch, TouchInput, Viewport};
use kardyn_core::{
    HudItem, InputState, PhysicsMode,
    menu::{Action, Menu, MenuSpec, Widget},
};
use kardyn_render::mobile::MobileRenderer;
use kardyn_runtime::Simulation;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
    // Drop the active presentation before the retained graphics device so the
    // swap chain unconfigures and releases the platform window safely.
    display: Option<Display>,
    graphics: Option<Graphics>,
    clock: Clock,
    controls: TouchInput,
    tick: u64,
}

struct Display {
    surface: wgpu::Surface<'static>,
    size: [u32; 2],
    reused_graphics: bool,
    presented: bool,
    // The native window must outlive the swap chain.
    #[cfg(target_os = "android")]
    _window: android::Window,
}

struct Graphics {
    backend: wgpu::Backends,
    can_3d: bool,
    renderer: MobileRenderer,
    queue: wgpu::Queue,
    device: wgpu::Device,
    adapter: wgpu::Adapter,
    instance: wgpu::Instance,
    lost: Arc<AtomicBool>,
}

impl Graphics {
    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    fn poll_and_is_lost(&self) -> bool {
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.is_lost()
    }

    fn supports_mode(&self, mode: PhysicsMode) -> bool {
        mode == PhysicsMode::Mode2D || self.can_3d
    }

    fn is_compatible(
        &self,
        backend: wgpu::Backends,
        mode: PhysicsMode,
        viewport: Viewport,
    ) -> bool {
        !self.poll_and_is_lost()
            && self.backend == backend
            && self.supports_mode(mode)
            && viewport.width.max(viewport.height) <= self.device.limits().max_texture_dimension_2d
    }
}

fn select_surface_format(
    available: &[wgpu::TextureFormat],
    retained: Option<wgpu::TextureFormat>,
) -> Option<wgpu::TextureFormat> {
    if let Some(format) = retained {
        return available.contains(&format).then_some(format);
    }
    available
        .iter()
        .copied()
        .find(|f| {
            matches!(
                f,
                wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
            )
        })
        .or_else(|| available.first().copied())
}

fn surface_loss_discards_graphics(
    graphics_lost: bool,
    reused_graphics: bool,
    presented: bool,
) -> bool {
    graphics_lost || (reused_graphics && !presented)
}

#[cfg(any(target_os = "android", test))]
fn android_backend_candidates(
    force_gles: bool,
    retained: Option<wgpu::Backends>,
) -> &'static [(i32, wgpu::Backends)] {
    const GLES_ONLY: &[(i32, wgpu::Backends)] = &[(2, wgpu::Backends::GL)];
    const VULKAN_FIRST: &[(i32, wgpu::Backends)] =
        &[(1, wgpu::Backends::VULKAN), (2, wgpu::Backends::GL)];
    const GLES_FIRST: &[(i32, wgpu::Backends)] =
        &[(2, wgpu::Backends::GL), (1, wgpu::Backends::VULKAN)];

    if force_gles {
        GLES_ONLY
    } else if retained == Some(wgpu::Backends::GL) {
        GLES_FIRST
    } else {
        VULKAN_FIRST
    }
}

fn clone_surface_target(target: &wgpu::SurfaceTargetUnsafe) -> Option<wgpu::SurfaceTargetUnsafe> {
    match *target {
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle,
            raw_window_handle,
        } => Some(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle,
            raw_window_handle,
        }),
        #[cfg(target_vendor = "apple")]
        wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer) => {
            Some(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
        }
        _ => None,
    }
}

fn install_device_handlers(device: &wgpu::Device) -> Arc<AtomicBool> {
    let lost = Arc::new(AtomicBool::new(false));
    let lost_cb = Arc::clone(&lost);
    device.set_device_lost_callback(move |_reason, _message| {
        lost_cb.store(true, Ordering::Release);
    });
    let error_cb = Arc::clone(&lost);
    device.on_uncaptured_error(Arc::new(move |error| {
        error_cb.store(true, Ordering::Release);
        #[cfg(target_os = "android")]
        android::log_error(anyhow::anyhow!("{error}"));
        #[cfg(not(target_os = "android"))]
        let _ = error;
    }));
    lost
}

fn surface_config(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
    viewport: Viewport,
    retained_format: Option<wgpu::TextureFormat>,
) -> Result<wgpu::SurfaceConfiguration> {
    let mut config = surface
        .get_default_config(adapter, viewport.width, viewport.height)
        .ok_or_else(|| anyhow::anyhow!("No mobile surface format"))?;
    let caps = surface.get_capabilities(adapter);
    let format = select_surface_format(&caps.formats, retained_format)
        .ok_or_else(|| anyhow::anyhow!("Incompatible mobile surface format"))?;
    config.format = format;
    config.present_mode = wgpu::PresentMode::AutoVsync;
    Ok(config)
}

fn configure_surface(
    device: &wgpu::Device,
    surface: &wgpu::Surface<'_>,
    config: &wgpu::SurfaceConfiguration,
    lost: &AtomicBool,
) -> Result<()> {
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    surface.configure(device, config);
    let internal_err = pollster::block_on(internal.pop());
    let oom_err = pollster::block_on(oom.pop());
    let validation_err = pollster::block_on(validation.pop());
    if let Some(err) = internal_err.or(oom_err).or(validation_err) {
        anyhow::bail!("Surface configuration failed: {err}");
    }
    ensure!(!lost.load(Ordering::Acquire), "Graphics device was lost");
    Ok(())
}

fn prepare_renderer(
    device: &wgpu::Device,
    renderer: &mut MobileRenderer,
    mode: PhysicsMode,
    size: [u32; 2],
    lost: &AtomicBool,
) -> Result<()> {
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let result = renderer.prepare(mode, size);
    let internal_err = pollster::block_on(internal.pop());
    let oom_err = pollster::block_on(oom.pop());
    let validation_err = pollster::block_on(validation.pop());
    result?;
    if let Some(err) = internal_err.or(oom_err).or(validation_err) {
        anyhow::bail!("Renderer preparation failed: {err}");
    }
    ensure!(!lost.load(Ordering::Acquire), "Graphics device was lost");
    Ok(())
}

unsafe fn try_attach_warm(
    graphics: &mut Graphics,
    viewport: Viewport,
    mode: PhysicsMode,
    target: wgpu::SurfaceTargetUnsafe,
) -> Result<wgpu::Surface<'static>> {
    // SAFETY: Caller retains the underlying window handle until the returned
    // surface is dropped.
    let surface = unsafe { graphics.instance.create_surface_unsafe(target)? };
    ensure!(
        graphics.adapter.is_surface_supported(&surface)
            && graphics.device.is_surface_supported(&surface),
        "Retained graphics device does not support the new surface"
    );
    let config = surface_config(
        &surface,
        &graphics.adapter,
        viewport,
        Some(graphics.renderer.format()),
    )?;
    configure_surface(&graphics.device, &surface, &config, &graphics.lost)?;
    prepare_renderer(
        &graphics.device,
        &mut graphics.renderer,
        mode,
        [viewport.width, viewport.height],
        &graphics.lost,
    )?;
    Ok(surface)
}

unsafe fn attach_cold(
    viewport: Viewport,
    backend: wgpu::Backends,
    mode: PhysicsMode,
    target: wgpu::SurfaceTargetUnsafe,
) -> Result<(Graphics, wgpu::Surface<'static>)> {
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
    let webgpu_compliant = adapter.get_downlevel_capabilities().is_webgpu_compliant();
    let limits = if mode == PhysicsMode::Mode3D {
        ensure!(webgpu_compliant, "3D needs a WebGPU capable adapter");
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
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits,
        ..Default::default()
    }))?;
    let lost = install_device_handlers(&device);
    let config = surface_config(&surface, &adapter, viewport, None)?;
    configure_surface(&device, &surface, &config, &lost)?;
    let mut renderer = MobileRenderer::new(device.clone(), queue.clone(), config.format);
    prepare_renderer(
        &device,
        &mut renderer,
        mode,
        [viewport.width, viewport.height],
        &lost,
    )?;
    let can_3d = webgpu_compliant && wgpu::Limits::default().check_limits(&device.limits());
    Ok((
        Graphics {
            backend,
            can_3d,
            renderer,
            queue,
            device,
            adapter,
            instance,
            lost,
        },
        surface,
    ))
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
            graphics: None,
            clock: Clock::default(),
            controls,
            tick: 0,
        })
    }

    pub fn suspend(&mut self) {
        self.display = None;
        if self.graphics.as_ref().is_some_and(Graphics::is_lost) {
            self.graphics = None;
        }
        self.clock = Clock::default();
        self.cancel();
    }

    fn discard_graphics(&mut self) {
        self.display = None;
        self.graphics = None;
    }

    #[cfg(any(target_os = "android", test))]
    fn retained_backend(&self) -> Option<wgpu::Backends> {
        let mode = self.sim.render_snapshot().mode;
        self.graphics
            .as_ref()
            .filter(|g| !g.poll_and_is_lost() && g.supports_mode(mode))
            .map(|g| g.backend)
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
        let mode = self.sim.render_snapshot().mode;
        let size = [viewport.width, viewport.height];

        if let Some(warm_target) = clone_surface_target(&target)
            && let Some(graphics) = self.graphics.as_mut()
            && graphics.is_compatible(backend, mode, viewport)
        {
            match unsafe { try_attach_warm(graphics, viewport, mode, warm_target) } {
                Ok(surface) => {
                    self.controls.resize(viewport);
                    self.display = Some(Display {
                        surface,
                        size,
                        reused_graphics: true,
                        presented: false,
                        #[cfg(target_os = "android")]
                        _window: window,
                    });
                    return Ok(());
                }
                Err(error) => {
                    #[cfg(target_os = "android")]
                    android::log_error(
                        error.context("Warm graphics reattach failed; falling back to cold init"),
                    );
                    #[cfg(not(target_os = "android"))]
                    let _ = error;
                }
            }
        }

        // Release incompatible or lost GPU state before cold initialization so
        // two devices or contexts are never live at once.
        self.graphics = None;
        let (graphics, surface) = unsafe { attach_cold(viewport, backend, mode, target)? };
        self.controls.resize(viewport);
        self.graphics = Some(graphics);
        self.display = Some(Display {
            surface,
            size,
            reused_graphics: false,
            presented: false,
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
        if self.display.is_none() || self.graphics.is_none() {
            return Ok(-1);
        }
        if self.graphics.as_ref().is_some_and(Graphics::is_lost) {
            self.discard_graphics();
            return Ok(-1);
        }
        self.advance(nanos)?;
        let (size, reused_graphics, presented, current) = {
            let display = self.display.as_ref().unwrap();
            (
                display.size,
                display.reused_graphics,
                display.presented,
                display.surface.get_current_texture(),
            )
        };
        let frame = match current {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let lost = self.graphics.as_ref().is_none_or(Graphics::is_lost);
                if surface_loss_discards_graphics(lost, reused_graphics, presented) {
                    self.discard_graphics();
                }
                return Ok(-1);
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(-3);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                let lost = self.graphics.as_ref().is_none_or(Graphics::is_lost);
                if surface_loss_discards_graphics(lost, reused_graphics, presented) {
                    self.discard_graphics();
                    return Ok(-1);
                }
                anyhow::bail!("Surface validation failed");
            }
        };
        let mut scene = self.sim.render_snapshot();
        if let Some(menu) = &self.pause {
            scene.hud.push(HudItem::Menu {
                state: Box::new(menu.clone()),
            });
        }
        self.controls.draw(&mut scene.hud);
        if !self
            .graphics
            .as_ref()
            .is_some_and(|g| g.supports_mode(scene.mode))
        {
            drop(frame);
            self.discard_graphics();
            return Ok(-1);
        }
        let view = frame.texture.create_view(&Default::default());
        let render_result = self.graphics.as_mut().unwrap().renderer.render(
            &view,
            size,
            &scene,
            self.sim.base_dir(),
        );
        drop(view);
        if let Err(err) = render_result {
            drop(frame);
            if self.graphics.as_ref().is_none_or(Graphics::is_lost) {
                self.discard_graphics();
                return Ok(-1);
            }
            return Err(err.into());
        }
        let lost_after_present = {
            let graphics = self.graphics.as_ref().unwrap();
            graphics.queue.present(frame);
            graphics.poll_and_is_lost()
        };
        if lost_after_present {
            self.discard_graphics();
            return Ok(-1);
        }
        if let Some(display) = self.display.as_mut() {
            display.presented = true;
        }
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

    struct GpuTestGuard {
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    fn lock_gpu_test() -> GpuTestGuard {
        // Serialize Vulkan instance enumeration and device initialization
        // across unit tests. With multiple Linux Mesa ICDs installed,
        // vkEnumeratePhysicalDevices removes zero-device ICDs without holding
        // the Vulkan loader's global instance list lock, racing with
        // loader_get_icd_and_device in vkGetDeviceProcAddr and
        // vkSetDebugUtilsObjectNameEXT.
        static GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        GpuTestGuard {
            _guard: GPU_TEST_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        }
    }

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
        let _gpu_lock = lock_gpu_test();
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY;
        if cfg!(target_os = "linux") {
            descriptor
                .flags
                .insert(wgpu::InstanceFlags::DISCARD_HAL_LABELS);
        }
        let instance = wgpu::Instance::new(descriptor);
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

    fn headless_graphics(
        _gpu_lock: &GpuTestGuard,
        mode: PhysicsMode,
        backend: wgpu::Backends,
        size: [u32; 2],
    ) -> Option<Graphics> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backend;
        if cfg!(target_os = "linux") {
            descriptor
                .flags
                .insert(wgpu::InstanceFlags::DISCARD_HAL_LABELS);
        }
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .ok()?;
        let available = adapter.limits();
        let webgpu_compliant = adapter.get_downlevel_capabilities().is_webgpu_compliant();
        let limits = if mode == PhysicsMode::Mode3D {
            if !webgpu_compliant {
                return None;
            }
            wgpu::Limits::default()
        } else {
            wgpu::Limits::downlevel_webgl2_defaults()
        }
        .using_resolution(available.clone())
        .using_alignment(available.clone());
        if !limits.check_limits(&available) {
            return None;
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))
        .ok()?;
        let lost = install_device_handlers(&device);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = MobileRenderer::new(device.clone(), queue.clone(), format);
        prepare_renderer(&device, &mut renderer, mode, size, &lost)
            .expect("a supported test device must initialize the mobile renderer");
        let can_3d = webgpu_compliant && wgpu::Limits::default().check_limits(&device.limits());
        Some(Graphics {
            backend,
            can_3d,
            renderer,
            queue,
            device,
            adapter,
            instance,
            lost,
        })
    }

    fn render_offscreen_unique_colors(game: &mut Game, size: [u32; 2]) -> usize {
        let graphics = game.graphics.as_mut().unwrap();
        let [w, h] = size;
        let extent = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let out = graphics.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            format: graphics.renderer.format(),
            dimension: wgpu::TextureDimension::D2,
            mip_level_count: 1,
            sample_count: 1,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mut scene = game.sim.render_snapshot();
        if let Some(menu) = &game.pause {
            scene.hud.push(HudItem::Menu {
                state: Box::new(menu.clone()),
            });
        }
        game.controls.draw(&mut scene.hud);
        graphics
            .renderer
            .render(
                &out.create_view(&Default::default()),
                size,
                &scene,
                game.sim.base_dir(),
            )
            .unwrap();
        let row_bytes = (w * 4).div_ceil(256) * 256;
        let buf = graphics.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row_bytes) * u64::from(h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = graphics.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            out.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: None,
                },
            },
            extent,
        );
        graphics.queue.submit(Some(encoder.finish()));
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
        graphics
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        let mapped = slice.get_mapped_range().unwrap();
        let mut colors = std::collections::BTreeSet::new();
        for row in mapped.chunks(row_bytes as usize) {
            for px in row[..(w as usize * 4)].as_chunks::<4>().0 {
                colors.insert(*px);
            }
        }
        colors.len()
    }

    #[test]
    fn surface_format_selection_reuses_compatible_and_rejects_incompatible() {
        use wgpu::TextureFormat;

        // Cold selection prefers sRGB formats, then falls back to the first format.
        assert_eq!(
            select_surface_format(
                &[TextureFormat::Rgba8Unorm, TextureFormat::Bgra8UnormSrgb],
                None
            ),
            Some(TextureFormat::Bgra8UnormSrgb)
        );
        assert_eq!(
            select_surface_format(&[TextureFormat::Rgba8Unorm], None),
            Some(TextureFormat::Rgba8Unorm)
        );
        assert_eq!(select_surface_format(&[], None), None);

        // Warm reuse accepts the retained format even if it is not first.
        assert_eq!(
            select_surface_format(
                &[TextureFormat::Bgra8UnormSrgb, TextureFormat::Rgba8UnormSrgb],
                Some(TextureFormat::Rgba8UnormSrgb)
            ),
            Some(TextureFormat::Rgba8UnormSrgb)
        );
        // Missing retained format rejects warm reuse so cold fallback can rebuild pipelines.
        assert_eq!(
            select_surface_format(
                &[TextureFormat::Bgra8UnormSrgb],
                Some(TextureFormat::Rgba8UnormSrgb)
            ),
            None
        );
    }

    #[test]
    fn android_backend_candidates_preserve_gles_fallback_and_forced_gles() {
        assert_eq!(
            android_backend_candidates(true, None),
            &[(2, wgpu::Backends::GL)]
        );
        assert_eq!(
            android_backend_candidates(true, Some(wgpu::Backends::VULKAN)),
            &[(2, wgpu::Backends::GL)]
        );
        assert_eq!(
            android_backend_candidates(false, None),
            &[(1, wgpu::Backends::VULKAN), (2, wgpu::Backends::GL)]
        );
        assert_eq!(
            android_backend_candidates(false, Some(wgpu::Backends::VULKAN)),
            &[(1, wgpu::Backends::VULKAN), (2, wgpu::Backends::GL)]
        );
        assert_eq!(
            android_backend_candidates(false, Some(wgpu::Backends::GL)),
            &[(2, wgpu::Backends::GL), (1, wgpu::Backends::VULKAN)]
        );
    }

    #[test]
    fn surface_loss_policy_retains_healthy_and_falls_back_on_unpresented_warm_loss() {
        // Normal transient surface loss after a presented frame keeps the retained device.
        assert!(!surface_loss_discards_graphics(false, true, true));
        assert!(!surface_loss_discards_graphics(false, false, true));
        assert!(!surface_loss_discards_graphics(false, false, false));
        // Lost device always forces cold fallback.
        assert!(surface_loss_discards_graphics(true, true, true));
        assert!(surface_loss_discards_graphics(true, false, false));
        // Warm reattach that immediately loses the surface before presenting once forces cold fallback.
        assert!(surface_loss_discards_graphics(false, true, false));
    }

    #[test]
    fn clone_surface_target_preserves_raw_handles() {
        use std::ptr::NonNull;
        use wgpu::rwh::{AndroidDisplayHandle, AndroidNdkWindowHandle};

        let mut sentinel = 0u8;
        let ptr = NonNull::from(&mut sentinel).cast();
        let display = AndroidDisplayHandle::new().into();
        let window = AndroidNdkWindowHandle::new(ptr).into();
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(display),
            raw_window_handle: window,
        };
        let cloned = clone_surface_target(&target).expect("RawHandle must be cloneable");
        match cloned {
            wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle,
                raw_window_handle,
            } => {
                assert_eq!(raw_display_handle, Some(display));
                assert_eq!(raw_window_handle, window);
            }
            _ => panic!("unexpected surface target variant"),
        }
    }

    #[test]
    fn retained_3d_graphics_survives_suspend_rotation_and_resume() {
        use kardyn_core::touch::Phase;

        let gpu_lock = lock_gpu_test();
        let Some(graphics) = headless_graphics(
            &gpu_lock,
            PhysicsMode::Mode3D,
            wgpu::Backends::PRIMARY,
            [256, 384],
        ) else {
            return;
        };
        let mut game = Game::load(Path::new("../../examples/animated-3d/scene.toml")).unwrap();
        let portrait = Viewport {
            width: 256,
            height: 384,
            scale: 1.,
            insets: [0., 16., 0., 12.],
        };
        let landscape = Viewport {
            width: 384,
            height: 256,
            scale: 1.,
            insets: [16., 0., 12., 0.],
        };
        game.controls.resize(portrait);
        let original_device = graphics.device.clone();
        game.graphics = Some(graphics);

        game.advance(0).unwrap();
        game.advance(50_000_000).unwrap();
        let portrait_colors = render_offscreen_unique_colors(&mut game, [256, 384]);
        assert!(
            portrait_colors > 16,
            "portrait 3D frame ({portrait_colors} colors)"
        );

        // Hold both controls, then suspend for rotation.
        let ui = portrait.controls().unwrap();
        game.controls.event(Touch {
            id: 1,
            phase: Phase::Down,
            position: ui.stick.to_array(),
        });
        game.controls.event(Touch {
            id: 2,
            phase: Phase::Down,
            position: ui.button.to_array(),
        });
        assert_eq!(game.controls.active(), (true, true));
        let tick_before_suspend = game.tick;

        game.suspend();
        assert_eq!(game.controls.active(), (false, false));
        assert!(game.clock.last.is_none());
        assert_eq!(game.tick, tick_before_suspend);
        assert!(
            game.graphics.is_some(),
            "healthy graphics should be retained"
        );

        // Warm reattach into landscape reuses the same GPU device and prepares targets.
        {
            let graphics = game.graphics.as_mut().unwrap();
            assert_eq!(graphics.device, original_device);
            assert!(graphics.is_compatible(
                wgpu::Backends::PRIMARY,
                PhysicsMode::Mode3D,
                landscape
            ));
            prepare_renderer(
                &graphics.device,
                &mut graphics.renderer,
                PhysicsMode::Mode3D,
                [landscape.width, landscape.height],
                &graphics.lost,
            )
            .unwrap();
        }
        game.controls.resize(landscape);
        let landscape_colors = render_offscreen_unique_colors(&mut game, [384, 256]);
        assert!(
            landscape_colors > 16,
            "landscape 3D frame ({landscape_colors} colors)"
        );

        // Background suspend followed by same-size resume preserves ticks and device.
        game.suspend();
        assert_eq!(game.frame(900_000_000).unwrap(), -1);
        assert_eq!(game.tick, tick_before_suspend);
        let graphics = game.graphics.as_mut().unwrap();
        assert_eq!(graphics.device, original_device);
        assert!(graphics.is_compatible(wgpu::Backends::PRIMARY, PhysicsMode::Mode3D, landscape));
        prepare_renderer(
            &graphics.device,
            &mut graphics.renderer,
            PhysicsMode::Mode3D,
            [landscape.width, landscape.height],
            &graphics.lost,
        )
        .unwrap();
        let resumed_colors = render_offscreen_unique_colors(&mut game, [384, 256]);
        assert!(
            resumed_colors > 16,
            "resumed 3D frame ({resumed_colors} colors)"
        );
        game.advance(1_000_000_000).unwrap();
        assert_eq!(game.tick, tick_before_suspend);
        game.advance(1_020_000_000).unwrap();
        assert_eq!(game.tick, tick_before_suspend + 1);
    }

    #[test]
    fn lost_device_and_incompatible_limits_force_cold_fallback() {
        let gpu_lock = lock_gpu_test();
        let view = Viewport {
            width: 320,
            height: 240,
            scale: 1.,
            insets: [0.; 4],
        };

        if let Some(flat_graphics) = headless_graphics(
            &gpu_lock,
            PhysicsMode::Mode2D,
            wgpu::Backends::PRIMARY,
            [320, 240],
        ) {
            assert!(flat_graphics.is_compatible(
                wgpu::Backends::PRIMARY,
                PhysicsMode::Mode2D,
                view
            ));
            assert!(!flat_graphics.is_compatible(
                wgpu::Backends::PRIMARY,
                PhysicsMode::Mode3D,
                view
            ));
            assert!(!flat_graphics.is_compatible(wgpu::Backends::GL, PhysicsMode::Mode2D, view));
            let oversized = Viewport {
                width: flat_graphics.device.limits().max_texture_dimension_2d + 1,
                ..view
            };
            assert!(!flat_graphics.is_compatible(
                wgpu::Backends::PRIMARY,
                PhysicsMode::Mode2D,
                oversized
            ));
        }

        let Some(spatial_graphics) = headless_graphics(
            &gpu_lock,
            PhysicsMode::Mode3D,
            wgpu::Backends::PRIMARY,
            [320, 240],
        ) else {
            return;
        };
        let mut game = Game::load(Path::new("../../examples/relay-3d/scene.toml")).unwrap();
        assert!(spatial_graphics.is_compatible(wgpu::Backends::PRIMARY, PhysicsMode::Mode3D, view));
        assert!(spatial_graphics.is_compatible(wgpu::Backends::PRIMARY, PhysicsMode::Mode2D, view));
        game.graphics = Some(spatial_graphics);
        assert_eq!(game.retained_backend(), Some(wgpu::Backends::PRIMARY));

        // Destroying the device triggers the lost callback and forces cold fallback.
        {
            let graphics = game.graphics.as_mut().unwrap();
            graphics.device.destroy();
            assert!(graphics.poll_and_is_lost());
            assert!(!graphics.is_compatible(wgpu::Backends::PRIMARY, PhysicsMode::Mode3D, view));
            assert!(
                prepare_renderer(
                    &graphics.device,
                    &mut graphics.renderer,
                    PhysicsMode::Mode3D,
                    [480, 320],
                    &graphics.lost,
                )
                .is_err()
            );
        }
        assert_eq!(game.retained_backend(), None);
        game.suspend();
        assert!(
            game.graphics.is_none(),
            "suspend should drop lost graphics immediately"
        );
    }

    #[test]
    fn uncaptured_gpu_error_marks_graphics_lost_without_panicking() {
        let gpu_lock = lock_gpu_test();
        let Some(graphics) = headless_graphics(
            &gpu_lock,
            PhysicsMode::Mode2D,
            wgpu::Backends::PRIMARY,
            [256, 256],
        ) else {
            return;
        };
        let view = Viewport {
            width: 256,
            height: 256,
            scale: 1.,
            insets: [0.; 4],
        };
        assert!(!graphics.is_lost());
        // Zero-sized texture triggers a validation error handled by on_uncaptured_error.
        let _invalid = graphics.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("invalid-zero-texture"),
            size: wgpu::Extent3d {
                width: 0,
                height: 0,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        assert!(graphics.is_lost());
        assert!(!graphics.is_compatible(wgpu::Backends::PRIMARY, PhysicsMode::Mode2D, view));
    }

    #[test]
    fn pause_menu_and_audio_survive_suspend_with_retained_graphics() {
        use kardyn_core::touch::Phase;

        let gpu_lock = lock_gpu_test();
        let Some(graphics) = headless_graphics(
            &gpu_lock,
            PhysicsMode::Mode2D,
            wgpu::Backends::PRIMARY,
            [512, 256],
        ) else {
            return;
        };
        let mut game = Game::load(Path::new("../../examples/platformer-2d/scene.toml")).unwrap();
        let view = Viewport {
            width: 512,
            height: 256,
            scale: 1.,
            insets: [0.; 4],
        };
        game.controls.resize(view);
        game.graphics = Some(graphics);

        game.advance(0).unwrap();
        let ui = view.controls().unwrap();
        for phase in [Phase::Down, Phase::Up] {
            game.controls.event(Touch {
                id: 1,
                phase,
                position: ui.pause.to_array(),
            });
        }
        game.advance(50_000_000).unwrap();
        assert!(game.pause.is_some());
        let mut pcm = [1i16; 256];
        game.mix(&mut pcm);
        assert!(pcm.iter().all(|&s| s == 0), "paused audio must be muted");

        game.suspend();
        assert!(game.pause.is_some());
        assert!(game.graphics.is_some());
        assert_eq!(game.tick, 0);

        // Resume via the pause button layout after suspend.
        let layout = game.pause.as_ref().unwrap().layout(view.width, view.height);
        let button = layout.cells.last().unwrap().bounds;
        let center = [button.x + button.w / 2., button.y + button.h / 2.];
        for phase in [Phase::Down, Phase::Up] {
            game.controls.event(Touch {
                id: 2,
                phase,
                position: center,
            });
        }
        game.advance(100_000_000).unwrap();
        game.advance(120_000_000).unwrap();
        assert!(game.pause.is_none());
        game.advance(140_000_000).unwrap();
        assert_eq!(game.tick, 1);
    }

    #[test]
    fn script_error_propagates_for_host_recovery_and_drops_retained_graphics_cleanly() {
        let gpu_lock = lock_gpu_test();
        let dir = std::env::temp_dir().join(format!(
            "kardyn-mobile-fault-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = dir.join("scene.toml");
        std::fs::write(
            &scene,
            "[scene]\nname = \"fault\"\nmode = \"2d\"\nseed = 1\n\
             [[scripts]]\npath = \"script.ts\"\n\
             [[entities]]\nname = \"player\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("script.ts"),
            "export function onFixedUpdate(w) { if (w.tick === 2) throw new Error('boom'); }\n",
        )
        .unwrap();

        let mut game = Game::load(&scene).unwrap();
        game.graphics = headless_graphics(
            &gpu_lock,
            PhysicsMode::Mode2D,
            wgpu::Backends::PRIMARY,
            [256, 256],
        );
        game.advance(0).unwrap();
        let err = game.advance(100_000_000).unwrap_err();
        assert!(
            format!("{err:#}").contains("boom"),
            "unexpected error: {err:#}"
        );
        // Host recovery drops the Game (closing retained GPU resources) and reloads cleanly.
        drop(game);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
