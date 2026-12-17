//! Interactive `winit` + `wgpu` swapchain runtime loop with fixed-timestep stepping,
//! focus-safe input buffering, timestep-synchronized hot reload, and fault isolation.

use crate::gamepad::GamepadPoller;
use crate::{RenderCore, RenderError, request_best_adapter};
use kardyn_core::{SimClock, WorldSnapshot};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

/// Window configuration for interactive execution.
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub asset_root: Option<PathBuf>,
}

/// Callback interface driving the simulation from the interactive window loop.
pub trait WindowHost {
    fn fixed_dt(&self) -> f32;
    fn step_tick(&mut self, keys_down: &BTreeSet<String>) -> anyhow::Result<()>;
    fn step_tick_with_mouse(
        &mut self,
        keys_down: &BTreeSet<String>,
        _mouse_pos: [f32; 2],
        _scroll_delta: [f32; 2],
    ) -> anyhow::Result<()> {
        self.step_tick(keys_down)
    }
    fn step_tick_with_input(
        &mut self,
        keys_down: &BTreeSet<String>,
        _axes: &BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
    ) -> anyhow::Result<()> {
        self.step_tick_with_mouse(keys_down, mouse_pos, scroll_delta)
    }
    fn check_hot_reload(&mut self) -> anyhow::Result<bool>;
    fn snapshot(&self) -> WorldSnapshot;
    fn on_reset(&mut self) -> anyhow::Result<()>;
    fn on_exit(&mut self) -> anyhow::Result<()>;
}

struct GpuSurfaceState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    core: RenderCore,
}

struct WindowRunner<H: WindowHost> {
    cfg: WindowConfig,
    host: H,
    clock: SimClock,
    keys_down: BTreeSet<String>,
    /// Keys and mouse buttons pressed between fixed ticks so brief taps are never missed.
    buffered_presses: BTreeSet<String>,
    mouse_pos: [f32; 2],
    scroll_accum: [f32; 2],
    gamepad: GamepadPoller,
    paused_on_error: bool,
    last_frame: Instant,
    last_reload_poll: Instant,
    gpu: Option<GpuSurfaceState>,
    error: Option<String>,
}

impl<H: WindowHost> WindowRunner<H> {
    fn init_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<(), RenderError> {
        let attrs = Window::default_attributes()
            .with_title(self.cfg.title.clone())
            .with_inner_size(LogicalSize::new(self.cfg.width, self.cfg.height));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| RenderError::Window(e.to_string()))?,
        );

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| RenderError::Window(e.to_string()))?;

        let (adapter, device, queue) = pollster::block_on(async {
            let adapter = request_best_adapter(&instance, Some(&surface)).await?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("kardyn-window-device"),
                    ..Default::default()
                })
                .await
                .map_err(|e| RenderError::Device(e.to_string()))?;
            Ok::<_, RenderError>((adapter, device, queue))
        })?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                )
            })
            .unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let core = RenderCore::new(device, queue, format);
        self.gpu = Some(GpuSurfaceState {
            window,
            surface,
            config,
            core,
        });
        Ok(())
    }

    fn render_frame(&mut self) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        let now = Instant::now();
        let frame_dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;

        if now.duration_since(self.last_reload_poll) >= Duration::from_millis(150) {
            self.last_reload_poll = now;
            match self.host.check_hot_reload() {
                Ok(true) => {
                    let new_dt = self.host.fixed_dt();
                    if new_dt.to_bits() != self.clock.fixed_dt().to_bits() {
                        self.clock = SimClock::new(new_dt);
                    }
                    self.paused_on_error = false;
                }
                Ok(false) => {}
                Err(err) => {
                    eprintln!("[hot-reload] error (keeping previous state): {err}");
                }
            }
        }

        if !self.paused_on_error {
            self.gamepad.poll();
            let steps = self.clock.accumulate(frame_dt);
            for step_idx in 0..steps {
                let mut effective_keys = self.keys_down.clone();
                effective_keys.extend(self.gamepad.buttons_down().iter().cloned());
                if step_idx == 0 && !self.buffered_presses.is_empty() {
                    effective_keys.extend(self.buffered_presses.iter().cloned());
                    self.buffered_presses.clear();
                }
                let scroll = if step_idx == 0 {
                    std::mem::take(&mut self.scroll_accum)
                } else {
                    [0.0, 0.0]
                };
                if let Err(err) = self.host.step_tick_with_input(
                    &effective_keys,
                    self.gamepad.axes(),
                    self.mouse_pos,
                    scroll,
                ) {
                    eprintln!(
                        "[sim] paused on error (press R to reset or edit script to hot-reload): {err}"
                    );
                    self.paused_on_error = true;
                    break;
                }
            }
        }

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                gpu.surface.configure(&gpu.core.device, &gpu.config);
                return;
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return,
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let snapshot = self.host.snapshot();
        let cam = snapshot.camera.clone();
        let asset_root: Option<&Path> = self.cfg.asset_root.as_deref();

        let mut encoder = gpu
            .core
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("kardyn-window-encoder"),
            });

        if let Err(err) = gpu.core.render_into_view(
            &mut encoder,
            &view,
            gpu.config.width,
            gpu.config.height,
            &snapshot,
            &cam,
            asset_root,
        ) {
            eprintln!("[render] error: {err}");
            return;
        }

        gpu.core.queue.submit(Some(encoder.finish()));
        gpu.core.queue.present(frame);
    }
}

impl<H: WindowHost> ApplicationHandler for WindowRunner<H> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_none()
            && let Err(e) = self.init_gpu(event_loop)
        {
            self.error = Some(e.to_string());
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                if let Err(err) = self.host.on_exit() {
                    self.error = Some(err.to_string());
                }
                event_loop.exit();
            }
            WindowEvent::Focused(false) => {
                self.keys_down.clear();
                self.buffered_presses.clear();
                self.scroll_accum = [0.0, 0.0];
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(gpu) = &self.gpu {
                    let w = gpu.config.width.max(1) as f64;
                    let h = gpu.config.height.max(1) as f64;
                    self.mouse_pos = [
                        (position.x / w).clamp(0.0, 1.0) as f32,
                        (position.y / h).clamp(0.0, 1.0) as f32,
                    ];
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let name = match button {
                    MouseButton::Left => Some("MouseLeft"),
                    MouseButton::Right => Some("MouseRight"),
                    MouseButton::Middle => Some("MouseMiddle"),
                    _ => None,
                };
                if let Some(name) = name {
                    match state {
                        ElementState::Pressed => {
                            self.keys_down.insert(name.to_string());
                            self.buffered_presses.insert(name.to_string());
                        }
                        ElementState::Released => {
                            self.keys_down.remove(name);
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x, y),
                    MouseScrollDelta::PixelDelta(pos) => {
                        ((pos.x / 32.0) as f32, (pos.y / 32.0) as f32)
                    }
                };
                self.scroll_accum[0] += dx;
                self.scroll_accum[1] += dy;
            }
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = self.gpu.as_mut()
                    && new_size.width > 0
                    && new_size.height > 0
                {
                    gpu.config.width = new_size.width;
                    gpu.config.height = new_size.height;
                    gpu.surface.configure(&gpu.core.device, &gpu.config);
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        repeat: false,
                        ..
                    },
                ..
            } => {
                if state == ElementState::Pressed && code == KeyCode::Escape {
                    if let Err(err) = self.host.on_exit() {
                        self.error = Some(err.to_string());
                    }
                    event_loop.exit();
                    return;
                }
                if state == ElementState::Pressed && code == KeyCode::KeyR {
                    match self.host.on_reset() {
                        Ok(()) => {
                            self.clock = SimClock::new(self.host.fixed_dt());
                            self.paused_on_error = false;
                            self.keys_down.clear();
                            self.buffered_presses.clear();
                        }
                        Err(err) => eprintln!("[reset] error: {err}"),
                    }
                    return;
                }
                if let Some(name) = keycode_name(code) {
                    match state {
                        ElementState::Pressed => {
                            self.keys_down.insert(name.to_string());
                            self.buffered_presses.insert(name.to_string());
                        }
                        ElementState::Released => {
                            self.keys_down.remove(name);
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }
}

/// Launch an interactive window loop until the user closes the window or presses Escape.
pub fn run_windowed<H: WindowHost>(cfg: WindowConfig, host: H) -> Result<(), RenderError> {
    let fixed_dt = host.fixed_dt();
    let event_loop = EventLoop::new().map_err(|e| RenderError::Window(e.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut runner = WindowRunner {
        cfg,
        host,
        clock: SimClock::new(fixed_dt),
        keys_down: BTreeSet::new(),
        buffered_presses: BTreeSet::new(),
        mouse_pos: [0.5, 0.5],
        scroll_accum: [0.0, 0.0],
        gamepad: GamepadPoller::new(),
        paused_on_error: false,
        last_frame: Instant::now(),
        last_reload_poll: Instant::now(),
        gpu: None,
        error: None,
    };

    event_loop
        .run_app(&mut runner)
        .map_err(|e| RenderError::Window(e.to_string()))?;

    if let Some(err) = runner.error {
        return Err(RenderError::Window(err));
    }
    Ok(())
}

fn keycode_name(code: KeyCode) -> Option<&'static str> {
    Some(match code {
        KeyCode::KeyA => "KeyA",
        KeyCode::KeyB => "KeyB",
        KeyCode::KeyC => "KeyC",
        KeyCode::KeyD => "KeyD",
        KeyCode::KeyE => "KeyE",
        KeyCode::KeyF => "KeyF",
        KeyCode::KeyG => "KeyG",
        KeyCode::KeyH => "KeyH",
        KeyCode::KeyI => "KeyI",
        KeyCode::KeyJ => "KeyJ",
        KeyCode::KeyK => "KeyK",
        KeyCode::KeyL => "KeyL",
        KeyCode::KeyM => "KeyM",
        KeyCode::KeyN => "KeyN",
        KeyCode::KeyO => "KeyO",
        KeyCode::KeyP => "KeyP",
        KeyCode::KeyQ => "KeyQ",
        KeyCode::KeyS => "KeyS",
        KeyCode::KeyT => "KeyT",
        KeyCode::KeyU => "KeyU",
        KeyCode::KeyV => "KeyV",
        KeyCode::KeyW => "KeyW",
        KeyCode::KeyX => "KeyX",
        KeyCode::KeyY => "KeyY",
        KeyCode::KeyZ => "KeyZ",
        KeyCode::ArrowLeft => "ArrowLeft",
        KeyCode::ArrowRight => "ArrowRight",
        KeyCode::ArrowUp => "ArrowUp",
        KeyCode::ArrowDown => "ArrowDown",
        KeyCode::Space => "Space",
        KeyCode::ShiftLeft | KeyCode::ShiftRight => "Shift",
        KeyCode::Enter => "Enter",
        KeyCode::Digit1 => "Digit1",
        KeyCode::Digit2 => "Digit2",
        KeyCode::Digit3 => "Digit3",
        _ => return None,
    })
}
