//! Interactive `winit` + `wgpu` swapchain runtime loop with fixed-timestep stepping,
//! focus-safe input buffering, timestep-synchronized hot reload, and fault isolation.

use crate::gamepad::GamepadPoller;
use crate::{RenderCore, RenderError, request_best_adapter};
use glam::{EulerRot, Quat, Vec3};
use kardyn_core::{
    CameraDesc, DebugLine, HudItem, PhysicsMode, SimClock, TextAlign, WorldSnapshot,
};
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
    /// Optional application title overriding the scene title.
    pub window_title: Option<String>,
    pub width: u32,
    pub height: u32,
    pub asset_root: Option<PathBuf>,
}

/// Callback interface driving the simulation from the interactive window loop.
pub trait WindowHost {
    /// A tool can reserve the debug shortcuts and request viewport coordinates.
    fn owns_shortcuts(&self) -> bool {
        false
    }

    /// Allow a tool to prompt before discarding unsaved changes.
    fn allow_close(&mut self) -> bool {
        true
    }

    fn has_menu(&self) -> bool {
        false
    }

    /// Override the initial window root when a game switches scene directories.
    fn asset_root(&self) -> Option<&Path> {
        None
    }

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
    /// Optional live collider and joint wireframe debug lines rendered when F2 is active.
    fn collider_debug_lines(&self) -> Vec<DebugLine> {
        Vec::new()
    }
    /// Optional extra status text (e.g. live audio backend and voice count) shown in the F3 stats HUD.
    fn debug_stats_summary(&self) -> Option<String> {
        None
    }
    fn inspect_entity(&self, snapshot: &mut WorldSnapshot, index: usize) {
        append_entity_inspector(snapshot, index, "none", false, false);
    }
    fn on_reset(&mut self) -> anyhow::Result<()>;
    fn on_exit(&mut self) -> anyhow::Result<()>;
}

/// Add the live entity inspector and gold world-space selection box.
pub fn append_entity_inspector(
    snapshot: &mut WorldSnapshot,
    index: usize,
    body: &str,
    emitter: bool,
    trail: bool,
) {
    let count = snapshot.entities.len();
    let mut text = format!(
        "ENTITY INSPECTOR [F4]\n{} / {count}  [ / ] or PgUp / PgDown",
        if count == 0 { 0 } else { index % count + 1 }
    );
    if let Some(ent) = snapshot.entities.get(index.checked_rem(count).unwrap_or(0)) {
        let (rx, ry, rz) = Quat::from_array(ent.rotation).to_euler(EulerRot::XYZ);
        let vector = |v: [f32; 3]| format!("({:.2}, {:.2}, {:.2})", v[0], v[1], v[2]);
        text.push_str(&format!("\n{}\nTags: {}\nBody: {body}\nPosition: {}\nRotation (rad): {}\nVelocity: {}\nAngular: {}\nEmitter: {}   Trail: {}",
            ent.name, ent.tags.join(", "), vector(ent.position), vector([rx,ry,rz]),
            vector(ent.linear_velocity), vector(ent.angular_velocity), if emitter { "ON" } else { "OFF" }, if trail { "ON" } else { "OFF" }));
        let half = Vec3::from_array(ent.render_size) * Vec3::from_array(ent.scale).abs() * 0.5
            + Vec3::splat(0.04);
        let pos = Vec3::from_array(ent.position);
        let rot = Quat::from_array(ent.rotation);
        let corners: [Vec3; 8] = std::array::from_fn(|i| {
            pos + rot
                * Vec3::new(
                    if i & 1 == 0 { -half.x } else { half.x },
                    if i & 2 == 0 { -half.y } else { half.y },
                    if i & 4 == 0 { -half.z } else { half.z },
                )
        });
        for i in 0..8 {
            for axis in [1, 2, 4] {
                if i & axis == 0 {
                    snapshot.debug_lines.push(DebugLine {
                        start: corners[i].to_array(),
                        end: corners[i | axis].to_array(),
                        color: [1.0, 0.78, 0.08, 1.0],
                    });
                }
            }
        }
    }
    snapshot.hud.push(HudItem::Panel {
        x: 0.015,
        y: 0.12,
        w: 0.49,
        h: 0.44,
        fill_color: [0.025, 0.035, 0.055, 0.92],
        border_color: [1.0, 0.78, 0.08, 1.0],
        border_px: 2.0,
    });
    snapshot.hud.push(HudItem::Text {
        x: 0.027,
        y: 0.135,
        text,
        scale: 0.75,
        color: [1.0, 0.95, 0.8, 1.0],
        align: TextAlign::Left,
    });
}

/// Interactive free-fly debug camera toggled with `F1` in `--window` mode.
#[derive(Debug, Clone)]
pub struct FreeFlyCamera {
    pub position: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_deg: f32,
    pub fit_aspect: Option<f32>,
    pub ortho_height: f32,
    pub speed: f32,
}

impl FreeFlyCamera {
    pub fn from_camera_desc(cam: &CameraDesc) -> Self {
        let position = Vec3::from_array(cam.position);
        let target = Vec3::from_array(cam.target);
        let forward = (target - position).normalize_or(Vec3::NEG_Z);
        let pitch = forward.y.clamp(-0.999, 0.999).asin();
        let yaw = forward.z.atan2(forward.x);
        Self {
            position,
            yaw,
            pitch,
            fov_deg: cam.fov_deg,
            fit_aspect: cam.fit_aspect,
            ortho_height: cam.ortho_height,
            speed: 8.0,
        }
    }

    pub fn forward(&self) -> Vec3 {
        let cp = self.pitch.cos();
        Vec3::new(self.yaw.cos() * cp, self.pitch.sin(), self.yaw.sin() * cp)
            .normalize_or(Vec3::NEG_Z)
    }

    pub fn update(
        &mut self,
        mode: PhysicsMode,
        dt: f32,
        keys_down: &BTreeSet<String>,
        look_delta_norm: [f32; 2],
        scroll_y: f32,
    ) {
        let dt = dt.clamp(0.0, 0.1);
        let sprint = if keys_down.contains("Shift") {
            3.0
        } else {
            1.0
        };
        let move_speed = self.speed * sprint;

        match mode {
            PhysicsMode::Mode3D => {
                if scroll_y.abs() > 1e-4 {
                    self.speed = (self.speed * (1.0 + scroll_y * 0.12)).clamp(1.0, 120.0);
                }
                if keys_down.contains("MouseRight") {
                    self.yaw += look_delta_norm[0] * 3.2;
                    self.pitch = (self.pitch - look_delta_norm[1] * 2.4).clamp(-1.52, 1.52);
                }
                let fwd = self.forward();
                let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
                let mut vel = Vec3::ZERO;
                if keys_down.contains("KeyW") || keys_down.contains("ArrowUp") {
                    vel += fwd;
                }
                if keys_down.contains("KeyS") || keys_down.contains("ArrowDown") {
                    vel -= fwd;
                }
                if keys_down.contains("KeyD") || keys_down.contains("ArrowRight") {
                    vel += right;
                }
                if keys_down.contains("KeyA") || keys_down.contains("ArrowLeft") {
                    vel -= right;
                }
                if keys_down.contains("KeyE") || keys_down.contains("Space") {
                    vel += Vec3::Y;
                }
                if keys_down.contains("KeyQ") {
                    vel -= Vec3::Y;
                }
                if vel.length_squared() > 1e-6 {
                    self.position += vel.normalize() * (move_speed * dt);
                }
            }
            PhysicsMode::Mode2D => {
                if scroll_y.abs() > 1e-4 {
                    self.ortho_height =
                        (self.ortho_height * (1.0 - scroll_y * 0.1)).clamp(1.0, 120.0);
                }
                let mut delta = Vec3::ZERO;
                if keys_down.contains("KeyD") || keys_down.contains("ArrowRight") {
                    delta.x += 1.0;
                }
                if keys_down.contains("KeyA") || keys_down.contains("ArrowLeft") {
                    delta.x -= 1.0;
                }
                if keys_down.contains("KeyW") || keys_down.contains("ArrowUp") {
                    delta.y += 1.0;
                }
                if keys_down.contains("KeyS") || keys_down.contains("ArrowDown") {
                    delta.y -= 1.0;
                }
                if delta.length_squared() > 1e-6 {
                    self.position += delta.normalize() * (move_speed * dt);
                }
            }
        }
    }

    pub fn to_camera_desc(&self, mode: PhysicsMode) -> CameraDesc {
        let target = match mode {
            PhysicsMode::Mode3D => self.position + self.forward(),
            PhysicsMode::Mode2D => Vec3::new(self.position.x, self.position.y, 0.0),
        };
        CameraDesc {
            position: self.position.to_array(),
            target: target.to_array(),
            up: [0.0, 1.0, 0.0],
            fov_deg: self.fov_deg,
            fit_aspect: self.fit_aspect,
            ortho_height: self.ortho_height,
            follow: None,
            follow_offset: None,
            pointer_lock: false,
        }
    }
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
    prev_mouse_pos: [f32; 2],
    pointer_lock: bool,
    captured: bool,
    motion: [f32; 2],
    scroll_accum: [f32; 2],
    gamepad: GamepadPoller,
    paused_on_error: bool,
    user_paused: bool,
    pending_single_steps: u32,
    free_cam: Option<FreeFlyCamera>,
    show_colliders: bool,
    show_stats: bool,
    show_inspector: bool,
    inspector_index: usize,
    ema_frame_ms: f32,
    last_frame: Instant,
    last_reload_poll: Instant,
    gpu: Option<GpuSurfaceState>,
    error: Option<String>,
}

impl<H: WindowHost> WindowRunner<H> {
    fn init_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<(), RenderError> {
        let attrs = Window::default_attributes()
            .with_title(
                self.cfg
                    .window_title
                    .as_ref()
                    .unwrap_or(&self.cfg.title)
                    .clone(),
            )
            .with_inner_size(LogicalSize::new(self.cfg.width, self.cfg.height));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| RenderError::Window(e.to_string()))?,
        );

        let instance = wgpu::Instance::new(crate::native_instance_descriptor());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| RenderError::Window(e.to_string()))?;

        let (adapter, device, queue) = pollster::block_on(async {
            let adapter = request_best_adapter(&instance, Some(&surface)).await?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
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
        let frame_ms = (frame_dt * 1000.0).clamp(0.1, 250.0);
        self.ema_frame_ms = if self.ema_frame_ms <= 0.0 {
            frame_ms
        } else {
            self.ema_frame_ms * 0.9 + frame_ms * 0.1
        };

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

        let mouse_delta = [
            self.mouse_pos[0] - self.prev_mouse_pos[0],
            self.mouse_pos[1] - self.prev_mouse_pos[1],
        ];
        self.prev_mouse_pos = self.mouse_pos;

        let free_cam_active = self.free_cam.is_some();
        if !self.paused_on_error {
            self.gamepad.poll();
            let steps = if self.user_paused {
                let s = self.pending_single_steps;
                self.pending_single_steps = 0;
                s
            } else {
                self.clock.accumulate(frame_dt)
            };
            for step_idx in 0..steps {
                let mut effective_keys = if free_cam_active {
                    BTreeSet::new()
                } else {
                    self.keys_down.clone()
                };
                effective_keys.extend(self.gamepad.buttons_down().iter().cloned());
                if step_idx == 0 && !self.buffered_presses.is_empty() {
                    if !free_cam_active {
                        effective_keys.extend(self.buffered_presses.iter().cloned());
                    }
                    self.buffered_presses.clear();
                }
                let scroll = if step_idx == 0 && !free_cam_active {
                    std::mem::take(&mut self.scroll_accum)
                } else {
                    [0.0, 0.0]
                };
                let mut axes;
                let menu = self.host.has_menu() || self.host.owns_shortcuts();
                let capture = self.captured && step_idx == 0;
                let scale = gpu.window.scale_factor() as f32;
                let input_axes = if capture || menu || scale != 1. {
                    axes = self.gamepad.axes().clone();
                    if menu {
                        // Store viewport metrics with the pointer for deterministic replays.
                        axes.insert("uiWidth".into(), gpu.config.width as f32);
                        axes.insert("uiHeight".into(), gpu.config.height as f32);
                    }
                    // A script can open a new menu on this tick.
                    if scale != 1. {
                        axes.insert("uiScale".into(), scale);
                    }
                    let motion = if capture {
                        std::mem::take(&mut self.motion)
                    } else {
                        [0.; 2]
                    };
                    if capture && !free_cam_active && !menu {
                        axes.insert("lookX".into(), motion[0] * 0.002);
                        axes.insert("lookY".into(), motion[1] * 0.002);
                    }
                    &axes
                } else {
                    self.gamepad.axes()
                };
                if let Err(err) = self.host.step_tick_with_input(
                    &effective_keys,
                    input_axes,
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
        if self.captured && self.host.has_menu() {
            let _ = gpu
                .window
                .set_cursor_grab(winit::window::CursorGrabMode::None);
            gpu.window.set_cursor_visible(true);
            self.captured = false;
            self.motion = [0.; 2];
        }
        let mut snapshot = self.host.snapshot();
        if let Some(fc) = self.free_cam.as_mut() {
            let scroll_y = std::mem::take(&mut self.scroll_accum)[1];
            fc.update(
                snapshot.mode,
                frame_dt,
                &self.keys_down,
                mouse_delta,
                scroll_y,
            );
        }
        let cam = self
            .free_cam
            .as_ref()
            .map(|fc| fc.to_camera_desc(snapshot.mode))
            .unwrap_or_else(|| snapshot.camera.clone());

        if self.show_inspector {
            self.host
                .inspect_entity(&mut snapshot, self.inspector_index);
        }
        if self.show_colliders {
            snapshot
                .debug_lines
                .extend(self.host.collider_debug_lines());
        }

        if self.show_stats || self.free_cam.is_some() || self.show_colliders || self.user_paused {
            let fps = (1000.0 / self.ema_frame_ms.max(0.1)).round() as u32;
            let mut lines = Vec::new();
            if self.show_stats {
                lines.push(format!(
                    "{fps} FPS ({:.1} ms)  tick {}  entities {}",
                    self.ema_frame_ms,
                    snapshot.tick,
                    snapshot.entities.len()
                ));
                if let Some(extra) = self.host.debug_stats_summary() {
                    lines.push(extra);
                }
            }
            let mut badges = Vec::new();
            if self.user_paused {
                badges.push("PAUSED [F5/F6]");
            }
            if self.free_cam.is_some() {
                badges.push("FREECAM [F1]");
            }
            if self.show_colliders {
                badges.push("COLLIDERS [F2]");
            }
            if self.show_stats {
                badges.push("STATS [F3]");
            }
            if !badges.is_empty() {
                lines.push(badges.join("  |  "));
            }
            let panel_h = 0.032 + lines.len() as f32 * 0.034;
            snapshot.hud.push(HudItem::Panel {
                x: 0.56,
                y: 0.015,
                w: 0.425,
                h: panel_h,
                fill_color: [0.05, 0.07, 0.11, 0.82],
                border_color: [0.28, 0.72, 0.98, 0.9],
                border_px: 1.5,
            });
            snapshot.hud.push(HudItem::Text {
                x: 0.972,
                y: 0.025,
                text: lines.join("\n"),
                scale: 0.78,
                color: [0.92, 0.96, 1.0, 1.0],
                align: TextAlign::Right,
            });
        }
        let asset_root = self.host.asset_root().or(self.cfg.asset_root.as_deref());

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

    fn device_event(
        &mut self,
        _: &ActiveEventLoop,
        _: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        if self.captured
            && let winit::event::DeviceEvent::MouseMotion { delta } = event
        {
            self.motion[0] += delta.0 as f32;
            self.motion[1] += delta.1 as f32;
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                if !self.host.allow_close() {
                    return;
                }
                if let Err(err) = self.host.on_exit() {
                    self.error = Some(err.to_string());
                }
                event_loop.exit();
            }
            WindowEvent::Focused(false) => {
                if self.captured
                    && let Some(gpu) = &self.gpu
                {
                    let _ = gpu
                        .window
                        .set_cursor_grab(winit::window::CursorGrabMode::None);
                    gpu.window.set_cursor_visible(true);
                }
                self.captured = false;
                self.motion = [0.0; 2];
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
                if self.pointer_lock
                    && !self.host.has_menu()
                    && !self.captured
                    && state == ElementState::Pressed
                    && let Some(gpu) = &self.gpu
                {
                    use winit::window::CursorGrabMode;
                    self.captured = gpu
                        .window
                        .set_cursor_grab(CursorGrabMode::Locked)
                        .or_else(|_| gpu.window.set_cursor_grab(CursorGrabMode::Confined))
                        .is_ok();
                    gpu.window.set_cursor_visible(!self.captured);
                    if self.captured {
                        return;
                    }
                }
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
                    if !self.host.allow_close() {
                        return;
                    }
                    if let Err(err) = self.host.on_exit() {
                        self.error = Some(err.to_string());
                    }
                    event_loop.exit();
                    return;
                }
                if state == ElementState::Pressed
                    && !self.host.owns_shortcuts()
                    && (code == KeyCode::F8
                        || (code == KeyCode::KeyR && (!self.pointer_lock || self.paused_on_error)))
                {
                    match self.host.on_reset() {
                        Ok(()) => {
                            self.clock = SimClock::new(self.host.fixed_dt());
                            self.paused_on_error = false;
                            self.user_paused = false;
                            self.pending_single_steps = 0;
                            self.keys_down.clear();
                            self.buffered_presses.clear();
                        }
                        Err(err) => eprintln!("[reset] error: {err}"),
                    }
                    return;
                }
                if state == ElementState::Pressed && !self.host.owns_shortcuts() {
                    match code {
                        KeyCode::F1 => {
                            if self.free_cam.is_some() {
                                self.free_cam = None;
                                println!("[debug] free-fly camera OFF");
                            } else {
                                let snap = self.host.snapshot();
                                self.free_cam = Some(FreeFlyCamera::from_camera_desc(&snap.camera));
                                println!(
                                    "[debug] free-fly camera ON (WASD/QE move, Shift sprint, right-drag look, scroll speed)"
                                );
                            }
                            return;
                        }
                        KeyCode::F2 => {
                            self.show_colliders = !self.show_colliders;
                            println!(
                                "[debug] collider wireframes {}",
                                if self.show_colliders { "ON" } else { "OFF" }
                            );
                            return;
                        }
                        KeyCode::F3 => {
                            self.show_stats = !self.show_stats;
                            return;
                        }
                        KeyCode::F4 => {
                            self.show_inspector = !self.show_inspector;
                            return;
                        }
                        KeyCode::BracketLeft | KeyCode::PageUp if self.show_inspector => {
                            let count = self.host.snapshot().entities.len();
                            self.inspector_index = if count == 0 {
                                0
                            } else {
                                (self.inspector_index % count + count - 1) % count
                            };
                            return;
                        }
                        KeyCode::BracketRight | KeyCode::PageDown if self.show_inspector => {
                            let count = self.host.snapshot().entities.len();
                            self.inspector_index = if count == 0 {
                                0
                            } else {
                                (self.inspector_index % count + 1) % count
                            };
                            return;
                        }
                        KeyCode::F5 => {
                            self.user_paused = !self.user_paused;
                            println!(
                                "[debug] simulation {}",
                                if self.user_paused {
                                    "PAUSED (press F6 to step 1 tick)"
                                } else {
                                    "RESUMED"
                                }
                            );
                            return;
                        }
                        KeyCode::F6 => {
                            if !self.user_paused {
                                self.user_paused = true;
                            }
                            self.pending_single_steps = self.pending_single_steps.saturating_add(1);
                            return;
                        }
                        _ => {}
                    }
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
        pointer_lock: host.snapshot().camera.pointer_lock,
        captured: false,
        motion: [0.0; 2],
        host,
        clock: SimClock::new(fixed_dt),
        keys_down: BTreeSet::new(),
        buffered_presses: BTreeSet::new(),
        mouse_pos: [0.5, 0.5],
        prev_mouse_pos: [0.5, 0.5],
        scroll_accum: [0.0, 0.0],
        gamepad: GamepadPoller::new(),
        paused_on_error: false,
        user_paused: false,
        pending_single_steps: 0,
        free_cam: None,
        show_colliders: false,
        show_stats: false,
        show_inspector: false,
        inspector_index: 0,
        ema_frame_ms: 16.6,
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
        KeyCode::Tab => "Tab",
        KeyCode::Digit1 => "Digit1",
        KeyCode::Digit2 => "Digit2",
        KeyCode::Digit3 => "Digit3",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_fly_camera_moves_looks_and_builds_valid_camera_desc() {
        let base = CameraDesc {
            position: [0.0, 2.0, 8.0],
            target: [0.0, 2.0, 0.0],
            ..Default::default()
        };
        let mut fc = FreeFlyCamera::from_camera_desc(&base);
        let initial_fwd = fc.forward();
        assert!(
            initial_fwd.z < -0.99,
            "expected camera looking along -Z, got {initial_fwd:?}"
        );

        let mut keys = BTreeSet::new();
        keys.insert("KeyW".to_string());
        keys.insert("Shift".to_string());
        keys.insert("MouseRight".to_string());
        fc.update(PhysicsMode::Mode3D, 0.05, &keys, [0.1, -0.05], 1.0);
        assert!(fc.position.z < base.position[2]);
        assert!(fc.speed > 8.0);
        let desc = fc.to_camera_desc(PhysicsMode::Mode3D);
        assert!(desc.position.iter().all(|v| v.is_finite()));
        assert!(desc.target.iter().all(|v| v.is_finite()));
    }
}
