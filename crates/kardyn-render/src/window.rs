//! Interactive `winit` + `wgpu` swapchain runtime loop with fixed-timestep stepping,
//! focus-safe input buffering, timestep-synchronized hot reload, and fault isolation.

mod frame_history;
#[cfg(all(test, target_os = "linux"))]
mod native_input_tests;

use crate::gamepad::GamepadPoller;
use crate::{QualitySettings, RenderCore, RenderError, request_best_adapter};
use frame_history::{DebugHudState, FrameHistory, append_debug_hud, toggle_stats};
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
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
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
    /// Optional presentation-only controller pulse for the last completed tick.
    fn take_rumble(&mut self) -> Option<(f32, f32)> {
        None
    }

    /// A tool can reserve the debug shortcuts and request viewport coordinates.
    fn owns_shortcuts(&self) -> bool {
        false
    }

    /// Allow a tool to prompt before discarding unsaved changes.
    fn allow_close(&mut self) -> bool {
        true
    }

    /// True only while a focused editable field accepts committed text.
    fn accepts_text(&self) -> bool {
        false
    }

    fn has_menu(&self) -> bool {
        false
    }

    /// Request cache invalidation before the next frame loads assets.
    /// Return true once after replacing a scene, even if the asset root is unchanged.
    /// Leave this false on failed transitions and ordinary hot reloads.
    fn take_asset_reset(&mut self) -> bool {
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
    fn step_tick_with_text_input(
        &mut self,
        keys_down: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
        _text: &str,
    ) -> anyhow::Result<()> {
        self.step_tick_with_input(keys_down, axes, mouse_pos, scroll_delta)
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
    /// Optional opt-in asynchronous texture and mesh streaming configuration.
    /// Defaults to `None` so existing window hosts remain synchronous unless enabled.
    fn streaming_config(&self) -> Option<crate::StreamConfig> {
        None
    }
    /// Optional per-frame streaming status and prefetcher hook invoked when streaming is enabled.
    fn on_streaming_update(
        &mut self,
        _status: &crate::StreamStatus,
        _prefetcher: &crate::StreamPrefetcher,
    ) {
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
        roundness: 0.0,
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

/// Frame-scoped host inputs sampled once per render frame for fixed-timestep stepping.
#[derive(Debug, Clone)]
pub struct FrameInput<'a> {
    pub gamepad_buttons: &'a BTreeSet<String>,
    pub gamepad_axes: &'a BTreeMap<String, f32>,
    pub viewport_size: [u32; 2],
    pub scale_factor: f32,
    pub free_cam_active: bool,
    pub pointer_captured: bool,
}

/// Summary of one render frame's fixed-timestep scheduling pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStepReport {
    pub steps_executed: u32,
    pub alpha: f32,
    pub fixed_dt_changed: bool,
    pub paused_on_error: bool,
}

/// Native fixed-timestep scheduler and between-tick input buffer used by [`run_windowed`].
#[derive(Debug, Clone)]
pub struct FixedStepScheduler {
    clock: SimClock,
    keys_down: BTreeSet<String>,
    /// Keys, mouse buttons, and gamepad buttons pressed between fixed ticks so brief taps are never missed.
    buffered_presses: BTreeSet<String>,
    prev_gamepad_buttons: BTreeSet<String>,
    mouse_pos: [f32; 2],
    motion: [f32; 2],
    scroll_accum: [f32; 2],
    pending_text: String,
    paused_on_error: bool,
    user_paused: bool,
    pending_single_steps: u32,
}

impl FixedStepScheduler {
    pub fn new(fixed_dt: f32) -> Self {
        Self {
            clock: SimClock::new(fixed_dt),
            keys_down: BTreeSet::new(),
            buffered_presses: BTreeSet::new(),
            prev_gamepad_buttons: BTreeSet::new(),
            mouse_pos: [0.5, 0.5],
            motion: [0.0; 2],
            scroll_accum: [0.0, 0.0],
            pending_text: String::new(),
            paused_on_error: false,
            user_paused: false,
            pending_single_steps: 0,
        }
    }

    pub fn with_max_substeps(mut self, max_substeps: u32) -> Self {
        self.clock = self.clock.with_max_substeps(max_substeps);
        self
    }

    pub fn fixed_dt(&self) -> f32 {
        self.clock.fixed_dt()
    }

    pub fn alpha(&self) -> f32 {
        self.clock.alpha()
    }

    pub fn is_user_paused(&self) -> bool {
        self.user_paused
    }

    pub fn is_paused_on_error(&self) -> bool {
        self.paused_on_error
    }

    pub fn keys_down(&self) -> &BTreeSet<String> {
        &self.keys_down
    }

    pub fn mouse_pos(&self) -> [f32; 2] {
        self.mouse_pos
    }

    pub fn set_mouse_pos(&mut self, pos: [f32; 2]) {
        self.mouse_pos = pos;
    }

    pub fn set_key(&mut self, name: impl Into<String>, pressed: bool) {
        let name = name.into();
        if pressed {
            self.keys_down.insert(name.clone());
            self.buffered_presses.insert(name);
        } else {
            self.keys_down.remove(&name);
        }
    }

    pub fn add_motion(&mut self, dx: f32, dy: f32) {
        self.motion[0] += dx;
        self.motion[1] += dy;
    }

    pub fn clear_motion(&mut self) {
        self.motion = [0.0; 2];
    }

    pub fn add_scroll(&mut self, dx: f32, dy: f32) {
        self.scroll_accum[0] += dx;
        self.scroll_accum[1] += dy;
    }

    pub fn take_scroll(&mut self) -> [f32; 2] {
        std::mem::take(&mut self.scroll_accum)
    }

    pub fn add_text(&mut self, text: &str) {
        kardyn_core::input::append_text_input(&mut self.pending_text, text);
    }

    pub fn clear_text(&mut self) {
        self.pending_text.clear();
    }

    pub fn clear_inputs(&mut self) {
        self.clear_text();
        self.motion = [0.0; 2];
        self.keys_down.clear();
        self.buffered_presses.clear();
        self.prev_gamepad_buttons.clear();
        self.scroll_accum = [0.0, 0.0];
    }

    pub fn sync_fixed_dt(&mut self, fixed_dt: f32) -> bool {
        if fixed_dt.to_bits() != self.clock.fixed_dt().to_bits() {
            self.clock = SimClock::new(fixed_dt).with_max_substeps(self.clock.max_substeps());
            return true;
        }
        false
    }

    pub fn on_hot_reload(&mut self, fixed_dt: f32) {
        self.clear_text();
        self.sync_fixed_dt(fixed_dt);
        if self.paused_on_error {
            self.paused_on_error = false;
            self.clock.clear_accumulator();
        }
    }

    pub fn on_reset(&mut self, fixed_dt: f32) {
        self.clock = SimClock::new(fixed_dt).with_max_substeps(self.clock.max_substeps());
        self.paused_on_error = false;
        self.user_paused = false;
        self.pending_single_steps = 0;
        self.clear_inputs();
    }

    pub fn toggle_user_pause(&mut self) -> bool {
        self.user_paused = !self.user_paused;
        self.clock.clear_accumulator();
        self.user_paused
    }

    pub fn request_single_step(&mut self) {
        if !self.user_paused {
            self.user_paused = true;
            self.clock.clear_accumulator();
        }
        self.pending_single_steps = self.pending_single_steps.saturating_add(1);
    }

    pub fn advance_frame<H: WindowHost>(
        &mut self,
        host: &mut H,
        frame_dt: f32,
        input: &FrameInput<'_>,
        mut on_rumble: impl FnMut(f32, f32),
    ) -> FrameStepReport {
        if !host.accepts_text() || input.free_cam_active {
            self.clear_text();
        }
        if self.paused_on_error {
            return FrameStepReport {
                steps_executed: 0,
                alpha: self.clock.alpha(),
                fixed_dt_changed: false,
                paused_on_error: true,
            };
        }

        if !input.free_cam_active {
            for button in input.gamepad_buttons {
                if !self.prev_gamepad_buttons.contains(button) {
                    self.buffered_presses.insert(button.clone());
                }
            }
        }
        self.prev_gamepad_buttons.clone_from(input.gamepad_buttons);

        let steps = if self.user_paused {
            let s = self.pending_single_steps;
            self.pending_single_steps = 0;
            s
        } else {
            self.clock.accumulate(frame_dt)
        };

        let scale = if input.scale_factor.is_finite() && input.scale_factor > 0.0 {
            input.scale_factor
        } else {
            1.0
        };
        let mut steps_executed = 0;
        let mut fixed_dt_changed = false;

        let no_axes = BTreeMap::new();
        let gamepad_axes = if input.free_cam_active {
            &no_axes
        } else {
            input.gamepad_axes
        };
        for step_idx in 0..steps {
            let mut effective_keys = if input.free_cam_active {
                BTreeSet::new()
            } else {
                self.keys_down.clone()
            };
            if !input.free_cam_active {
                effective_keys.extend(input.gamepad_buttons.iter().cloned());
            }
            if step_idx == 0 && !self.buffered_presses.is_empty() {
                if !input.free_cam_active {
                    effective_keys.extend(self.buffered_presses.iter().cloned());
                }
                self.buffered_presses.clear();
            }
            let scroll = if step_idx == 0 && !input.free_cam_active {
                std::mem::take(&mut self.scroll_accum)
            } else {
                [0.0, 0.0]
            };
            let mut axes;
            let menu = host.has_menu() || host.owns_shortcuts();
            let capture = input.pointer_captured && step_idx == 0;
            let input_axes = if capture || menu || scale != 1.0 {
                axes = gamepad_axes.clone();
                if menu {
                    // Store viewport metrics with the pointer for deterministic replays.
                    axes.insert("uiWidth".into(), input.viewport_size[0] as f32);
                    axes.insert("uiHeight".into(), input.viewport_size[1] as f32);
                }
                // A script can open a new menu on this tick.
                if scale != 1.0 {
                    axes.insert("uiScale".into(), scale);
                }
                let motion = if capture {
                    std::mem::take(&mut self.motion)
                } else {
                    [0.0; 2]
                };
                if capture && !input.free_cam_active && !menu {
                    axes.insert("lookX".into(), motion[0] * 0.002);
                    axes.insert("lookY".into(), motion[1] * 0.002);
                }
                &axes
            } else {
                gamepad_axes
            };
            let text = if host.accepts_text() && !input.free_cam_active {
                std::mem::take(&mut self.pending_text)
            } else {
                self.clear_text();
                String::new()
            };
            if let Err(err) = host.step_tick_with_text_input(
                &effective_keys,
                input_axes,
                self.mouse_pos,
                scroll,
                &text,
            ) {
                eprintln!(
                    "[sim] paused on error (press R to reset or edit script to hot-reload): {err}"
                );
                self.paused_on_error = true;
                self.clock.clear_accumulator();
                break;
            }
            steps_executed += 1;
            if let Some((strength, seconds)) = host.take_rumble() {
                on_rumble(strength, seconds);
            }
            if self.sync_fixed_dt(host.fixed_dt()) {
                fixed_dt_changed = true;
                break;
            }
        }

        FrameStepReport {
            steps_executed,
            alpha: self.clock.alpha(),
            fixed_dt_changed,
            paused_on_error: self.paused_on_error,
        }
    }
}

struct GpuSurfaceState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    core: RenderCore,
}

/// Native text protocol state. Preedit is transient and never enters the log.
#[derive(Default)]
struct NativeTextInput {
    composing: bool,
    modifiers: ModifiersState,
}

impl NativeTextInput {
    fn ime(&mut self, scheduler: &mut FixedStepScheduler, ime: Ime) {
        match ime {
            Ime::Preedit(text, _) => self.composing = !text.is_empty(),
            Ime::Commit(text) => {
                scheduler.add_text(&text);
                self.composing = false;
            }
            Ime::Disabled => self.composing = false,
            Ime::Enabled => {}
        }
    }

    fn shortcut_active(&self) -> bool {
        self.modifiers.super_key() || (self.modifiers.control_key() && !self.modifiers.alt_key())
    }

    fn accepts_key_press(&self, text_focused: bool) -> bool {
        !(self.composing || text_focused && self.shortcut_active())
    }

    fn key_text(
        &self,
        scheduler: &mut FixedStepScheduler,
        state: ElementState,
        text: Option<&str>,
    ) {
        if state == ElementState::Pressed
            && !self.composing
            && !self.shortcut_active()
            && let Some(text) = text
        {
            scheduler.add_text(text);
        }
    }
}

struct WindowRunner<H: WindowHost> {
    cfg: WindowConfig,
    quality: QualitySettings,
    host: H,
    scheduler: FixedStepScheduler,
    prev_mouse_pos: [f32; 2],
    pointer_lock: bool,
    captured: bool,
    window_focused: bool,
    text_focused: bool,
    native_text: NativeTextInput,
    gamepad: GamepadPoller,
    free_cam: Option<FreeFlyCamera>,
    show_colliders: bool,
    show_stats: bool,
    show_inspector: bool,
    inspector_index: usize,
    ema_frame_ms: f32,
    frame_history: FrameHistory,
    last_frame: Instant,
    last_reload_poll: Instant,
    stream_bridge: crate::streaming::WindowStreamBridge,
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
                    required_features: adapter.features()
                        & (wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::PIPELINE_CACHE),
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

        let mut core = RenderCore::with_quality(device, queue, format, self.quality);
        if let Some(stream_cfg) = self
            .host
            .streaming_config()
            .or_else(crate::streaming::window_env_config)
        {
            core.enable_streaming(stream_cfg)?;
        }
        self.gpu = Some(GpuSurfaceState {
            window,
            surface,
            config,
            core,
        });
        // Reset frame timestamp after GPU setup so startup latency does not burn simulation ticks.
        self.last_frame = Instant::now();
        Ok(())
    }

    fn sync_text_focus(&mut self) {
        let focused = self.window_focused && self.host.accepts_text() && self.free_cam.is_none();
        if focused != self.text_focused {
            self.scheduler.clear_text();
            self.native_text.composing = false;
            self.text_focused = focused;
            if let Some(gpu) = &self.gpu {
                gpu.window.set_ime_allowed(focused);
            }
        }
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        self.sync_text_focus();
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        let now = Instant::now();
        let frame_dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        let raw_frame_ms = frame_dt * 1000.0;
        self.frame_history.push(raw_frame_ms);
        let frame_ms = raw_frame_ms.clamp(0.1, 250.0);
        self.ema_frame_ms = if self.ema_frame_ms <= 0.0 {
            frame_ms
        } else {
            self.ema_frame_ms * 0.9 + frame_ms * 0.1
        };

        if now.duration_since(self.last_reload_poll) >= Duration::from_millis(150) {
            self.last_reload_poll = now;
            match self.host.check_hot_reload() {
                Ok(true) => {
                    self.scheduler.on_hot_reload(self.host.fixed_dt());
                    gpu.core.check_asset_hot_reload();
                }
                Ok(false) => {}
                Err(err) => {
                    eprintln!("[hot-reload] error (keeping previous state): {err}");
                }
            }
        }

        let mouse_pos = self.scheduler.mouse_pos();
        let mouse_delta = [
            mouse_pos[0] - self.prev_mouse_pos[0],
            mouse_pos[1] - self.prev_mouse_pos[1],
        ];
        self.prev_mouse_pos = mouse_pos;

        let free_cam_active = self.free_cam.is_some();
        if !self.scheduler.is_paused_on_error() {
            self.gamepad.poll();
            let frame_input = FrameInput {
                gamepad_buttons: self.gamepad.buttons_down(),
                gamepad_axes: self.gamepad.axes(),
                viewport_size: [gpu.config.width, gpu.config.height],
                scale_factor: gpu.window.scale_factor() as f32,
                free_cam_active,
                pointer_captured: self.captured,
            };
            let gamepad = &self.gamepad;
            self.scheduler.advance_frame(
                &mut self.host,
                frame_dt,
                &frame_input,
                |strength, seconds| gamepad.rumble(strength, seconds),
            );
        }

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated => {
                gpu.surface.configure(&gpu.core.device, &gpu.config);
                return;
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                // A lost surface cannot be reconfigured. The native window may already
                // be gone even before winit delivers Destroyed; finalize the host on exit.
                eprintln!("[window] surface lost; closing window");
                self.gpu = None;
                event_loop.exit();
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
            self.scheduler.clear_motion();
        }
        let mut snapshot = self.host.snapshot();
        if let Some(fc) = self.free_cam.as_mut() {
            let scroll_y = self.scheduler.take_scroll()[1];
            fc.update(
                snapshot.mode,
                frame_dt,
                self.scheduler.keys_down(),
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

        let frame_input = WindowRenderFrameInput {
            width: gpu.config.width,
            height: gpu.config.height,
            show_stats: self.show_stats,
            free_cam: self.free_cam.is_some(),
            show_colliders: self.show_colliders,
            user_paused: self.scheduler.is_user_paused(),
            ema_frame_ms: self.ema_frame_ms,
            fallback_asset_root: self.cfg.asset_root.as_deref(),
        };
        if let Err(err) = render_window_frame(
            &mut gpu.core,
            &mut self.host,
            &mut self.stream_bridge,
            &self.frame_history,
            &view,
            &mut snapshot,
            &cam,
            &frame_input,
        ) {
            eprintln!("[render] error: {err}");
            return;
        }

        gpu.core.queue.present(frame);
    }
}

struct WindowRenderFrameInput<'a> {
    width: u32,
    height: u32,
    show_stats: bool,
    free_cam: bool,
    show_colliders: bool,
    user_paused: bool,
    ema_frame_ms: f32,
    fallback_asset_root: Option<&'a Path>,
}

fn prepare_window_frame_streaming_and_hud<H: WindowHost>(
    core: &mut RenderCore,
    host: &mut H,
    stream_bridge: &mut crate::streaming::WindowStreamBridge,
    frame_history: &FrameHistory,
    snapshot: &mut WorldSnapshot,
    input: &WindowRenderFrameInput<'_>,
) -> Option<crate::StreamStatus> {
    // Consume the reset before accepting worker results for the new scene.
    if host.take_asset_reset() {
        core.invalidate_all_assets();
        *stream_bridge = crate::streaming::WindowStreamBridge::new();
    }
    let stream_status = if core.is_streaming_enabled() {
        core.poll_streaming();
        let status = core.streaming_status();
        if let (Some(status), Some(prefetcher)) = (&status, core.streaming_prefetcher()) {
            host.on_streaming_update(status, &prefetcher);
            for line in stream_bridge.collect_new_error_lines(status) {
                eprintln!("{line}");
            }
        }
        status
    } else {
        None
    };
    let extra_stats = if input.show_stats {
        crate::streaming::WindowStreamBridge::format_extra_stats(
            host.debug_stats_summary(),
            stream_status.as_ref(),
        )
    } else {
        None
    };
    append_debug_hud(
        &mut snapshot.hud,
        &DebugHudState {
            show_stats: input.show_stats,
            free_cam: input.free_cam,
            show_colliders: input.show_colliders,
            user_paused: input.user_paused,
            ema_frame_ms: input.ema_frame_ms,
            tick: snapshot.tick,
            entity_count: snapshot.entities.len(),
            extra_stats: extra_stats.as_deref(),
            viewport_width: input.width,
            viewport_height: input.height,
        },
        frame_history,
    );
    stream_status
}

#[allow(clippy::too_many_arguments)]
fn render_window_frame<H: WindowHost>(
    core: &mut RenderCore,
    host: &mut H,
    stream_bridge: &mut crate::streaming::WindowStreamBridge,
    frame_history: &FrameHistory,
    view: &wgpu::TextureView,
    snapshot: &mut WorldSnapshot,
    camera: &CameraDesc,
    input: &WindowRenderFrameInput<'_>,
) -> Result<(), RenderError> {
    prepare_window_frame_streaming_and_hud(
        core,
        host,
        stream_bridge,
        frame_history,
        snapshot,
        input,
    );
    let asset_root = host.asset_root().or(input.fallback_asset_root);

    let mut encoder = core
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("kardyn-window-encoder"),
        });

    core.render_into_view_with_streaming_poll(
        &mut encoder,
        view,
        input.width,
        input.height,
        snapshot,
        camera,
        asset_root,
        false,
    )?;

    core.queue.submit(Some(encoder.finish()));
    Ok(())
}

impl<H: WindowHost> ApplicationHandler for WindowRunner<H> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if !event_loop.exiting()
            && self.gpu.is_none()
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
            self.scheduler.add_motion(delta.0 as f32, delta.1 as f32);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if event_loop.exiting() {
            return;
        }
        // Do not touch the native window (including IME state) after destruction.
        if matches!(event, WindowEvent::Destroyed) {
            self.gpu = None;
            event_loop.exit();
            return;
        }
        self.sync_text_focus();
        match event {
            WindowEvent::Focused(true) => {
                self.window_focused = true;
                self.sync_text_focus();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.native_text.modifiers = modifiers.state();
            }
            WindowEvent::Ime(ime) => {
                if self.text_focused {
                    self.native_text.ime(&mut self.scheduler, ime);
                }
            }
            WindowEvent::CloseRequested => {
                if !self.host.allow_close() {
                    return;
                }
                event_loop.exit();
            }
            WindowEvent::Focused(false) => {
                self.window_focused = false;
                self.native_text = NativeTextInput::default();
                self.sync_text_focus();
                if self.captured
                    && let Some(gpu) = &self.gpu
                {
                    let _ = gpu
                        .window
                        .set_cursor_grab(winit::window::CursorGrabMode::None);
                    gpu.window.set_cursor_visible(true);
                }
                self.captured = false;
                self.scheduler.clear_inputs();
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(gpu) = &self.gpu {
                    let w = gpu.config.width.max(1) as f64;
                    let h = gpu.config.height.max(1) as f64;
                    self.scheduler.set_mouse_pos([
                        (position.x / w).clamp(0.0, 1.0) as f32,
                        (position.y / h).clamp(0.0, 1.0) as f32,
                    ]);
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
                    self.scheduler.set_key(name, state == ElementState::Pressed);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x, y),
                    MouseScrollDelta::PixelDelta(pos) => {
                        ((pos.x / 32.0) as f32, (pos.y / 32.0) as f32)
                    }
                };
                self.scheduler.add_scroll(dx, dy);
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
                        physical_key,
                        state,
                        repeat,
                        text,
                        ..
                    },
                is_synthetic,
                ..
            } => {
                if !self.window_focused || is_synthetic {
                    return;
                }
                if self.text_focused {
                    self.native_text
                        .key_text(&mut self.scheduler, state, text.as_deref());
                }
                if state == ElementState::Pressed
                    && !self.native_text.accepts_key_press(self.text_focused)
                {
                    return;
                }
                let PhysicalKey::Code(code) = physical_key else {
                    return;
                };
                if repeat {
                    return;
                }
                if state == ElementState::Pressed
                    && code == KeyCode::Escape
                    && !self.text_focused
                    && !self.native_text.shortcut_active()
                {
                    if !self.host.allow_close() {
                        return;
                    }
                    event_loop.exit();
                    return;
                }
                if state == ElementState::Pressed
                    && !self.host.owns_shortcuts()
                    && !self.text_focused
                    && !self.native_text.shortcut_active()
                    && (code == KeyCode::F8
                        || (code == KeyCode::KeyR
                            && (!self.pointer_lock || self.scheduler.is_paused_on_error())))
                {
                    match self.host.on_reset() {
                        Ok(()) => {
                            self.scheduler.on_reset(self.host.fixed_dt());
                            if let Some(gpu) = self.gpu.as_mut() {
                                gpu.core.check_asset_hot_reload();
                            }
                        }
                        Err(err) => eprintln!("[reset] error: {err}"),
                    }
                    return;
                }
                if state == ElementState::Pressed
                    && !self.host.owns_shortcuts()
                    && !self.text_focused
                    && !self.native_text.shortcut_active()
                {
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
                            toggle_stats(&mut self.show_stats);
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
                            let paused = self.scheduler.toggle_user_pause();
                            println!(
                                "[debug] simulation {}",
                                if paused {
                                    "PAUSED (press F6 to step 1 tick)"
                                } else {
                                    "RESUMED"
                                }
                            );
                            return;
                        }
                        KeyCode::F6 => {
                            self.scheduler.request_single_step();
                            return;
                        }
                        _ => {}
                    }
                }
                if let Some(name) = keycode_name(code) {
                    self.scheduler.set_key(name, state == ElementState::Pressed);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop);
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.gpu = None;
        // A failed startup must not replace an existing recording with an empty log.
        if self.error.is_none()
            && let Err(err) = self.host.on_exit()
        {
            self.error = Some(err.to_string());
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !event_loop.exiting()
            && let Some(gpu) = &self.gpu
        {
            gpu.window.request_redraw();
        }
    }
}

/// Launch an interactive window loop until the user closes the window or presses Escape.
pub fn run_windowed<H: WindowHost>(cfg: WindowConfig, host: H) -> Result<(), RenderError> {
    run_windowed_with_quality(cfg, host, QualitySettings::from_env())
}

/// Launch an interactive window loop with explicit desktop graphics quality settings.
pub fn run_windowed_with_quality<H: WindowHost>(
    cfg: WindowConfig,
    host: H,
    quality: QualitySettings,
) -> Result<(), RenderError> {
    let fixed_dt = host.fixed_dt();
    let event_loop = EventLoop::new().map_err(|e| RenderError::Window(e.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut runner = WindowRunner {
        cfg,
        quality: quality.sanitized(),
        pointer_lock: host.snapshot().camera.pointer_lock,
        captured: false,
        window_focused: true,
        text_focused: false,
        native_text: NativeTextInput::default(),
        host,
        scheduler: FixedStepScheduler::new(fixed_dt),
        prev_mouse_pos: [0.5, 0.5],
        gamepad: GamepadPoller::new(),
        free_cam: None,
        show_colliders: false,
        show_stats: false,
        show_inspector: false,
        inspector_index: 0,
        ema_frame_ms: 16.6,
        frame_history: FrameHistory::new(),
        last_frame: Instant::now(),
        last_reload_poll: Instant::now(),
        stream_bridge: crate::streaming::WindowStreamBridge::new(),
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
        KeyCode::KeyR => "KeyR",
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
        KeyCode::Backspace => "Backspace",
        KeyCode::Delete => "Delete",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::Escape => "Escape",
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
    fn text_input_native_protocol_and_scheduler_deliver_once_and_clear_focus_loss() {
        let mut host = RecordingHost::new(1.0 / 60.0);
        host.accepts_text = true;
        let mut scheduler = FixedStepScheduler::new(host.fixed_dt());
        let mut native = NativeTextInput::default();
        let buttons = BTreeSet::new();
        let axes = BTreeMap::new();
        let frame = FrameInput {
            gamepad_buttons: &buttons,
            gamepad_axes: &axes,
            viewport_size: [800, 600],
            scale_factor: 1.,
            free_cam_active: false,
            pointer_captured: false,
        };
        native.key_text(&mut scheduler, ElementState::Pressed, Some("é"));
        native.key_text(&mut scheduler, ElementState::Released, Some("é"));
        native.ime(&mut scheduler, Ime::Enabled);
        native.ime(&mut scheduler, Ime::Preedit("か".into(), Some((3, 3))));
        native.key_text(&mut scheduler, ElementState::Pressed, Some("duplicate"));
        native.ime(&mut scheduler, Ime::Preedit("".into(), None));
        native.ime(&mut scheduler, Ime::Commit("漢🙂".into()));
        scheduler.advance_frame(&mut host, 0., &frame, |_, _| {});
        assert!(host.text.is_empty());
        scheduler.advance_frame(&mut host, 1. / 30., &frame, |_, _| {});
        assert_eq!(host.text, ["é漢🙂", ""]);
        // Legitimate identical commits on the next tick must survive.
        native.ime(&mut scheduler, Ime::Commit("é漢🙂".into()));
        scheduler.advance_frame(&mut host, 1. / 60., &frame, |_, _| {});
        assert_eq!(host.text.last().unwrap(), "é漢🙂");
        scheduler.add_text("stale");
        scheduler.clear_inputs();
        scheduler.advance_frame(&mut host, 1. / 60., &frame, |_, _| {});
        assert_eq!(host.text.last().unwrap(), "");
        scheduler.add_text("unfocused");
        host.accepts_text = false;
        scheduler.advance_frame(&mut host, 0., &frame, |_, _| {});
        host.accepts_text = true;
        scheduler.advance_frame(&mut host, 1. / 60., &frame, |_, _| {});
        assert_eq!(host.text.last().unwrap(), "");
        native.modifiers = ModifiersState::CONTROL;
        native.key_text(&mut scheduler, ElementState::Pressed, Some("c"));
        native.modifiers = ModifiersState::SUPER;
        native.key_text(&mut scheduler, ElementState::Pressed, Some("v"));
        assert!(scheduler.pending_text.is_empty());
        native.modifiers = ModifiersState::CONTROL | ModifiersState::ALT;
        native.key_text(&mut scheduler, ElementState::Pressed, Some("€"));
        assert_eq!(scheduler.pending_text, "€");
        scheduler.add_text(&"🙂".repeat(4096));
        assert!(scheduler.pending_text.len() <= kardyn_core::input::MAX_TEXT_INPUT_BYTES);
    }

    #[test]
    fn text_input_ime_switching_and_shortcut_controls() {
        let mut native = NativeTextInput::default();
        let mut scheduler = FixedStepScheduler::new(1. / 60.);
        native.ime(&mut scheduler, Ime::Enabled);
        // X11 still delivers ordinary keyboard text while IME is enabled.
        native.key_text(&mut scheduler, ElementState::Pressed, Some("a"));
        native.ime(&mut scheduler, Ime::Preedit("か".into(), Some((3, 3))));
        assert!(!native.accepts_key_press(true));
        native.key_text(&mut scheduler, ElementState::Pressed, Some("uncommitted"));
        native.ime(&mut scheduler, Ime::Disabled);
        assert!(native.accepts_key_press(true));
        native.key_text(&mut scheduler, ElementState::Pressed, Some("é"));
        native.ime(&mut scheduler, Ime::Enabled);
        native.ime(&mut scheduler, Ime::Preedit("".into(), None));
        native.ime(&mut scheduler, Ime::Commit("漢".into()));
        assert_eq!(scheduler.pending_text, "aé漢");
        for modifiers in [ModifiersState::CONTROL, ModifiersState::SUPER] {
            native.modifiers = modifiers;
            assert!(native.shortcut_active());
            assert!(!native.accepts_key_press(true));
            native.key_text(&mut scheduler, ElementState::Pressed, Some("v"));
        }
        assert_eq!(scheduler.pending_text, "aé漢");
        native.modifiers = ModifiersState::CONTROL | ModifiersState::ALT;
        assert!(!native.shortcut_active());
        assert!(native.accepts_key_press(true));
        native.key_text(&mut scheduler, ElementState::Pressed, Some("€"));
        assert_eq!(scheduler.pending_text, "aé漢€");
    }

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

    struct RecordedStep {
        keys: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
        scroll: [f32; 2],
    }

    struct RecordingHost {
        fixed_dt: f32,
        next_fixed_dt_at: Option<(usize, f32)>,
        fail_on_step: Option<usize>,
        steps: Vec<RecordedStep>,
        rumble: Option<(f32, f32)>,
        accepts_text: bool,
        text: Vec<String>,
    }

    impl RecordingHost {
        fn new(fixed_dt: f32) -> Self {
            Self {
                fixed_dt,
                next_fixed_dt_at: None,
                fail_on_step: None,
                steps: Vec::new(),
                rumble: None,
                accepts_text: false,
                text: Vec::new(),
            }
        }
    }

    impl WindowHost for RecordingHost {
        fn accepts_text(&self) -> bool {
            self.accepts_text
        }

        fn step_tick_with_text_input(
            &mut self,
            keys: &BTreeSet<String>,
            axes: &BTreeMap<String, f32>,
            mouse: [f32; 2],
            scroll: [f32; 2],
            text: &str,
        ) -> anyhow::Result<()> {
            self.text.push(text.to_owned());
            self.step_tick_with_input(keys, axes, mouse, scroll)
        }

        fn take_rumble(&mut self) -> Option<(f32, f32)> {
            self.rumble.take()
        }

        fn fixed_dt(&self) -> f32 {
            self.fixed_dt
        }

        fn step_tick(&mut self, keys_down: &BTreeSet<String>) -> anyhow::Result<()> {
            self.step_tick_with_input(keys_down, &BTreeMap::new(), [0.5, 0.5], [0.0, 0.0])
        }

        fn step_tick_with_input(
            &mut self,
            keys_down: &BTreeSet<String>,
            axes: &BTreeMap<String, f32>,
            _mouse_pos: [f32; 2],
            scroll_delta: [f32; 2],
        ) -> anyhow::Result<()> {
            let next_idx = self.steps.len() + 1;
            if self.fail_on_step == Some(next_idx) {
                anyhow::bail!("simulated step error at {next_idx}");
            }
            self.steps.push(RecordedStep {
                keys: keys_down.clone(),
                axes: axes.clone(),
                scroll: scroll_delta,
            });
            if let Some((at, new_dt)) = self.next_fixed_dt_at
                && next_idx == at
            {
                self.fixed_dt = new_dt;
            }
            Ok(())
        }

        fn check_hot_reload(&mut self) -> anyhow::Result<bool> {
            Ok(false)
        }

        fn snapshot(&self) -> WorldSnapshot {
            unimplemented!("not needed for scheduler tests")
        }

        fn on_reset(&mut self) -> anyhow::Result<()> {
            self.steps.clear();
            Ok(())
        }

        fn on_exit(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn fixed_step_scheduler_buffers_keyboard_and_gamepad_taps_across_zero_step_frames() {
        let mut host = RecordingHost::new(1.0 / 60.0);
        let mut sched = FixedStepScheduler::new(host.fixed_dt());
        let empty_buttons = BTreeSet::new();
        let empty_axes = BTreeMap::new();
        let pad_attack: BTreeSet<String> = ["GamepadWest".into()].into();

        // 240 Hz frame 1: brief keyboard tap + gamepad press, zero simulation steps run.
        sched.set_key("KeyJ", true);
        sched.set_key("KeyJ", false);
        sched.add_scroll(0.0, 1.5);
        sched.add_motion(50.0, -25.0);
        let r1 = sched.advance_frame(
            &mut host,
            1.0 / 240.0,
            &FrameInput {
                gamepad_buttons: &pad_attack,
                gamepad_axes: &empty_axes,
                viewport_size: [1280, 720],
                scale_factor: 1.0,
                free_cam_active: false,
                pointer_captured: true,
            },
            |_, _| {},
        );
        assert_eq!(r1.steps_executed, 0);

        // 240 Hz frame 2: gamepad button released before the next fixed tick arrives.
        let r2 = sched.advance_frame(
            &mut host,
            1.0 / 240.0,
            &FrameInput {
                gamepad_buttons: &empty_buttons,
                gamepad_axes: &empty_axes,
                viewport_size: [1280, 720],
                scale_factor: 1.0,
                free_cam_active: false,
                pointer_captured: true,
            },
            |_, _| {},
        );
        assert_eq!(r2.steps_executed, 0);

        // 30 Hz catch-up frame (2 substeps): buffered keyboard tap, gamepad tap, scroll, and look
        // must land once on substep 0 and be cleared for substep 1.
        let r3 = sched.advance_frame(
            &mut host,
            1.0 / 30.0,
            &FrameInput {
                gamepad_buttons: &empty_buttons,
                gamepad_axes: &empty_axes,
                viewport_size: [1280, 720],
                scale_factor: 1.0,
                free_cam_active: false,
                pointer_captured: true,
            },
            |_, _| {},
        );
        assert_eq!(r3.steps_executed, 2);
        assert_eq!(host.steps.len(), 2);
        assert!(host.steps[0].keys.contains("KeyJ"));
        assert!(host.steps[0].keys.contains("GamepadWest"));
        assert_eq!(host.steps[0].scroll, [0.0, 1.5]);
        assert!((host.steps[0].axes["lookX"] - 0.1).abs() < 1e-6);
        assert!(host.steps[1].keys.is_empty());
        assert_eq!(host.steps[1].scroll, [0.0, 0.0]);
        assert!(!host.steps[1].axes.contains_key("lookX"));
    }

    #[test]
    fn free_camera_suppresses_gameplay_axes_and_buttons_but_preserves_ui_scale() {
        let dt = 1.0 / 60.0;
        let mut host = RecordingHost::new(dt);
        let mut sched = FixedStepScheduler::new(dt);
        let input = FrameInput {
            gamepad_buttons: &BTreeSet::from(["GamepadEast".into()]),
            gamepad_axes: &BTreeMap::from([("GamepadLeftX".into(), 0.75)]),
            viewport_size: [1280, 720],
            scale_factor: 2.0,
            free_cam_active: true,
            pointer_captured: true,
        };
        sched.set_key("KeyW", true);
        sched.add_motion(25., 33.);
        sched.advance_frame(&mut host, dt, &input, |_, _| {});
        assert!(host.steps[0].keys.is_empty());
        assert_eq!(host.steps[0].axes, BTreeMap::from([("uiScale".into(), 2.)]));
        let gameplay = FrameInput {
            free_cam_active: false,
            ..input
        };
        sched.advance_frame(&mut host, dt, &gameplay, |_, _| {});
        assert!(host.steps[1].keys.contains("GamepadEast"));
        assert_eq!(host.steps[1].axes["GamepadLeftX"], 0.75);
        assert_eq!(host.steps[1].axes["lookX"], 0.);
    }

    #[test]
    fn fixed_step_scheduler_syncs_scene_fixed_dt_changes_and_clears_pause_accumulator() {
        let mut host = RecordingHost::new(1.0 / 60.0);
        host.next_fixed_dt_at = Some((1, 1.0 / 120.0));
        let mut sched = FixedStepScheduler::new(host.fixed_dt());
        let empty_buttons = BTreeSet::new();
        let empty_axes = BTreeMap::new();
        let frame_input = FrameInput {
            gamepad_buttons: &empty_buttons,
            gamepad_axes: &empty_axes,
            viewport_size: [1280, 720],
            scale_factor: 1.0,
            free_cam_active: false,
            pointer_captured: false,
        };

        // 30 Hz frame would normally execute 2 ticks at 60 Hz, but tick 1 transitions to 120 Hz.
        let r1 = sched.advance_frame(&mut host, 1.0 / 30.0, &frame_input, |_, _| {});
        assert_eq!(r1.steps_executed, 1);
        assert!(r1.fixed_dt_changed);
        assert_eq!(sched.fixed_dt().to_bits(), (1.0_f32 / 120.0).to_bits());

        // Next 60 Hz frame must now schedule 2 ticks under the new 120 Hz fixed_dt.
        let r2 = sched.advance_frame(&mut host, 1.0 / 60.0, &frame_input, |_, _| {});
        assert_eq!(r2.steps_executed, 2);
        assert_eq!(host.steps.len(), 3);

        // Accumulate partial time, pause, single-step, then unpause: no phantom catch-up tick.
        let r3 = sched.advance_frame(&mut host, 0.007, &frame_input, |_, _| {});
        assert_eq!(r3.steps_executed, 0);
        assert!(sched.alpha() > 0.8);
        assert!(sched.toggle_user_pause());
        assert_eq!(sched.alpha(), 0.0);
        sched.request_single_step();
        let r4 = sched.advance_frame(&mut host, 0.05, &frame_input, |_, _| {});
        assert_eq!(r4.steps_executed, 1);
        assert!(!sched.toggle_user_pause());
        let r5 = sched.advance_frame(&mut host, 0.002, &frame_input, |_, _| {});
        assert_eq!(r5.steps_executed, 0);
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
            let dir = std::env::temp_dir().join(format!(
                "kardyn-window-test-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_test_png(path: &Path, rgba: [u8; 4]) {
        let file = std::fs::File::create(path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 4, 4);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        let mut data = Vec::with_capacity(4 * 4 * 4);
        for _ in 0..16 {
            data.extend_from_slice(&rgba);
        }
        writer.write_image_data(&data).unwrap();
    }

    fn empty_test_snapshot() -> WorldSnapshot {
        WorldSnapshot {
            scene_name: "window-stream-test".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.04, 0.06, 0.1, 1.0],
            camera: CameraDesc::default(),
            lighting: Default::default(),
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
            persistent_entities: vec![],
            logs: vec![],
        }
    }

    fn wait_until_ready(core: &RenderCore, expected_ready: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let st = core.streaming_status().expect("streaming enabled");
            if st.ready_to_commit >= expected_ready && st.queued == 0 && st.active_workers == 0 {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {expected_ready} ready completions; status={st:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    struct StreamingSpyHost {
        reset_assets: bool,
        updates: Vec<crate::StreamStatus>,
        prefetch_on_update: Option<(usize, PathBuf)>,
    }

    impl WindowHost for StreamingSpyHost {
        fn take_asset_reset(&mut self) -> bool {
            std::mem::take(&mut self.reset_assets)
        }

        fn fixed_dt(&self) -> f32 {
            1.0 / 60.0
        }

        fn step_tick(&mut self, _: &BTreeSet<String>) -> anyhow::Result<()> {
            Ok(())
        }

        fn check_hot_reload(&mut self) -> anyhow::Result<bool> {
            Ok(false)
        }

        fn snapshot(&self) -> WorldSnapshot {
            empty_test_snapshot()
        }

        fn on_streaming_update(
            &mut self,
            status: &crate::StreamStatus,
            prefetcher: &crate::StreamPrefetcher,
        ) {
            let call_idx = self.updates.len();
            self.updates.push(status.clone());
            if let Some((target_idx, path)) = &self.prefetch_on_update
                && *target_idx == call_idx
            {
                let _ = prefetcher.prefetch_texture(path);
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    let st = prefetcher.status();
                    if st.queued == 0 && st.active_workers == 0 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }

        fn on_reset(&mut self) -> anyhow::Result<()> {
            Ok(())
        }

        fn on_exit(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn hud_contains(hud: &[HudItem], needle: &str) -> bool {
        hud.iter().any(|item| match item {
            HudItem::Text { text, .. } => text.contains(needle),
            _ => false,
        })
    }

    #[test]
    fn prepare_window_frame_streaming_updates_host_and_f3_hud_once_per_poll() {
        let dir = TempDir::new("prepare-poll");
        let p1 = dir.path().join("a.png");
        let p2 = dir.path().join("b.png");
        let p3 = dir.path().join("c.png");
        write_test_png(&p1, [255, 40, 40, 255]);
        write_test_png(&p2, [40, 255, 40, 255]);
        write_test_png(&p3, [40, 40, 255, 255]);

        let mut renderer = crate::HeadlessRenderer::new().unwrap();
        renderer
            .enable_streaming(
                crate::StreamConfig::default()
                    .with_max_workers(1)
                    .with_max_commits_per_poll(Some(1)),
            )
            .unwrap();
        let prefetcher = renderer.streaming_prefetcher().unwrap();
        assert_eq!(
            prefetcher.prefetch_texture(&p1),
            crate::StreamSubmit::Queued
        );
        assert_eq!(
            prefetcher.prefetch_texture(&p2),
            crate::StreamSubmit::Queued
        );
        assert_eq!(
            prefetcher.prefetch_texture(&p3),
            crate::StreamSubmit::Queued
        );
        wait_until_ready(&renderer.core, 3);

        let mut host = StreamingSpyHost {
            reset_assets: false,
            updates: Vec::new(),
            prefetch_on_update: None,
        };
        let mut bridge = crate::streaming::WindowStreamBridge::new();
        let history = FrameHistory::new();
        let input = WindowRenderFrameInput {
            width: 320,
            height: 200,
            show_stats: true,
            free_cam: false,
            show_colliders: false,
            user_paused: false,
            ema_frame_ms: 16.6,
            fallback_asset_root: Some(dir.path()),
        };

        let mut snap = empty_test_snapshot();
        let status = prepare_window_frame_streaming_and_hud(
            &mut renderer.core,
            &mut host,
            &mut bridge,
            &history,
            &mut snap,
            &input,
        )
        .expect("streaming status");

        assert_eq!(status.cached_textures, 1);
        assert_eq!(status.ready_to_commit, 2);
        assert_eq!(host.updates.len(), 1);
        assert_eq!(host.updates[0], status);
        assert!(
            hud_contains(&snap.hud, "stream: 1 ready | 2 loading | 0 err"),
            "F3 HUD should reflect the single pre-render poll, got {:?}",
            snap.hud
        );

        // One old texture is resident and two completions are still queued.
        host.reset_assets = true;
        let status = prepare_window_frame_streaming_and_hud(
            &mut renderer.core,
            &mut host,
            &mut bridge,
            &history,
            &mut snap,
            &input,
        )
        .unwrap();
        assert_eq!(status.cached_textures, 0);
        assert_eq!(status.ready_to_commit, 0);
        assert_eq!(
            prefetcher.prefetch_texture(&p1),
            crate::StreamSubmit::Queued
        );
        wait_until_ready(&renderer.core, 1);
        let status = prepare_window_frame_streaming_and_hud(
            &mut renderer.core,
            &mut host,
            &mut bridge,
            &history,
            &mut snap,
            &input,
        )
        .unwrap();
        assert_eq!(status.cached_textures, 1);
    }

    #[test]
    fn headless_render_to_rgba_polls_streaming_once_per_frame() {
        let dir = TempDir::new("headless-poll");
        let p1 = dir.path().join("a.png");
        let p2 = dir.path().join("b.png");
        let p3 = dir.path().join("c.png");
        write_test_png(&p1, [255, 40, 40, 255]);
        write_test_png(&p2, [40, 255, 40, 255]);
        write_test_png(&p3, [40, 40, 255, 255]);

        let mut renderer = crate::HeadlessRenderer::new().unwrap();
        renderer
            .enable_streaming(
                crate::StreamConfig::default()
                    .with_max_workers(1)
                    .with_max_commits_per_poll(Some(1)),
            )
            .unwrap();
        assert_eq!(renderer.prefetch_texture(&p1), crate::StreamSubmit::Queued);
        assert_eq!(renderer.prefetch_texture(&p2), crate::StreamSubmit::Queued);
        assert_eq!(renderer.prefetch_texture(&p3), crate::StreamSubmit::Queued);
        wait_until_ready(&renderer.core, 3);

        let snap = empty_test_snapshot();
        for expected_committed in 1..=3usize {
            let _ = renderer
                .render_to_rgba(&snap, &snap.camera, 64, 64, Some(dir.path()))
                .unwrap();
            let st = renderer.streaming_status().unwrap();
            assert_eq!(st.cached_textures, expected_committed);
            assert_eq!(st.ready_to_commit, 3 - expected_committed);
        }
    }

    #[test]
    fn window_render_frame_polls_streaming_once_and_preserves_host_and_hud_visibility() {
        let dir = TempDir::new("window-single-poll");
        let p1 = dir.path().join("a.png");
        let p2 = dir.path().join("b.png");
        let p3 = dir.path().join("c.png");
        let p4 = dir.path().join("d.png");
        write_test_png(&p1, [255, 40, 40, 255]);
        write_test_png(&p2, [40, 255, 40, 255]);
        write_test_png(&p3, [40, 40, 255, 255]);
        write_test_png(&p4, [240, 220, 40, 255]);

        let mut renderer = crate::HeadlessRenderer::new().unwrap();
        renderer
            .enable_streaming(
                crate::StreamConfig::default()
                    .with_max_workers(1)
                    .with_max_commits_per_poll(Some(1)),
            )
            .unwrap();
        let prefetcher = renderer.streaming_prefetcher().unwrap();
        assert_eq!(
            prefetcher.prefetch_texture(&p1),
            crate::StreamSubmit::Queued
        );
        assert_eq!(
            prefetcher.prefetch_texture(&p2),
            crate::StreamSubmit::Queued
        );
        assert_eq!(
            prefetcher.prefetch_texture(&p3),
            crate::StreamSubmit::Queued
        );
        wait_until_ready(&renderer.core, 3);

        let target = renderer
            .core
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("kardyn-window-single-poll-target"),
                size: wgpu::Extent3d {
                    width: 320,
                    height: 200,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: renderer.core.color_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());

        let mut host = StreamingSpyHost {
            reset_assets: false,
            updates: Vec::new(),
            // On frame 3 (call index 2), prefetch a 4th asset and wait for decode inside
            // on_streaming_update to verify it is not prematurely committed in the same frame.
            prefetch_on_update: Some((2, p4.clone())),
        };
        let mut bridge = crate::streaming::WindowStreamBridge::new();
        let history = FrameHistory::new();
        let input = WindowRenderFrameInput {
            width: 320,
            height: 200,
            show_stats: true,
            free_cam: false,
            show_colliders: false,
            user_paused: false,
            ema_frame_ms: 16.6,
            fallback_asset_root: Some(dir.path()),
        };

        for frame_idx in 0..3usize {
            let expected_committed = frame_idx + 1;
            let expected_remaining = 3 - expected_committed;
            let mut snap = empty_test_snapshot();
            let cam = snap.camera.clone();
            render_window_frame(
                &mut renderer.core,
                &mut host,
                &mut bridge,
                &history,
                &view,
                &mut snap,
                &cam,
                &input,
            )
            .unwrap();

            assert_eq!(host.updates.len(), expected_committed);
            assert_eq!(host.updates[frame_idx].cached_textures, expected_committed);
            assert_eq!(host.updates[frame_idx].ready_to_commit, expected_remaining);
            let expected_hud = format!(
                "stream: {expected_committed} ready | {expected_remaining} loading | 0 err"
            );
            assert!(
                hud_contains(&snap.hud, &expected_hud),
                "frame {frame_idx} F3 HUD should match {expected_hud:?}, got {:?}",
                snap.hud
            );

            let post_status = renderer.streaming_status().unwrap();
            assert_eq!(
                post_status.cached_textures, expected_committed,
                "render_window_frame must commit at most max_commits_per_poll assets per frame"
            );
            if frame_idx < 2 {
                assert_eq!(post_status.ready_to_commit, expected_remaining);
            } else {
                // Frame 3 prefetched p4 inside on_streaming_update and waited for decode;
                // it must wait until frame 4 rather than committing during frame 3's render.
                assert_eq!(post_status.ready_to_commit, 1);
            }
        }

        // Frame 4 commits the 4th texture prefetched during frame 3's on_streaming_update.
        let mut snap = empty_test_snapshot();
        let cam = snap.camera.clone();
        render_window_frame(
            &mut renderer.core,
            &mut host,
            &mut bridge,
            &history,
            &view,
            &mut snap,
            &cam,
            &input,
        )
        .unwrap();
        assert_eq!(host.updates.len(), 4);
        assert_eq!(host.updates[3].cached_textures, 4);
        assert_eq!(host.updates[3].ready_to_commit, 0);
        assert!(hud_contains(
            &snap.hud,
            "stream: 4 ready | 0 loading | 0 err"
        ));
        let final_status = renderer.streaming_status().unwrap();
        assert_eq!(final_status.cached_textures, 4);
        assert_eq!(final_status.ready_to_commit, 0);
    }
}
