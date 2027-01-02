//! Embedded QuickJS-ng (`rquickjs`) runtime and TypeScript gameplay host with
//! relative module loading, transactional hot reload, deterministic JS globals,
//! and strict `null` semantics matching `sdk/kardyn.d.ts`.

pub mod abilities;
pub mod combat;
pub mod components;
pub mod inventory;
pub mod navigation;
pub mod network;
pub mod order;
pub mod pool;
pub mod third_person;
use third_person::{Motion, MotorInput, OrbitInput, OrbitView};
pub mod transpile;

use kardyn_core::animation::Parameter;
use kardyn_core::animation_motion::{AnimationEvent, MotionSpec};
use kardyn_core::combat::{MeleeSpec, TargetArc};
use kardyn_core::{
    CollisionEvent, DeterministicRng, ParticleEmitterDesc, RaySpan, RaycastHit, RoundImpact,
    RoundSpec, TrailDesc,
};
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{CatchResultExt, Context, Ctx, Function, Module, Object, Runtime, Value};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use thiserror::Error;

pub use transpile::transpile_typescript;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpatialQuery {
    pub origin: [f32; 3],
    pub radius: Option<f32>,
    pub direction: Option<[f32; 3]>,
    pub half_angle_deg: Option<f32>,
    pub layers: Option<u32>,
    pub occluders: Option<u32>,
    pub exclude: Option<String>,
    pub target: Option<String>,
}

const DEFAULT_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_STACK_LIMIT_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_HOOK_TIMEOUT_MS: u64 = 2_000;

#[derive(Debug, Error)]
pub enum ScriptError {
    #[error("failed to read script {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("TypeScript transpile error: {0}")]
    Transpile(String),
    #[error("QuickJS runtime error: {0}")]
    Runtime(String),
    #[error("script assertion failed: {0}")]
    AssertionFailed(String),
}

/// Entity state exposed to scripts through the coarse `world` API.
#[derive(Debug, Clone)]
pub struct ScriptEntityView {
    pub name: String,
    pub tags: Vec<String>,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
}

/// Dynamic entity spawn request sent from TypeScript or MCP.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnEntitySpec {
    /// Name of a scene mesh to reuse without exposing filesystem access to scripts.
    #[serde(default)]
    pub mesh_source: Option<String>,
    pub name: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default)]
    pub body_type: Option<String>,
    #[serde(default = "default_one")]
    pub mass: f32,
    #[serde(default = "default_friction")]
    pub friction: f32,
    #[serde(default = "default_restitution")]
    pub restitution: f32,
    #[serde(default)]
    pub fixed_rotation: bool,
    #[serde(default)]
    pub ccd: bool,
    #[serde(default)]
    pub shape: Option<String>,
    #[serde(default)]
    pub half_extents: Option<[f32; 3]>,
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub half_height: Option<f32>,
    #[serde(default = "default_layer")]
    pub layer: u32,
    #[serde(default = "default_mask")]
    pub mask: u32,
    #[serde(default = "default_color")]
    pub color: [f32; 4],
    #[serde(default)]
    pub linear_velocity: [f32; 3],
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub parent_bone: Option<String>,
}

fn default_layer() -> u32 {
    1
}

fn default_mask() -> u32 {
    u32::MAX
}

fn default_one() -> f32 {
    1.0
}

fn default_friction() -> f32 {
    0.5
}

fn default_restitution() -> f32 {
    0.2
}

fn default_color() -> [f32; 4] {
    [0.85, 0.85, 0.9, 1.0]
}

/// Replace an animation mix or adjust a single continuous control.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum MixControl {
    Configure(Option<kardyn_core::mixing::AnimationMix>),
    Blend(f32),
    Layer { index: usize, weight: f32 },
}

/// Runtime animation playback command sent from TypeScript.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationControlSpec {
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default)]
    pub playing: Option<bool>,
    #[serde(default)]
    pub looping: Option<bool>,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub reset_time: bool,
    #[serde(default)]
    pub blend_duration: Option<f32>,
}

/// Runtime point-light / spotlight create/update command sent from TypeScript.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PointLightUpdateSpec {
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    #[serde(default)]
    pub color: Option<[f32; 3]>,
    #[serde(default)]
    pub intensity: Option<f32>,
    #[serde(default)]
    pub range: Option<f32>,
    #[serde(default)]
    pub direction: Option<Option<[f32; 3]>>,
    #[serde(default)]
    pub cone_deg: Option<Option<f32>>,
    #[serde(default)]
    pub shadow_caster: Option<bool>,
}

/// Runtime post-processing update command sent from TypeScript.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostProcessUpdateSpec {
    #[serde(default)]
    pub tonemap: Option<bool>,
    #[serde(default)]
    pub exposure: Option<f32>,
    #[serde(default)]
    pub bloom_intensity: Option<f32>,
    #[serde(default)]
    pub bloom_threshold: Option<f32>,
    #[serde(default)]
    pub fog_color: Option<Option<[f32; 3]>>,
    #[serde(default)]
    pub fog_start: Option<f32>,
    #[serde(default)]
    pub fog_end: Option<f32>,
    #[serde(default)]
    pub ssao_intensity: Option<f32>,
    #[serde(default)]
    pub ssao_radius: Option<f32>,
    pub contact_shadows: Option<f32>,
    pub decals: Option<Vec<kardyn_core::scene::Decal>>,
}

/// Deterministic particle burst command sent from TypeScript.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParticleBurstSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<kardyn_core::particles::ParticleProfile>,
    #[serde(default)]
    pub tail_offset: [f32; 3],
    #[serde(default)]
    pub streak_seconds: f32,
    #[serde(default)]
    pub camera_space: bool,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub velocity: [f32; 3],
    #[serde(default = "default_particle_spread")]
    pub spread: f32,
    #[serde(default = "default_particle_count")]
    pub count: u32,
    #[serde(default = "default_particle_color")]
    pub color: [f32; 4],
    #[serde(default = "default_particle_size")]
    pub size: f32,
    #[serde(default = "default_particle_lifetime")]
    pub lifetime: f32,
    #[serde(default = "default_particle_gravity_scale")]
    pub gravity_scale: f32,
}

fn default_particle_spread() -> f32 {
    1.5
}
fn default_particle_count() -> u32 {
    12
}
fn default_particle_color() -> [f32; 4] {
    [1.0, 0.72, 0.25, 1.0]
}
fn default_particle_size() -> f32 {
    0.16
}
fn default_particle_lifetime() -> f32 {
    0.6
}
fn default_particle_gravity_scale() -> f32 {
    0.4
}

/// Character controller sweep options sent from TypeScript.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterMoveOptionsSpec {
    pub capsule_half_height: Option<f32>,
    #[serde(default = "default_max_slope_deg")]
    pub max_slope_deg: f32,
    #[serde(default = "default_step_height")]
    pub step_height: f32,
    #[serde(default = "default_skin_width")]
    pub skin_width: f32,
    #[serde(default = "default_max_slides")]
    pub max_slides: u32,
}

fn default_max_slope_deg() -> f32 {
    45.0
}
fn default_step_height() -> f32 {
    0.3
}
fn default_skin_width() -> f32 {
    0.02
}
fn default_max_slides() -> u32 {
    4
}

impl Default for CharacterMoveOptionsSpec {
    fn default() -> Self {
        Self {
            capsule_half_height: None,
            max_slope_deg: default_max_slope_deg(),
            step_height: default_step_height(),
            skin_width: default_skin_width(),
            max_slides: default_max_slides(),
        }
    }
}

/// Character controller sweep result returned to TypeScript.
#[derive(Debug, Clone, Copy)]
pub struct ScriptCharacterMoveResult {
    pub capsule_half_height: Option<f32>,
    pub position: [f32; 3],
    pub grounded: bool,
    pub hit_wall: bool,
    pub hit_ceiling: bool,
    pub ground_normal: [f32; 3],
}

/// Result of reading and validating a save slot. Only Loaded changes live progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotLoad {
    Loaded,
    Missing,
    Invalid,
    Unavailable,
}

/// Host interface implemented by the simulation runtime and called by JS scripts.
pub trait ScriptHost {
    fn network_snapshot(&self) -> network::SessionSnapshot {
        network::SessionSnapshot::default()
    }
    fn network_submit_input(&mut self, _input: network::LocalInput) -> bool {
        false
    }
    fn tick(&self) -> u64;
    fn dt(&self) -> f32;
    fn elapsed_secs(&self) -> f64;
    fn has_replay(&self) -> bool {
        false
    }
    fn is_test(&self) -> bool {
        false
    }
    fn get_entity(&self, name: &str) -> Option<ScriptEntityView>;
    fn list_entities(&self) -> Vec<ScriptEntityView>;
    fn find_by_tag(&self, tag: &str) -> Vec<ScriptEntityView> {
        self.list_entities()
            .into_iter()
            .filter(|e| e.tags.iter().any(|t| t == tag))
            .collect()
    }
    fn set_position(&mut self, name: &str, pos: [f32; 3]) -> bool;
    fn set_rotation_deg(&mut self, _name: &str, _rot_deg: [f32; 3]) -> bool {
        false
    }
    fn set_scale(&mut self, _name: &str, _scale: [f32; 3]) -> bool {
        false
    }
    fn set_color(&mut self, _name: &str, _color: [f32; 4]) -> bool {
        false
    }
    fn set_emissive(&mut self, _name: &str, _emissive: [f32; 3]) -> bool {
        false
    }
    fn set_velocity(&mut self, name: &str, vel: [f32; 3]) -> bool;
    fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) -> bool;
    fn set_angular_velocity(&mut self, _name: &str, _angular_velocity: [f32; 3]) -> bool {
        false
    }
    fn apply_angular_impulse(&mut self, _name: &str, _impulse: [f32; 3]) -> bool {
        false
    }
    fn spawn_entity(&mut self, _spec: SpawnEntitySpec) -> bool {
        false
    }
    fn despawn_entity(&mut self, _name: &str) -> bool {
        false
    }
    fn set_parent(&mut self, _child: &str, _parent: Option<&str>, _bone: Option<&str>) -> bool {
        false
    }
    /// Change only the vertical field of view of a 3D camera, in degrees.
    fn set_camera_fov(&mut self, _degrees: f32) {}
    fn set_camera(&mut self, _pos: [f32; 3], _target: [f32; 3], _ortho_height: Option<f32>) {}
    fn shake_camera(&mut self, _intensity: f32, _duration: f32) {}
    fn set_post_process(&mut self, _spec: PostProcessUpdateSpec) {}
    fn save_slot(&mut self, _slot: &str) -> bool {
        false
    }
    fn load_slot(&mut self, _slot: &str) -> bool {
        false
    }
    fn load_slot_status(&mut self, slot: &str) -> SlotLoad {
        if self.load_slot(slot) {
            SlotLoad::Loaded
        } else {
            SlotLoad::Unavailable
        }
    }
    fn debug_clear(&mut self) {}
    fn debug_line(&mut self, _start: [f32; 3], _end: [f32; 3], _color: [f32; 4]) {}
    fn debug_box(&mut self, _center: [f32; 3], _half_extents: [f32; 3], _color: [f32; 4]) {}
    fn debug_sphere(&mut self, _center: [f32; 3], _radius: f32, _color: [f32; 4]) {}
    fn move_third_person(&mut self, _name: &str, _input: MotorInput) -> Option<Motion> {
        None
    }
    fn orbit_camera(&mut self, _name: &str, _input: OrbitInput) -> Option<OrbitView> {
        None
    }
    fn move_character(
        &mut self,
        _name: &str,
        _delta: [f32; 3],
        _options: CharacterMoveOptionsSpec,
    ) -> Option<ScriptCharacterMoveResult> {
        None
    }
    fn play_sound(&mut self, _clip: String, _volume: f32, _pitch: f32) {}
    fn play_sound_on_bus(&mut self, clip: String, volume: f32, pitch: f32, bus: Option<&str>) {
        if bus.is_none() {
            self.play_sound(clip, volume, pitch);
        }
    }
    fn play_sound_at(
        &mut self,
        _clip: String,
        _position: [f32; 3],
        _volume: f32,
        _pitch: f32,
        _max_distance: f32,
        _radius: f32,
    ) {
    }
    #[allow(clippy::too_many_arguments)]
    fn play_sound_at_on_bus(
        &mut self,
        clip: String,
        position: [f32; 3],
        volume: f32,
        pitch: f32,
        max_distance: f32,
        radius: f32,
        bus: Option<&str>,
    ) {
        if bus.is_none() {
            self.play_sound_at(clip, position, volume, pitch, max_distance, radius);
        }
    }
    fn play_music(
        &mut self,
        _clip: String,
        _volume: f32,
        _looping: bool,
        _pitch: f32,
        _fade_secs: f32,
    ) {
    }
    fn stop_music(&mut self, _fade_secs: f32) {}
    fn transition_music(&mut self, _spec: kardyn_core::audio::MusicTransitionSpec) -> bool {
        false
    }
    fn set_audio_bus_volume(&mut self, _bus: &str, _volume: f32) -> bool {
        false
    }
    fn set_audio_bus_volume_ramp(&mut self, bus: &str, volume: f32, fade_secs: f32) -> bool {
        if fade_secs == 0.0 {
            self.set_audio_bus_volume(bus, volume)
        } else {
            false
        }
    }
    fn get_audio_bus_volume(&self, _bus: &str) -> f32 {
        1.0
    }
    fn set_audio_bus_filter(
        &mut self,
        _bus: &str,
        _spec: kardyn_core::audio::BusFilterSpec,
    ) -> bool {
        false
    }
    fn get_audio_bus_filter(&self, _bus: &str) -> kardyn_core::audio::BusFilterSpec {
        kardyn_core::audio::BusFilterSpec::default()
    }
    fn set_audio_bus_send(&mut self, _bus: &str, _level: f32, _fade_secs: f32) -> bool {
        false
    }
    fn get_audio_bus_send(&self, _bus: &str) -> f32 {
        0.0
    }
    fn set_audio_aux_effect(&mut self, _spec: kardyn_core::audio::AuxEffectSpec) -> bool {
        false
    }
    fn get_audio_aux_effect(&self) -> kardyn_core::audio::AuxEffectSpec {
        kardyn_core::audio::AuxEffectSpec::default()
    }
    fn preload_scene(&mut self, _path: String) -> bool {
        false
    }
    fn set_persistent(&mut self, _name: &str, _enabled: bool) -> bool {
        false
    }
    fn load_scene(&mut self, _relative_path: String) -> bool {
        false
    }
    fn state_get(&self, _key: &str) -> Option<String> {
        None
    }
    fn state_set(&mut self, _key: String, _json_value: String) {}
    fn state_delete(&mut self, _key: &str) -> bool {
        false
    }
    fn state_keys(&self) -> Vec<String> {
        Vec::new()
    }
    fn state_clear(&mut self) {}
    fn set_animation_motion(&mut self, _name: &str, _spec: Option<MotionSpec>) -> bool {
        false
    }
    fn animation_events(&self, _name: &str) -> Vec<AnimationEvent> {
        Vec::new()
    }
    fn root_motion(&self, _name: &str) -> Option<[f32; 3]> {
        None
    }
    fn animation_state(&self, _name: &str) -> Option<String> {
        None
    }
    fn set_animation_parameter(&mut self, _name: &str, _key: &str, _value: Parameter) -> bool {
        false
    }
    fn animation_mix(&mut self, _name: &str, _command: MixControl) -> bool {
        false
    }
    fn set_ik(&mut self, _name: &str, _chains: Vec<kardyn_core::ik::Chain>) -> bool {
        false
    }
    fn set_animation(&mut self, _name: &str, _spec: AnimationControlSpec) -> bool {
        false
    }
    fn set_light(&mut self, _name: &str, _spec: PointLightUpdateSpec) -> bool {
        false
    }
    fn set_emitter(&mut self, _name: &str, _spec: Option<ParticleEmitterDesc>) -> bool {
        false
    }
    fn set_trail(&mut self, _name: &str, _spec: Option<TrailDesc>) -> bool {
        false
    }
    fn spawn_particles(&mut self, _spec: ParticleBurstSpec) -> bool {
        false
    }
    fn set_menu(&mut self, _menu: Option<kardyn_core::menu::Menu>) -> bool {
        false
    }
    fn menu_action(&self) -> Option<kardyn_core::menu::Action> {
        None
    }
    fn is_paused(&self) -> bool {
        false
    }
    fn hud_clear(&mut self) {}
    fn hud_rect(&mut self, _x: f32, _y: f32, _w: f32, _h: f32, _color: [f32; 4]) {}
    #[allow(clippy::too_many_arguments)]
    fn hud_panel(
        &mut self,
        _x: f32,
        _y: f32,
        _w: f32,
        _h: f32,
        _fill: [f32; 4],
        _border: [f32; 4],
        _border_px: f32,
    ) {
    }
    /// Hosts without rounded geometry can keep drawing their regular panel.
    #[allow(clippy::too_many_arguments)]
    fn hud_rounded_panel(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: [f32; 4],
        border: [f32; 4],
        px: f32,
        _roundness: f32,
    ) {
        self.hud_panel(x, y, w, h, fill, border, px);
    }
    #[allow(clippy::too_many_arguments)]
    fn hud_bar(
        &mut self,
        _x: f32,
        _y: f32,
        _w: f32,
        _h: f32,
        _value: f32,
        _bg: [f32; 4],
        _fill: [f32; 4],
    ) {
    }
    fn hud_text(
        &mut self,
        _x: f32,
        _y: f32,
        _text: String,
        _scale: f32,
        _color: [f32; 4],
        _align: &str,
    ) {
    }
    fn bind_action(&mut self, _name: String, _keys: Vec<String>) -> bool {
        false
    }
    fn define_input_profile(
        &mut self,
        _name: String,
        _bindings: kardyn_core::input::ActionBindings,
    ) -> bool {
        false
    }
    fn switch_input_profile(&mut self, _name: &str) -> bool {
        false
    }
    fn rebind_input_profile(
        &mut self,
        _profile: &str,
        _action: String,
        _keys: Vec<String>,
    ) -> bool {
        false
    }
    fn active_input_profile(&self) -> String {
        "default".into()
    }
    fn input_profile_names(&self) -> Vec<String> {
        vec!["default".into()]
    }
    fn export_input_profiles(&self) -> String {
        String::new()
    }
    fn import_input_profiles(&mut self, _json: &str) -> bool {
        false
    }
    fn action_state(&self, _name: &str) -> (bool, bool) {
        (false, false)
    }
    fn rumble(&mut self, _strength: f32, _seconds: f32) {}
    fn configure_localization(&mut self, _json: &str) -> bool {
        false
    }
    fn set_locale(&mut self, _locale: &str) -> bool {
        false
    }
    fn locale(&self) -> String {
        "en".into()
    }
    fn translate(&self, key: &str, _params_json: &str) -> String {
        key.into()
    }
    fn setting(&self, _key: &str) -> Option<String> {
        None
    }
    fn set_setting(&mut self, _key: String, _value: String) -> bool {
        false
    }
    fn is_key_down(&self, _key: &str) -> bool {
        false
    }
    fn was_key_pressed(&self, _key: &str) -> bool {
        false
    }
    fn was_key_released(&self, _key: &str) -> bool {
        false
    }
    fn is_mouse_down(&self, _button: &str) -> bool {
        false
    }
    fn was_mouse_pressed(&self, _button: &str) -> bool {
        false
    }
    fn was_mouse_released(&self, _button: &str) -> bool {
        false
    }
    fn mouse_position(&self) -> [f32; 2] {
        [0.5, 0.5]
    }
    fn mouse_delta(&self) -> [f32; 2] {
        [0.0, 0.0]
    }
    fn scroll_delta(&self) -> [f32; 2] {
        [0.0, 0.0]
    }
    fn input_axis(&self, _name: &str) -> f32 {
        0.0
    }
    fn camera_ray(&self, _norm_x: f32, _norm_y: f32, _aspect: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0, 0.0, 0.0], [0.0, 0.0, -1.0])
    }
    fn raycast(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_distance: f32,
        exclude: Option<&str>,
    ) -> Option<RaycastHit>;
    fn ability(&mut self, _actor: &str, _request: abilities::Request) -> abilities::Reply {
        abilities::Reply::Unavailable
    }
    fn component_data(&mut self, _request: components::Request) -> components::Reply {
        components::Reply::Unavailable
    }
    fn inventory(&mut self, _request: inventory::Request) -> inventory::Reply {
        inventory::Reply::Unavailable
    }
    fn navigation(&mut self, _request: navigation::Request) -> navigation::Reply {
        navigation::Reply::Unavailable
    }
    fn navigation_status(&mut self, name: &str) -> &'static str {
        match self.navigation(navigation::Request::Status {
            name: name.to_owned(),
        }) {
            navigation::Reply::Status(status) => status,
            _ => "idle",
        }
    }
    fn pool(&mut self, _op: pool::Op<'_>) -> pool::Reply {
        pool::Reply::Unavailable
    }
    fn interaction_target(&self, _actor: &str, _arc: TargetArc) -> Option<String> {
        None
    }
    fn start_melee(&mut self, _actor: &str, _spec: MeleeSpec) -> bool {
        false
    }
    fn set_health(&mut self, _name: &str, _points: u32) -> bool {
        false
    }
    fn damage(&mut self, _name: &str, _amount: u32) -> Option<u32> {
        None
    }
    fn combat_state(&self, _name: &str) -> Option<combat::Status> {
        None
    }
    fn spatial_query(&self, _spec: SpatialQuery) -> Vec<String> {
        Vec::new()
    }
    fn raycast_all(
        &self,
        _origin: [f32; 3],
        _dir: [f32; 3],
        _range: f32,
        _exclude: Option<&str>,
    ) -> Vec<RaySpan> {
        Vec::new()
    }
    fn fire_round(&mut self, _spec: RoundSpec) -> Vec<RoundImpact> {
        Vec::new()
    }
    fn next_rand(&mut self) -> f32;
    fn log(&mut self, message: String);
    fn record_assertion_failure(&mut self, message: String);
    fn take_assertion_failure(&mut self) -> Option<String>;
}

/// Self-contained in-memory snapshot of an active script generation, capturing exact
/// canonical entry paths, module sources, and resolved import mappings so rollback and
/// replay stay 100% independent of the filesystem (even across symlinks or deletions).
#[derive(Debug, Default, Clone)]
pub struct ScriptSnapshot {
    pub entry_paths: Vec<PathBuf>,
    pub sources: BTreeMap<PathBuf, String>,
    pub resolved_imports: BTreeMap<(String, String), PathBuf>,
}

struct TsResolver {
    resolved_imports: Arc<Mutex<BTreeMap<(String, String), PathBuf>>>,
    virtual_snapshot: Option<Arc<ScriptSnapshot>>,
}

impl Resolver for TsResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if let Some(vs) = &self.virtual_snapshot {
            if let Some(mapped) = vs
                .resolved_imports
                .get(&(base.to_string(), name.to_string()))
            {
                if let Ok(mut map) = self.resolved_imports.lock() {
                    map.insert((base.to_string(), name.to_string()), mapped.clone());
                }
                return Ok(mapped.display().to_string());
            }
            let base_dir = Path::new(base).parent().unwrap_or_else(|| Path::new("."));
            let candidate_base = if name.starts_with('.') {
                normalize_lexical_path(&base_dir.join(name))
            } else if Path::new(name).is_absolute() {
                normalize_lexical_path(Path::new(name))
            } else {
                return Err(rquickjs::Error::new_resolving_message(
                    base,
                    name,
                    "only relative or absolute file imports are supported",
                ));
            };
            let resolved =
                resolve_virtual_ts_or_js_path(&candidate_base, &vs.sources).ok_or_else(|| {
                    rquickjs::Error::new_resolving_message(
                        base,
                        name,
                        format!("virtual module not found at {}", candidate_base.display()),
                    )
                })?;
            if let Ok(mut map) = self.resolved_imports.lock() {
                map.insert((base.to_string(), name.to_string()), resolved.clone());
            }
            return Ok(resolved.display().to_string());
        }

        let base_dir = Path::new(base).parent().unwrap_or_else(|| Path::new("."));

        let candidate_base = if name.starts_with('.') {
            normalize_lexical_path(&base_dir.join(name))
        } else if Path::new(name).is_absolute() {
            normalize_lexical_path(Path::new(name))
        } else {
            return Err(rquickjs::Error::new_resolving_message(
                base,
                name,
                "only relative or absolute file imports are supported",
            ));
        };

        let resolved = resolve_ts_or_js_path(&candidate_base).ok_or_else(|| {
            rquickjs::Error::new_resolving_message(
                base,
                name,
                format!("module not found at {}", candidate_base.display()),
            )
        })?;

        let canonical = std::fs::canonicalize(&resolved).unwrap_or(resolved);
        if let Ok(mut map) = self.resolved_imports.lock() {
            map.insert((base.to_string(), name.to_string()), canonical.clone());
        }
        Ok(canonical.display().to_string())
    }
}

struct TsLoader {
    tracked_deps: Arc<Mutex<BTreeSet<PathBuf>>>,
    loaded_sources: Arc<Mutex<BTreeMap<PathBuf, String>>>,
    virtual_snapshot: Option<Arc<ScriptSnapshot>>,
}

impl Loader for TsLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        let path = PathBuf::from(name);
        let src = if let Some(vs) = &self.virtual_snapshot {
            vs.sources.get(&path).cloned().ok_or_else(|| {
                rquickjs::Error::new_loading_message(name, "virtual module source missing")
            })?
        } else {
            std::fs::read_to_string(&path).map_err(|e| {
                rquickjs::Error::new_loading_message(name, format!("failed to read module: {e}"))
            })?
        };
        let js_source = if name.ends_with(".js") || name.ends_with(".mjs") {
            src.clone()
        } else {
            transpile_typescript(name, &src).map_err(|e| {
                rquickjs::Error::new_loading_message(name, format!("transpile error: {e}"))
            })?
        };
        if let Ok(mut deps) = self.tracked_deps.lock() {
            deps.insert(path.clone());
        }
        if let Ok(mut srcs) = self.loaded_sources.lock() {
            srcs.insert(path, src);
        }
        Module::declare(ctx.clone(), name, js_source)
    }
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_virtual_ts_or_js_path(
    base: &Path,
    sources: &BTreeMap<PathBuf, String>,
) -> Option<PathBuf> {
    if sources.contains_key(base) {
        return Some(base.to_path_buf());
    }
    for ext in ["ts", "js", "mjs"] {
        let with_ext = base.with_extension(ext);
        if sources.contains_key(&with_ext) {
            return Some(with_ext);
        }
    }
    for idx in ["index.ts", "index.js", "index.mjs"] {
        let p = base.join(idx);
        if sources.contains_key(&p) {
            return Some(p);
        }
    }
    None
}

/// Resolve a file, inferred extension or index before canonicalizing local aliases.
pub fn resolve_ts_or_js_path(base: &Path) -> Option<PathBuf> {
    if base.is_file() {
        return Some(base.to_path_buf());
    }
    for ext in ["ts", "js", "mjs"] {
        let with_ext = base.with_extension(ext);
        if with_ext.is_file() {
            return Some(with_ext);
        }
    }
    if base.is_dir() {
        for idx in ["index.ts", "index.js", "index.mjs"] {
            let p = base.join(idx);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Proxy host allowing candidate reload VMs to evaluate completely detached from the
/// live simulation host (preventing top-level module code from mutating entities, logs,
/// audio, or RNG state before throwing), then attaching to the live host atomically on commit.
struct SwitchableHost {
    order_trace: Option<Rc<RefCell<order::TickTrace>>>,
    live: Option<Rc<RefCell<dyn ScriptHost>>>,
    staged_rng: DeterministicRng,
    staged_logs: Vec<String>,
}

impl SwitchableHost {
    fn attached(host: Rc<RefCell<dyn ScriptHost>>) -> Self {
        Self {
            live: Some(host),
            staged_rng: DeterministicRng::from_seed(0x9e37_79b9),
            staged_logs: Vec::new(),
            order_trace: None,
        }
    }

    fn detached() -> Self {
        Self {
            live: None,
            staged_rng: DeterministicRng::from_seed(0x9e37_79b9),
            staged_logs: Vec::new(),
            order_trace: None,
        }
    }

    fn attach(&mut self, host: Rc<RefCell<dyn ScriptHost>>) {
        for msg in self.staged_logs.drain(..) {
            host.borrow_mut().log(msg);
        }
        self.live = Some(host);
    }
}

impl ScriptHost for SwitchableHost {
    fn network_snapshot(&self) -> network::SessionSnapshot {
        self.live
            .as_ref()
            .map_or_else(network::SessionSnapshot::default, |h| {
                h.borrow().network_snapshot()
            })
    }
    fn network_submit_input(&mut self, input: network::LocalInput) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().network_submit_input(input))
    }
    fn tick(&self) -> u64 {
        self.live.as_ref().map_or(0, |h| h.borrow().tick())
    }
    fn dt(&self) -> f32 {
        self.live.as_ref().map_or(0.0, |h| h.borrow().dt())
    }
    fn elapsed_secs(&self) -> f64 {
        self.live
            .as_ref()
            .map_or(0.0, |h| h.borrow().elapsed_secs())
    }
    fn has_replay(&self) -> bool {
        self.live.as_ref().is_some_and(|h| h.borrow().has_replay())
    }
    fn is_test(&self) -> bool {
        self.live.as_ref().is_some_and(|h| h.borrow().is_test())
    }
    fn get_entity(&self, name: &str) -> Option<ScriptEntityView> {
        self.live.as_ref().and_then(|h| h.borrow().get_entity(name))
    }
    fn list_entities(&self) -> Vec<ScriptEntityView> {
        self.live
            .as_ref()
            .map_or_else(Vec::new, |h| h.borrow().list_entities())
    }
    fn find_by_tag(&self, tag: &str) -> Vec<ScriptEntityView> {
        self.live
            .as_ref()
            .map_or_else(Vec::new, |h| h.borrow().find_by_tag(tag))
    }
    fn set_position(&mut self, name: &str, pos: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_position(name, pos))
    }
    fn set_rotation_deg(&mut self, name: &str, rot_deg: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_rotation_deg(name, rot_deg))
    }
    fn set_scale(&mut self, name: &str, scale: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_scale(name, scale))
    }
    fn set_color(&mut self, name: &str, color: [f32; 4]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_color(name, color))
    }
    fn set_emissive(&mut self, name: &str, emissive: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_emissive(name, emissive))
    }
    fn set_velocity(&mut self, name: &str, vel: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_velocity(name, vel))
    }
    fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().apply_impulse(name, impulse))
    }
    fn set_angular_velocity(&mut self, name: &str, angular_velocity: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_angular_velocity(name, angular_velocity))
    }
    fn apply_angular_impulse(&mut self, name: &str, impulse: [f32; 3]) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().apply_angular_impulse(name, impulse))
    }
    fn spawn_entity(&mut self, spec: SpawnEntitySpec) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().spawn_entity(spec))
    }
    fn despawn_entity(&mut self, name: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().despawn_entity(name))
    }
    fn set_parent(&mut self, child: &str, parent: Option<&str>, bone: Option<&str>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_parent(child, parent, bone))
    }
    fn set_camera_fov(&mut self, degrees: f32) {
        if let Some(h) = &self.live {
            h.borrow_mut().set_camera_fov(degrees);
        }
    }
    fn set_camera(&mut self, pos: [f32; 3], target: [f32; 3], ortho_height: Option<f32>) {
        if let Some(h) = &self.live {
            h.borrow_mut().set_camera(pos, target, ortho_height);
        }
    }
    fn shake_camera(&mut self, intensity: f32, duration: f32) {
        if let Some(h) = &self.live {
            h.borrow_mut().shake_camera(intensity, duration);
        }
    }
    fn set_post_process(&mut self, spec: PostProcessUpdateSpec) {
        if let Some(h) = &self.live {
            h.borrow_mut().set_post_process(spec);
        }
    }
    fn save_slot(&mut self, slot: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().save_slot(slot))
    }
    fn load_slot(&mut self, slot: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().load_slot(slot))
    }
    fn load_slot_status(&mut self, slot: &str) -> SlotLoad {
        self.live.as_ref().map_or(SlotLoad::Unavailable, |h| {
            h.borrow_mut().load_slot_status(slot)
        })
    }
    fn debug_clear(&mut self) {
        if let Some(h) = &self.live {
            h.borrow_mut().debug_clear();
        }
    }
    fn debug_line(&mut self, start: [f32; 3], end: [f32; 3], color: [f32; 4]) {
        if let Some(h) = &self.live {
            h.borrow_mut().debug_line(start, end, color);
        }
    }
    fn debug_box(&mut self, center: [f32; 3], half_extents: [f32; 3], color: [f32; 4]) {
        if let Some(h) = &self.live {
            h.borrow_mut().debug_box(center, half_extents, color);
        }
    }
    fn debug_sphere(&mut self, center: [f32; 3], radius: f32, color: [f32; 4]) {
        if let Some(h) = &self.live {
            h.borrow_mut().debug_sphere(center, radius, color);
        }
    }
    fn move_third_person(&mut self, name: &str, input: MotorInput) -> Option<Motion> {
        self.live
            .as_ref()?
            .borrow_mut()
            .move_third_person(name, input)
    }
    fn orbit_camera(&mut self, name: &str, input: OrbitInput) -> Option<OrbitView> {
        self.live.as_ref()?.borrow_mut().orbit_camera(name, input)
    }
    fn move_character(
        &mut self,
        name: &str,
        delta: [f32; 3],
        options: CharacterMoveOptionsSpec,
    ) -> Option<ScriptCharacterMoveResult> {
        self.live
            .as_ref()
            .and_then(|h| h.borrow_mut().move_character(name, delta, options))
    }
    fn play_sound(&mut self, clip: String, volume: f32, pitch: f32) {
        if let Some(h) = &self.live {
            h.borrow_mut().play_sound(clip, volume, pitch);
        }
    }
    fn play_sound_on_bus(&mut self, clip: String, volume: f32, pitch: f32, bus: Option<&str>) {
        if let Some(h) = &self.live {
            h.borrow_mut().play_sound_on_bus(clip, volume, pitch, bus);
        }
    }
    fn play_sound_at(
        &mut self,
        clip: String,
        position: [f32; 3],
        volume: f32,
        pitch: f32,
        max_distance: f32,
        radius: f32,
    ) {
        if let Some(h) = &self.live {
            h.borrow_mut()
                .play_sound_at(clip, position, volume, pitch, max_distance, radius);
        }
    }
    fn play_sound_at_on_bus(
        &mut self,
        clip: String,
        position: [f32; 3],
        volume: f32,
        pitch: f32,
        max_distance: f32,
        radius: f32,
        bus: Option<&str>,
    ) {
        if let Some(h) = &self.live {
            h.borrow_mut().play_sound_at_on_bus(
                clip,
                position,
                volume,
                pitch,
                max_distance,
                radius,
                bus,
            );
        }
    }
    fn play_music(&mut self, clip: String, volume: f32, looping: bool, pitch: f32, fade_secs: f32) {
        if let Some(h) = &self.live {
            h.borrow_mut()
                .play_music(clip, volume, looping, pitch, fade_secs);
        }
    }
    fn stop_music(&mut self, fade_secs: f32) {
        if let Some(h) = &self.live {
            h.borrow_mut().stop_music(fade_secs);
        }
    }
    fn transition_music(&mut self, spec: kardyn_core::audio::MusicTransitionSpec) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().transition_music(spec))
    }
    fn set_audio_bus_volume(&mut self, bus: &str, volume: f32) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_audio_bus_volume(bus, volume))
    }
    fn set_audio_bus_volume_ramp(&mut self, bus: &str, volume: f32, fade_secs: f32) -> bool {
        self.live.as_ref().is_some_and(|h| {
            h.borrow_mut()
                .set_audio_bus_volume_ramp(bus, volume, fade_secs)
        })
    }
    fn get_audio_bus_volume(&self, bus: &str) -> f32 {
        self.live
            .as_ref()
            .map(|h| h.borrow().get_audio_bus_volume(bus))
            .unwrap_or(1.0)
    }
    fn set_audio_bus_filter(&mut self, bus: &str, spec: kardyn_core::audio::BusFilterSpec) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_audio_bus_filter(bus, spec))
    }
    fn get_audio_bus_filter(&self, bus: &str) -> kardyn_core::audio::BusFilterSpec {
        self.live
            .as_ref()
            .map(|h| h.borrow().get_audio_bus_filter(bus))
            .unwrap_or_default()
    }
    fn set_audio_bus_send(&mut self, bus: &str, level: f32, fade_secs: f32) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_audio_bus_send(bus, level, fade_secs))
    }
    fn get_audio_bus_send(&self, bus: &str) -> f32 {
        self.live
            .as_ref()
            .map(|h| h.borrow().get_audio_bus_send(bus))
            .unwrap_or(0.0)
    }
    fn set_audio_aux_effect(&mut self, spec: kardyn_core::audio::AuxEffectSpec) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_audio_aux_effect(spec))
    }
    fn get_audio_aux_effect(&self) -> kardyn_core::audio::AuxEffectSpec {
        self.live
            .as_ref()
            .map(|h| h.borrow().get_audio_aux_effect())
            .unwrap_or_default()
    }
    fn preload_scene(&mut self, path: String) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().preload_scene(path))
    }
    fn set_persistent(&mut self, name: &str, enabled: bool) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_persistent(name, enabled))
    }
    fn load_scene(&mut self, relative_path: String) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().load_scene(relative_path))
    }
    fn state_get(&self, key: &str) -> Option<String> {
        self.live.as_ref().and_then(|h| h.borrow().state_get(key))
    }
    fn state_set(&mut self, key: String, json_value: String) {
        if let Some(h) = &self.live {
            if let Some(trace) = &self.order_trace {
                trace.borrow_mut().record("state.set", &key, None);
            }
            h.borrow_mut().state_set(key, json_value);
        }
    }
    fn state_delete(&mut self, key: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().state_delete(key))
    }
    fn state_keys(&self) -> Vec<String> {
        self.live
            .as_ref()
            .map_or_else(Vec::new, |h| h.borrow().state_keys())
    }
    fn state_clear(&mut self) {
        if let Some(h) = &self.live {
            h.borrow_mut().state_clear();
        }
    }
    fn set_animation_motion(&mut self, name: &str, spec: Option<MotionSpec>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_animation_motion(name, spec))
    }
    fn animation_events(&self, name: &str) -> Vec<AnimationEvent> {
        self.live
            .as_ref()
            .map(|h| h.borrow().animation_events(name))
            .unwrap_or_default()
    }
    fn root_motion(&self, name: &str) -> Option<[f32; 3]> {
        self.live.as_ref()?.borrow().root_motion(name)
    }
    fn animation_state(&self, name: &str) -> Option<String> {
        self.live.as_ref()?.borrow().animation_state(name)
    }
    fn set_animation_parameter(&mut self, name: &str, key: &str, value: Parameter) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_animation_parameter(name, key, value))
    }
    fn animation_mix(&mut self, name: &str, command: MixControl) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().animation_mix(name, command))
    }
    fn set_ik(&mut self, name: &str, chains: Vec<kardyn_core::ik::Chain>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_ik(name, chains))
    }
    fn set_animation(&mut self, name: &str, spec: AnimationControlSpec) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_animation(name, spec))
    }
    fn set_light(&mut self, name: &str, spec: PointLightUpdateSpec) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_light(name, spec))
    }
    fn set_emitter(&mut self, name: &str, spec: Option<ParticleEmitterDesc>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_emitter(name, spec))
    }
    fn set_trail(&mut self, name: &str, spec: Option<TrailDesc>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_trail(name, spec))
    }
    fn spawn_particles(&mut self, spec: ParticleBurstSpec) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().spawn_particles(spec))
    }
    fn set_menu(&mut self, menu: Option<kardyn_core::menu::Menu>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_menu(menu))
    }
    fn menu_action(&self) -> Option<kardyn_core::menu::Action> {
        self.live.as_ref().and_then(|h| h.borrow().menu_action())
    }
    fn is_paused(&self) -> bool {
        self.live.as_ref().is_some_and(|h| h.borrow().is_paused())
    }
    fn hud_clear(&mut self) {
        if let Some(h) = &self.live {
            h.borrow_mut().hud_clear();
        }
    }
    fn hud_rect(&mut self, x: f32, y: f32, w: f32, h_sz: f32, color: [f32; 4]) {
        if let Some(host) = &self.live {
            host.borrow_mut().hud_rect(x, y, w, h_sz, color);
        }
    }
    fn hud_panel(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h_sz: f32,
        fill: [f32; 4],
        border: [f32; 4],
        border_px: f32,
    ) {
        if let Some(host) = &self.live {
            host.borrow_mut()
                .hud_panel(x, y, w, h_sz, fill, border, border_px);
        }
    }
    fn hud_rounded_panel(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: [f32; 4],
        border: [f32; 4],
        px: f32,
        roundness: f32,
    ) {
        if let Some(host) = &self.live {
            host.borrow_mut()
                .hud_rounded_panel(x, y, w, h, fill, border, px, roundness);
        }
    }
    fn hud_bar(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h_sz: f32,
        value: f32,
        bg: [f32; 4],
        fill: [f32; 4],
    ) {
        if let Some(host) = &self.live {
            host.borrow_mut().hud_bar(x, y, w, h_sz, value, bg, fill);
        }
    }
    fn hud_text(&mut self, x: f32, y: f32, text: String, scale: f32, color: [f32; 4], align: &str) {
        if let Some(host) = &self.live {
            host.borrow_mut().hud_text(x, y, text, scale, color, align);
        }
    }
    fn bind_action(&mut self, name: String, keys: Vec<String>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().bind_action(name, keys))
    }
    fn define_input_profile(
        &mut self,
        name: String,
        bindings: kardyn_core::input::ActionBindings,
    ) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().define_input_profile(name, bindings))
    }
    fn switch_input_profile(&mut self, name: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().switch_input_profile(name))
    }
    fn rebind_input_profile(&mut self, profile: &str, action: String, keys: Vec<String>) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().rebind_input_profile(profile, action, keys))
    }
    fn active_input_profile(&self) -> String {
        self.live
            .as_ref()
            .map(|h| h.borrow().active_input_profile())
            .unwrap_or_else(|| "default".into())
    }
    fn input_profile_names(&self) -> Vec<String> {
        self.live
            .as_ref()
            .map(|h| h.borrow().input_profile_names())
            .unwrap_or_default()
    }
    fn export_input_profiles(&self) -> String {
        self.live
            .as_ref()
            .map(|h| h.borrow().export_input_profiles())
            .unwrap_or_default()
    }
    fn import_input_profiles(&mut self, json: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().import_input_profiles(json))
    }
    fn action_state(&self, name: &str) -> (bool, bool) {
        self.live
            .as_ref()
            .map(|h| h.borrow().action_state(name))
            .unwrap_or_default()
    }
    fn rumble(&mut self, strength: f32, seconds: f32) {
        if let Some(h) = &self.live {
            h.borrow_mut().rumble(strength, seconds);
        }
    }
    fn configure_localization(&mut self, json: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().configure_localization(json))
    }
    fn set_locale(&mut self, locale: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_locale(locale))
    }
    fn locale(&self) -> String {
        self.live
            .as_ref()
            .map(|h| h.borrow().locale())
            .unwrap_or_else(|| "en".into())
    }
    fn translate(&self, key: &str, params_json: &str) -> String {
        self.live
            .as_ref()
            .map(|h| h.borrow().translate(key, params_json))
            .unwrap_or_else(|| key.into())
    }
    fn setting(&self, key: &str) -> Option<String> {
        self.live.as_ref().and_then(|h| h.borrow().setting(key))
    }
    fn set_setting(&mut self, key: String, value: String) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_setting(key, value))
    }
    fn is_key_down(&self, key: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow().is_key_down(key))
    }
    fn was_key_pressed(&self, key: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow().was_key_pressed(key))
    }
    fn was_key_released(&self, key: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow().was_key_released(key))
    }
    fn is_mouse_down(&self, button: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow().is_mouse_down(button))
    }
    fn was_mouse_pressed(&self, button: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow().was_mouse_pressed(button))
    }
    fn was_mouse_released(&self, button: &str) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow().was_mouse_released(button))
    }
    fn mouse_position(&self) -> [f32; 2] {
        self.live
            .as_ref()
            .map_or([0.5, 0.5], |h| h.borrow().mouse_position())
    }
    fn mouse_delta(&self) -> [f32; 2] {
        self.live
            .as_ref()
            .map_or([0.0, 0.0], |h| h.borrow().mouse_delta())
    }
    fn scroll_delta(&self) -> [f32; 2] {
        self.live
            .as_ref()
            .map_or([0.0, 0.0], |h| h.borrow().scroll_delta())
    }
    fn input_axis(&self, name: &str) -> f32 {
        self.live
            .as_ref()
            .map_or(0.0, |h| h.borrow().input_axis(name))
    }
    fn camera_ray(&self, norm_x: f32, norm_y: f32, aspect: f32) -> ([f32; 3], [f32; 3]) {
        self.live
            .as_ref()
            .map_or(([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]), |h| {
                h.borrow().camera_ray(norm_x, norm_y, aspect)
            })
    }
    fn raycast(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_distance: f32,
        exclude: Option<&str>,
    ) -> Option<RaycastHit> {
        self.live
            .as_ref()
            .and_then(|h| h.borrow().raycast(origin, dir, max_distance, exclude))
    }
    fn ability(&mut self, actor: &str, request: abilities::Request) -> abilities::Reply {
        self.live
            .as_ref()
            .map(|h| h.borrow_mut().ability(actor, request))
            .unwrap_or_default()
    }
    fn component_data(&mut self, request: components::Request) -> components::Reply {
        self.live
            .as_ref()
            .map(|h| h.borrow_mut().component_data(request))
            .unwrap_or_default()
    }
    fn inventory(&mut self, request: inventory::Request) -> inventory::Reply {
        self.live
            .as_ref()
            .map(|h| h.borrow_mut().inventory(request))
            .unwrap_or_default()
    }
    fn navigation(&mut self, request: navigation::Request) -> navigation::Reply {
        self.live
            .as_ref()
            .map(|h| h.borrow_mut().navigation(request))
            .unwrap_or_default()
    }
    fn navigation_status(&mut self, name: &str) -> &'static str {
        self.live
            .as_ref()
            .map_or("idle", |h| h.borrow_mut().navigation_status(name))
    }
    fn pool(&mut self, op: pool::Op<'_>) -> pool::Reply {
        self.live
            .as_ref()
            .map(|h| h.borrow_mut().pool(op))
            .unwrap_or_default()
    }
    fn interaction_target(&self, actor: &str, arc: TargetArc) -> Option<String> {
        self.live.as_ref()?.borrow().interaction_target(actor, arc)
    }
    fn start_melee(&mut self, actor: &str, spec: MeleeSpec) -> bool {
        let accepted = self
            .live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().start_melee(actor, spec));
        if let Some(trace) = &self.order_trace {
            trace
                .borrow_mut()
                .record("startMelee", actor, Some(accepted));
        }
        accepted
    }
    fn set_health(&mut self, name: &str, points: u32) -> bool {
        self.live
            .as_ref()
            .is_some_and(|h| h.borrow_mut().set_health(name, points))
    }
    fn damage(&mut self, name: &str, amount: u32) -> Option<u32> {
        self.live.as_ref()?.borrow_mut().damage(name, amount)
    }
    fn combat_state(&self, name: &str) -> Option<combat::Status> {
        self.live.as_ref()?.borrow().combat_state(name)
    }
    fn spatial_query(&self, spec: SpatialQuery) -> Vec<String> {
        self.live
            .as_ref()
            .map(|h| h.borrow().spatial_query(spec))
            .unwrap_or_default()
    }
    fn raycast_all(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        range: f32,
        exclude: Option<&str>,
    ) -> Vec<RaySpan> {
        self.live
            .as_ref()
            .map(|h| h.borrow().raycast_all(origin, dir, range, exclude))
            .unwrap_or_default()
    }
    fn fire_round(&mut self, spec: RoundSpec) -> Vec<RoundImpact> {
        self.live
            .as_ref()
            .map(|h| h.borrow_mut().fire_round(spec))
            .unwrap_or_default()
    }
    fn next_rand(&mut self) -> f32 {
        match &self.live {
            Some(h) => h.borrow_mut().next_rand(),
            None => self.staged_rng.next_f32(),
        }
    }
    fn log(&mut self, message: String) {
        match &self.live {
            Some(h) => h.borrow_mut().log(message),
            None => self.staged_logs.push(message),
        }
    }
    fn record_assertion_failure(&mut self, message: String) {
        if let Some(h) = &self.live {
            h.borrow_mut().record_assertion_failure(message);
        }
    }
    fn take_assertion_failure(&mut self) -> Option<String> {
        self.live
            .as_ref()
            .and_then(|h| h.borrow_mut().take_assertion_failure())
    }
}

type HookOwners = BTreeMap<&'static str, Vec<(usize, &'static str)>>;

/// Self-contained QuickJS-ng VM instance.
///
/// Building a fresh detached VM for every reload guarantees true transactional isolation:
/// a candidate script that mutates globals, touches host APIs, consumes randomness, or throws
/// during module evaluation can never poison the active context, live host, module cache,
/// or dependency set, and all entry scripts in a generation share one consistent module graph.
struct JsVm {
    hook_owners: RefCell<HookOwners>,
    module_count: std::cell::Cell<usize>,
    has_init: std::cell::Cell<bool>,
    has_fixed_update: std::cell::Cell<bool>,
    has_after_update: std::cell::Cell<bool>,
    has_collision: std::cell::Cell<bool>,
    cached_meta: std::cell::Cell<Option<(u32, bool, bool)>>,
    _runtime: Runtime,
    context: Context,
    host_proxy: Rc<RefCell<SwitchableHost>>,
    entry_paths: Arc<Mutex<Vec<PathBuf>>>,
    tracked_deps: Arc<Mutex<BTreeSet<PathBuf>>>,
    loaded_sources: Arc<Mutex<BTreeMap<PathBuf, String>>>,
    resolved_imports: Arc<Mutex<BTreeMap<(String, String), PathBuf>>>,
    epoch: Instant,
    deadline_ms: Arc<AtomicU64>,
}

impl JsVm {
    fn new(
        host: Rc<RefCell<dyn ScriptHost>>,
        virtual_snapshot: Option<Arc<ScriptSnapshot>>,
    ) -> Result<Self, ScriptError> {
        Self::build(
            Rc::new(RefCell::new(SwitchableHost::attached(host))),
            virtual_snapshot,
        )
    }

    fn new_detached(virtual_snapshot: Option<Arc<ScriptSnapshot>>) -> Result<Self, ScriptError> {
        Self::build(
            Rc::new(RefCell::new(SwitchableHost::detached())),
            virtual_snapshot,
        )
    }

    fn build(
        host_proxy: Rc<RefCell<SwitchableHost>>,
        virtual_snapshot: Option<Arc<ScriptSnapshot>>,
    ) -> Result<Self, ScriptError> {
        let runtime = Runtime::new().map_err(|e| ScriptError::Runtime(e.to_string()))?;
        runtime.set_memory_limit(DEFAULT_MEMORY_LIMIT_BYTES);
        runtime.set_max_stack_size(DEFAULT_STACK_LIMIT_BYTES);

        let entry_paths = Arc::new(Mutex::new(Vec::new()));
        let tracked_deps = Arc::new(Mutex::new(BTreeSet::new()));
        let loaded_sources = Arc::new(Mutex::new(BTreeMap::new()));
        let resolved_imports = Arc::new(Mutex::new(BTreeMap::new()));
        runtime.set_loader(
            TsResolver {
                resolved_imports: resolved_imports.clone(),
                virtual_snapshot: virtual_snapshot.clone(),
            },
            TsLoader {
                tracked_deps: tracked_deps.clone(),
                loaded_sources: loaded_sources.clone(),
                virtual_snapshot,
            },
        );

        let epoch = Instant::now();
        let deadline_ms = Arc::new(AtomicU64::new(0));
        let deadline_ref = deadline_ms.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let limit = deadline_ref.load(Ordering::Relaxed);
            if limit == 0 {
                return false;
            }
            let elapsed = epoch.elapsed().as_millis() as u64;
            elapsed > limit
        })));

        let context = Context::full(&runtime).map_err(|e| ScriptError::Runtime(e.to_string()))?;
        let host_dyn: Rc<RefCell<dyn ScriptHost>> = host_proxy.clone();
        context.with(|ctx| install_in_ctx(ctx, host_dyn))?;

        Ok(Self {
            _runtime: runtime,
            hook_owners: RefCell::default(),
            module_count: std::cell::Cell::new(0),
            has_init: std::cell::Cell::new(false),
            has_fixed_update: std::cell::Cell::new(false),
            has_after_update: std::cell::Cell::new(false),
            has_collision: std::cell::Cell::new(false),
            cached_meta: std::cell::Cell::new(None),
            context,
            host_proxy,
            entry_paths,
            tracked_deps,
            loaded_sources,
            resolved_imports,
            epoch,
            deadline_ms,
        })
    }

    fn attach_live_host(&self, host: Rc<RefCell<dyn ScriptHost>>) {
        self.cached_meta.set(None);
        self.host_proxy.borrow_mut().attach(host);
    }

    fn arm_timeout(&self, timeout_ms: u64) {
        let now_ms = self.epoch.elapsed().as_millis() as u64;
        self.deadline_ms
            .store(now_ms.saturating_add(timeout_ms), Ordering::Relaxed);
    }

    fn clear_timeout(&self) {
        self.deadline_ms.store(0, Ordering::Relaxed);
    }

    fn append_module(
        &self,
        mod_name: &str,
        js_source: &str,
        timeout_ms: u64,
    ) -> Result<(), ScriptError> {
        self.arm_timeout(timeout_ms);
        let res = self.context.with(|ctx| -> Result<(), ScriptError> {
            let entry = eval_module_hooks(&ctx, mod_name, js_source)?;
            let globals = ctx.globals();
            let scripts: rquickjs::Array = globals.get("__kardyn_scripts").map_err(js_err)?;
            let len = scripts.len();
            for (hook, arr_name, flag) in [
                ("onInit", "__kardyn_hooks_init", &self.has_init),
                (
                    "onFixedUpdate",
                    "__kardyn_hooks_fixed",
                    &self.has_fixed_update,
                ),
                (
                    "onAfterFixedUpdate",
                    "__kardyn_hooks_after",
                    &self.has_after_update,
                ),
                (
                    "onCollision",
                    "__kardyn_hooks_collision",
                    &self.has_collision,
                ),
            ] {
                if let Ok(func) = entry.get::<_, Function>(hook) {
                    let hooks: rquickjs::Array = globals.get(arr_name).map_err(js_err)?;
                    let hlen = hooks.len();
                    hooks.set(hlen, func).map_err(js_err)?;
                    self.hook_owners
                        .borrow_mut()
                        .entry(arr_name)
                        .or_default()
                        .push((self.module_count.get(), hook));
                    flag.set(true);
                }
            }
            scripts.set(len, entry).map_err(js_err)?;
            self.module_count.set(self.module_count.get() + 1);
            Ok(())
        });
        self.clear_timeout();
        res
    }
}

/// Embedded QuickJS-ng host managing loaded TypeScript gameplay scripts.
pub struct ScriptRuntime {
    vm: JsVm,
    host: Rc<RefCell<dyn ScriptHost>>,
    hook_timeout_ms: u64,
}

impl ScriptRuntime {
    pub fn new(host: Rc<RefCell<dyn ScriptHost>>) -> Result<Self, ScriptError> {
        let vm = JsVm::new(host.clone(), None)?;
        Ok(Self {
            vm,
            host,
            hook_timeout_ms: DEFAULT_HOOK_TIMEOUT_MS,
        })
    }

    /// Resolve and check a module graph without attaching it to a live world or calling hooks.
    pub fn inspect_files(
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> Result<ScriptSnapshot, ScriptError> {
        let mut scripts = Self::new(Rc::new(RefCell::new(SwitchableHost::detached())))?;
        for path in paths {
            scripts.load_file(path)?;
        }
        Ok(scripts.loaded_snapshot())
    }

    pub fn set_hook_timeout_ms(&mut self, timeout_ms: u64) {
        self.hook_timeout_ms = timeout_ms.max(10);
    }

    /// Return all filesystem paths loaded in the active script generation (entry scripts + relative imports).
    pub fn loaded_dependencies(&self) -> Vec<PathBuf> {
        self.vm
            .tracked_deps
            .lock()
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Return a complete, disk-independent snapshot of the active script generation.
    pub fn loaded_snapshot(&self) -> ScriptSnapshot {
        ScriptSnapshot {
            entry_paths: self
                .vm
                .entry_paths
                .lock()
                .map(|v| v.clone())
                .unwrap_or_default(),
            sources: self
                .vm
                .loaded_sources
                .lock()
                .map(|m| m.clone())
                .unwrap_or_default(),
            resolved_imports: self
                .vm
                .resolved_imports
                .lock()
                .map(|m| m.clone())
                .unwrap_or_default(),
        }
    }

    /// Load a TypeScript or JavaScript file from disk and append its hooks to the current generation.
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<(), ScriptError> {
        let path = path.as_ref();
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let src = std::fs::read_to_string(&canonical).map_err(|source| ScriptError::Io {
            path: canonical.display().to_string(),
            source,
        })?;
        let name = canonical.display().to_string();
        self.load_source(&name, &src)?;
        if let Ok(mut entries) = self.vm.entry_paths.lock() {
            entries.push(canonical.clone());
        }
        if let Ok(mut deps) = self.vm.tracked_deps.lock() {
            deps.insert(canonical.clone());
        }
        if let Ok(mut srcs) = self.vm.loaded_sources.lock() {
            srcs.insert(canonical, src);
        }
        Ok(())
    }

    /// Load an entire script generation strictly from an in-memory [`ScriptSnapshot`] (never reading disk).
    pub fn load_snapshot(&mut self, snapshot: ScriptSnapshot) -> Result<(), ScriptError> {
        let vs = Arc::new(snapshot);
        let candidate = JsVm::new_detached(Some(vs.clone()))?;
        for entry_path in &vs.entry_paths {
            let src = vs.sources.get(entry_path).ok_or_else(|| {
                ScriptError::Runtime(format!(
                    "missing virtual script source for {}",
                    entry_path.display()
                ))
            })?;
            let fname = entry_path.display().to_string();
            let js_source = if fname.ends_with(".js") || fname.ends_with(".mjs") {
                src.clone()
            } else {
                transpile_typescript(&fname, src)?
            };
            candidate.append_module(&fname, &js_source, self.hook_timeout_ms)?;
            if let Ok(mut entries) = candidate.entry_paths.lock() {
                entries.push(entry_path.clone());
            }
            if let Ok(mut deps) = candidate.tracked_deps.lock() {
                deps.insert(entry_path.clone());
            }
            if let Ok(mut srcs) = candidate.loaded_sources.lock() {
                srcs.insert(entry_path.clone(), src.clone());
            }
        }
        candidate.attach_live_host(self.host.clone());
        self.vm = candidate;
        Ok(())
    }

    /// Transpile (if TypeScript) and append a script module's hooks.
    pub fn load_source(&mut self, filename: &str, source: &str) -> Result<(), ScriptError> {
        let js_source = if filename.ends_with(".js") || filename.ends_with(".mjs") {
            source.to_string()
        } else {
            transpile_typescript(filename, source)?
        };
        self.vm
            .append_module(filename, &js_source, self.hook_timeout_ms)
    }

    /// Transactionally transpile and reload a single script source in an isolated VM.
    /// If compilation or evaluation fails, previously active hooks and globals remain completely untouched.
    pub fn reload_source(&mut self, filename: &str, source: &str) -> Result<(), ScriptError> {
        let js_source = if filename.ends_with(".js") || filename.ends_with(".mjs") {
            source.to_string()
        } else {
            transpile_typescript(filename, source)?
        };
        let candidate = JsVm::new_detached(None)?;
        candidate.append_module(filename, &js_source, self.hook_timeout_ms)?;
        candidate.attach_live_host(self.host.clone());
        self.vm = candidate;
        Ok(())
    }

    /// Transactionally reload a list of script files in an isolated VM.
    /// Existing hooks, globals, live host state, and dependency tracking stay untouched if any file fails
    /// to read, transpile, resolve imports, or evaluate.
    pub fn reload_files(&mut self, paths: &[impl AsRef<Path>]) -> Result<(), ScriptError> {
        let mut prepared = Vec::with_capacity(paths.len());
        for path in paths {
            let p = path.as_ref();
            let canonical = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let src = std::fs::read_to_string(&canonical).map_err(|source| ScriptError::Io {
                path: canonical.display().to_string(),
                source,
            })?;
            let fname = canonical.display().to_string();
            let js_source = if fname.ends_with(".js") || fname.ends_with(".mjs") {
                src.clone()
            } else {
                transpile_typescript(&fname, &src)?
            };
            prepared.push((canonical, fname, src, js_source));
        }

        let candidate = JsVm::new_detached(None)?;
        for (canonical, fname, raw_src, js_source) in prepared {
            candidate.append_module(&fname, &js_source, self.hook_timeout_ms)?;
            if let Ok(mut entries) = candidate.entry_paths.lock() {
                entries.push(canonical.clone());
            }
            if let Ok(mut deps) = candidate.tracked_deps.lock() {
                deps.insert(canonical.clone());
            }
            if let Ok(mut srcs) = candidate.loaded_sources.lock() {
                srcs.insert(canonical, raw_src);
            }
        }
        candidate.attach_live_host(self.host.clone());
        self.vm = candidate;
        Ok(())
    }

    /// Attach a fresh observer before stepping an isolated diagnostic simulation.
    pub fn trace_tick(&mut self, trace: Rc<RefCell<order::TickTrace>>) {
        self.vm.host_proxy.borrow_mut().order_trace = Some(trace);
    }

    pub fn call_init(&mut self) -> Result<(), ScriptError> {
        if self.vm.has_init.get() {
            self.invoke_hook("__kardyn_hooks_init", None, None)?;
        }
        Ok(())
    }

    pub fn call_fixed_update(&mut self, dt: f32) -> Result<(), ScriptError> {
        if self.vm.has_fixed_update.get() {
            self.invoke_hook("__kardyn_hooks_fixed", Some(dt), None)?;
        }
        Ok(())
    }

    pub fn call_after_fixed_update(&mut self, dt: f32) -> Result<(), ScriptError> {
        if self.vm.has_after_update.get() {
            self.invoke_hook("__kardyn_hooks_after", Some(dt), None)?;
        }
        Ok(())
    }

    pub fn call_collision(&mut self, event: &CollisionEvent) -> Result<(), ScriptError> {
        if self.vm.has_collision.get() {
            self.invoke_hook("__kardyn_hooks_collision", None, Some(event))?;
        }
        Ok(())
    }

    fn invoke_hook(
        &mut self,
        hooks_array_name: &str,
        dt: Option<f32>,
        collision: Option<&CollisionEvent>,
    ) -> Result<(), ScriptError> {
        self.vm.arm_timeout(self.hook_timeout_ms);
        let res = self.vm.context.with(|ctx| -> Result<(), ScriptError> {
            let globals = ctx.globals();
            let world_obj: Object = globals.get("__kardyn_world").map_err(js_err)?;
            {
                let h = self.host.borrow();
                let tick = h.tick();
                let h_dt = h.dt();
                let elapsed = h.elapsed_secs();
                let has_replay = h.has_replay();
                let is_test = h.is_test();
                world_obj.set("tick", tick as f64).map_err(js_err)?;
                world_obj.set("elapsedSecs", elapsed).map_err(js_err)?;
                let meta = (h_dt.to_bits(), has_replay, is_test);
                if self.vm.cached_meta.get() != Some(meta) {
                    world_obj.set("dt", h_dt as f64).map_err(js_err)?;
                    world_obj.set("hasReplay", has_replay).map_err(js_err)?;
                    world_obj.set("isTest", is_test).map_err(js_err)?;
                    self.vm.cached_meta.set(Some(meta));
                }
            }
            let world: Value = world_obj.into_value();
            let hooks: rquickjs::Array = globals.get(hooks_array_name).map_err(js_err)?;

            let trace = self.vm.host_proxy.borrow().order_trace.clone();
            for idx in 0..hooks.len() {
                if let Some(trace) = &trace {
                    trace.borrow_mut().active = self
                        .vm
                        .hook_owners
                        .borrow()
                        .get(hooks_array_name)
                        .and_then(|owners| owners.get(idx))
                        .copied();
                }
                let func: Function = hooks.get(idx).map_err(js_err)?;
                if let Some(dt_val) = dt {
                    func.call::<_, ()>((world.clone(), dt_val as f64))
                        .catch(&ctx)
                        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
                } else if let Some(ev) = collision {
                    let js_ev = collision_to_js(&ctx, ev).map_err(js_err)?;
                    func.call::<_, ()>((world.clone(), js_ev))
                        .catch(&ctx)
                        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
                } else {
                    func.call::<_, ()>((world.clone(),))
                        .catch(&ctx)
                        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
                }
            }
            Ok(())
        });
        self.vm.clear_timeout();
        res?;

        if let Some(msg) = self.host.borrow_mut().take_assertion_failure() {
            return Err(ScriptError::AssertionFailed(msg));
        }
        Ok(())
    }
}

fn eval_module_hooks<'js>(
    ctx: &Ctx<'js>,
    mod_name: &str,
    js_source: &str,
) -> Result<Object<'js>, ScriptError> {
    let declared = Module::declare(ctx.clone(), mod_name, js_source)
        .catch(ctx)
        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
    let (evaluated, promise) = declared
        .eval()
        .catch(ctx)
        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
    promise
        .finish::<()>()
        .catch(ctx)
        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;

    let ns = evaluated
        .namespace()
        .catch(ctx)
        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;

    let entry = Object::new(ctx.clone()).map_err(js_err)?;
    let default_obj: Option<Object> = ns.get("default").ok();
    let globals = ctx.globals();

    for hook in [
        "onInit",
        "onFixedUpdate",
        "onCollision",
        "onAfterFixedUpdate",
    ] {
        let func: Option<Function> = ns
            .get::<_, Function>(hook)
            .ok()
            .or_else(|| {
                default_obj
                    .as_ref()
                    .and_then(|d| d.get::<_, Function>(hook).ok())
            })
            .or_else(|| globals.get::<_, Function>(hook).ok());
        if let Some(f) = func {
            entry.set(hook, f).map_err(js_err)?;
        }
    }
    Ok(entry)
}

fn install_in_ctx<'js>(
    ctx: Ctx<'js>,
    host: Rc<RefCell<dyn ScriptHost>>,
) -> Result<(), ScriptError> {
    let globals = ctx.globals();
    let bridge = Object::new(ctx.clone()).map_err(js_err)?;
    third_person::install(&ctx, &bridge, host.clone()).map_err(js_err)?;
    combat::install(&ctx, &bridge, host.clone()).map_err(js_err)?;
    pool::install(&ctx, &bridge, host.clone()).map_err(js_err)?;
    network::install(&ctx, &bridge, host.clone()).map_err(js_err)?;
    let input_obj = Object::new(ctx.clone()).map_err(js_err)?;

    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |key: rquickjs::CString<'js>| {
            std::str::from_utf8(key.as_bytes()).is_ok_and(|k| h.borrow().is_key_down(k))
        })
        .map_err(js_err)?;
        input_obj.set("isKeyDown", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |key: rquickjs::CString<'js>| {
            std::str::from_utf8(key.as_bytes()).is_ok_and(|k| h.borrow().was_key_pressed(k))
        })
        .map_err(js_err)?;
        input_obj.set("wasKeyPressed", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |key: rquickjs::CString<'js>| {
            std::str::from_utf8(key.as_bytes()).is_ok_and(|k| h.borrow().was_key_released(k))
        })
        .map_err(js_err)?;
        input_obj.set("wasKeyReleased", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: rquickjs::CString<'js>| {
            std::str::from_utf8(name.as_bytes()).map_or(0.0, |n| h.borrow().input_axis(n) as f64)
        })
        .map_err(js_err)?;
        input_obj.set("axis", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |btn: rquickjs::CString<'js>| {
            std::str::from_utf8(btn.as_bytes()).is_ok_and(|b| h.borrow().is_mouse_down(b))
        })
        .map_err(js_err)?;
        input_obj.set("isMouseDown", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |btn: rquickjs::CString<'js>| {
            std::str::from_utf8(btn.as_bytes()).is_ok_and(|b| h.borrow().was_mouse_pressed(b))
        })
        .map_err(js_err)?;
        input_obj.set("wasMousePressed", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |btn: rquickjs::CString<'js>| {
            std::str::from_utf8(btn.as_bytes()).is_ok_and(|b| h.borrow().was_mouse_released(b))
        })
        .map_err(js_err)?;
        input_obj.set("wasMouseReleased", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>| -> rquickjs::Result<Object<'js>> {
                let p = h.borrow().mouse_position();
                vec2_to_js(&ctx, p)
            },
        )
        .map_err(js_err)?;
        input_obj.set("mousePosition", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>| -> rquickjs::Result<Object<'js>> {
                let p = h.borrow().mouse_delta();
                vec2_to_js(&ctx, p)
            },
        )
        .map_err(js_err)?;
        input_obj.set("mouseDelta", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>| -> rquickjs::Result<Object<'js>> {
                let p = h.borrow().scroll_delta();
                vec2_to_js(&ctx, p)
            },
        )
        .map_err(js_err)?;
        input_obj.set("scrollDelta", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String, keys: Vec<String>| {
            h.borrow_mut().bind_action(name, keys)
        })
        .map_err(js_err)?;
        input_obj.set("bindAction", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        input_obj
            .set(
                "_defineProfileJson",
                Function::new(ctx.clone(), move |name: String, json: String| {
                    if json.len() > 2 * 1024 * 1024 {
                        return false;
                    }
                    serde_json::from_str::<kardyn_core::input::ActionBindings>(&json)
                        .is_ok_and(|bindings| h.borrow_mut().define_input_profile(name, bindings))
                })
                .map_err(js_err)?,
            )
            .map_err(js_err)?;
    }
    {
        let h = host.clone();
        input_obj
            .set(
                "switchProfile",
                Function::new(ctx.clone(), move |name: String| {
                    h.borrow_mut().switch_input_profile(&name)
                })
                .map_err(js_err)?,
            )
            .map_err(js_err)?;
    }
    {
        let h = host.clone();
        input_obj
            .set(
                "rebindProfile",
                Function::new(
                    ctx.clone(),
                    move |profile: String, action: String, keys: Vec<String>| {
                        h.borrow_mut().rebind_input_profile(&profile, action, keys)
                    },
                )
                .map_err(js_err)?,
            )
            .map_err(js_err)?;
    }
    {
        let h = host.clone();
        input_obj
            .set(
                "activeProfile",
                Function::new(ctx.clone(), move || h.borrow().active_input_profile())
                    .map_err(js_err)?,
            )
            .map_err(js_err)?;
    }
    {
        let h = host.clone();
        input_obj
            .set(
                "profiles",
                Function::new(ctx.clone(), move || h.borrow().input_profile_names())
                    .map_err(js_err)?,
            )
            .map_err(js_err)?;
    }
    {
        let h = host.clone();
        input_obj
            .set(
                "exportProfiles",
                Function::new(ctx.clone(), move || h.borrow().export_input_profiles())
                    .map_err(js_err)?,
            )
            .map_err(js_err)?;
    }
    {
        let h = host.clone();
        input_obj
            .set(
                "importProfiles",
                Function::new(ctx.clone(), move |json: String| {
                    h.borrow_mut().import_input_profiles(&json)
                })
                .map_err(js_err)?,
            )
            .map_err(js_err)?;
    }
    for method in ["isActionDown", "wasActionPressed", "wasActionReleased"] {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: rquickjs::CString<'js>| {
            let Ok(name_str) = std::str::from_utf8(name.as_bytes()) else {
                return false;
            };
            let (now, prev) = h.borrow().action_state(name_str);
            match method {
                "wasActionPressed" => now && !prev,
                "wasActionReleased" => !now && prev,
                _ => now,
            }
        })
        .map_err(js_err)?;
        input_obj.set(method, f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |strength: f64, seconds: f64| {
            h.borrow_mut().rumble(strength as f32, seconds as f32);
        })
        .map_err(js_err)?;
        input_obj.set("rumble", f).map_err(js_err)?;
    }
    {
        let i18n = Object::new(ctx.clone()).map_err(js_err)?;
        let h = host.clone();
        i18n.set(
            "_configure",
            Function::new(ctx.clone(), move |json: String| {
                h.borrow_mut().configure_localization(&json)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
        let h = host.clone();
        i18n.set(
            "_setLocale",
            Function::new(ctx.clone(), move |locale: String| {
                h.borrow_mut().set_locale(&locale)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
        let h = host.clone();
        i18n.set(
            "locale",
            Function::new(ctx.clone(), move || h.borrow().locale()).map_err(js_err)?,
        )
        .map_err(js_err)?;
        let h = host.clone();
        i18n.set(
            "_t",
            Function::new(ctx.clone(), move |key: String, params: String| {
                h.borrow().translate(&key, &params)
            })
            .map_err(js_err)?,
        )
        .map_err(js_err)?;
        bridge.set("i18n", i18n).map_err(js_err)?;
    }
    {
        let settings = Object::new(ctx.clone()).map_err(js_err)?;
        let h = host.clone();
        settings
            .set(
                "get",
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>, key: String| -> rquickjs::Result<Value<'js>> {
                        match h.borrow().setting(&key) {
                            Some(s) => Ok(rquickjs::String::from_str(ctx, &s)?.into_value()),
                            None => Ok(Value::new_null(ctx)),
                        }
                    },
                )
                .map_err(js_err)?,
            )
            .map_err(js_err)?;
        let h = host.clone();
        settings
            .set(
                "set",
                Function::new(ctx.clone(), move |key: String, value: String| {
                    h.borrow_mut().set_setting(key, value)
                })
                .map_err(js_err)?,
            )
            .map_err(js_err)?;
        bridge.set("settings", settings).map_err(js_err)?;
    }
    bridge.set("input", input_obj).map_err(js_err)?;

    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().is_paused()).map_err(js_err)?;
        bridge.set("isPaused", f).map_err(js_err)?;
    }
    let ui_obj = Object::new(ctx.clone()).map_err(js_err)?;
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json: String| -> bool {
            use kardyn_core::menu::{Menu, MenuSpec};
            if json.len() > 65536 {
                return false;
            }
            match serde_json::from_str::<Option<MenuSpec>>(&json) {
                Ok(None) => h.borrow_mut().set_menu(None),
                Ok(Some(spec)) => Menu::new(spec).is_some_and(|m| h.borrow_mut().set_menu(Some(m))),
                Err(_) => false,
            }
        })
        .map_err(js_err)?;
        ui_obj.set("_setMenu", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || {
            serde_json::to_string(&h.borrow().menu_action()).unwrap_or_else(|_| "null".into())
        })
        .map_err(js_err)?;
        ui_obj.set("_menuAction", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || {
            h.borrow_mut().hud_clear();
        })
        .map_err(js_err)?;
        ui_obj.set("clear", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |x: f64,
                  y: f64,
                  w: f64,
                  h_val: f64,
                  color: rquickjs::function::Opt<Value<'js>>| {
                let c = js_color_or(color.0, [0.1, 0.12, 0.16, 0.8]);
                h.borrow_mut()
                    .hud_rect(x as f32, y as f32, w as f32, h_val as f32, c);
            },
        )
        .map_err(js_err)?;
        ui_obj.set("rect", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |x: f64,
                  y: f64,
                  w: f64,
                  h_val: f64,
                  fill: rquickjs::function::Opt<Value<'js>>,
                  border: rquickjs::function::Opt<Value<'js>>,
                  args: rquickjs::function::Rest<Value<'js>>| {
                let f_col = js_color_or(fill.0, [0.06, 0.09, 0.14, 0.82]);
                let b_col = js_color_or(border.0, [0.35, 0.72, 1.0, 0.9]);
                // QuickJS's FromParams supports seven positional parameters.
                let style = |index: usize, default: f32| match args.0.get(index) {
                    None => default,
                    Some(v) if v.is_undefined() => default,
                    Some(v) => js_val_to_f32(v).unwrap_or(f32::NAN),
                };
                let border_px = style(0, 2.0);
                let roundness = style(1, 0.0);
                if !border_px.is_finite() || !roundness.is_finite() {
                    return;
                }
                h.borrow_mut().hud_rounded_panel(
                    x as f32,
                    y as f32,
                    w as f32,
                    h_val as f32,
                    f_col,
                    b_col,
                    border_px,
                    roundness,
                );
            },
        )
        .map_err(js_err)?;
        ui_obj.set("panel", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |x: f64,
                  y: f64,
                  w: f64,
                  h_val: f64,
                  value: f64,
                  bg: rquickjs::function::Opt<Value<'js>>,
                  fill: rquickjs::function::Opt<Value<'js>>| {
                let bg_col = js_color_or(bg.0, [0.12, 0.14, 0.18, 0.85]);
                let fill_col = js_color_or(fill.0, [0.22, 0.85, 0.55, 1.0]);
                h.borrow_mut().hud_bar(
                    x as f32,
                    y as f32,
                    w as f32,
                    h_val as f32,
                    value as f32,
                    bg_col,
                    fill_col,
                );
            },
        )
        .map_err(js_err)?;
        ui_obj.set("bar", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  x: f64,
                  y: f64,
                  text: Value<'js>,
                  scale: rquickjs::function::Opt<Value<'js>>,
                  color: rquickjs::function::Opt<Value<'js>>,
                  align: rquickjs::function::Opt<Value<'js>>|
                  -> rquickjs::Result<()> {
                let text_str = if let Some(s) = text.as_string() {
                    s.to_string()?
                } else {
                    ctx.globals()
                        .get::<_, Function>("String")?
                        .call::<_, String>((text,))?
                };
                let sc = match scale.0 {
                    None => 1.2,
                    Some(v) if v.is_undefined() => 1.2,
                    Some(v) => v.as_number().map_or(f32::NAN, |n| n as f32),
                };
                let col = js_color_or(color.0, [0.95, 0.97, 1.0, 1.0]);
                let align_owned = align
                    .0
                    .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
                    .filter(|s| !s.is_empty());
                let align_str = align_owned.as_deref().unwrap_or("left");
                h.borrow_mut()
                    .hud_text(x as f32, y as f32, text_str, sc, col, align_str);
                Ok(())
            },
        )
        .map_err(js_err)?;
        ui_obj.set("text", f).map_err(js_err)?;
    }
    bridge.set("ui", ui_obj).map_err(js_err)?;

    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().tick() as f64).map_err(js_err)?;
        bridge.set("_tick", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().dt() as f64).map_err(js_err)?;
        bridge.set("_dt", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().elapsed_secs()).map_err(js_err)?;
        bridge.set("_elapsedSecs", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().has_replay()).map_err(js_err)?;
        bridge.set("_hasReplay", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().is_test()).map_err(js_err)?;
        bridge.set("_isTest", f).map_err(js_err)?;
    }
    // Strictly returns JS `null` (not `undefined`) when entity is missing, matching sdk/kardyn.d.ts.
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: rquickjs::CString<'js>| -> rquickjs::Result<Value<'js>> {
                let Ok(name_str) = std::str::from_utf8(name.as_bytes()) else {
                    return Ok(Value::new_null(ctx));
                };
                let view = h.borrow().get_entity(name_str);
                match view {
                    Some(v) => Ok(entity_to_js(&ctx, &v)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("getEntity", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>| -> rquickjs::Result<rquickjs::Array<'js>> {
                let list = h.borrow().list_entities();
                let arr = rquickjs::Array::new(ctx.clone())?;
                for (i, item) in list.iter().enumerate() {
                    arr.set(i, entity_to_js(&ctx, item)?)?;
                }
                Ok(arr)
            },
        )
        .map_err(js_err)?;
        bridge.set("listEntities", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  tag: rquickjs::CString<'js>|
                  -> rquickjs::Result<rquickjs::Array<'js>> {
                let list = std::str::from_utf8(tag.as_bytes())
                    .map(|t| h.borrow().find_by_tag(t))
                    .unwrap_or_default();
                let arr = rquickjs::Array::new(ctx.clone())?;
                for (i, item) in list.iter().enumerate() {
                    arr.set(i, entity_to_js(&ctx, item)?)?;
                }
                Ok(arr)
            },
        )
        .map_err(js_err)?;
        bridge.set("findByTag", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>,
                  x: f64,
                  y: f64,
                  z: rquickjs::function::Opt<f64>|
                  -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .set_position(n, [x as f32, y as f32, z.0.unwrap_or(0.0) as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("setPosition", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>, rx: f64, ry: f64, rz: f64| -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .set_rotation_deg(n, [rx as f32, ry as f32, rz as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("setRotation", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>, sx: f64, sy: f64, sz: f64| -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .set_scale(n, [sx as f32, sy as f32, sz as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("setScale", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>,
                  r: f64,
                  g: f64,
                  b: f64,
                  a: rquickjs::function::Opt<f64>|
                  -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .set_color(n, [r as f32, g as f32, b as f32, a.0.unwrap_or(1.0) as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("setColor", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>, r: f64, g: f64, b: f64| -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .set_emissive(n, [r as f32, g as f32, b as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("setEmissive", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>,
                  x: f64,
                  y: f64,
                  z: rquickjs::function::Opt<f64>|
                  -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .set_velocity(n, [x as f32, y as f32, z.0.unwrap_or(0.0) as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("setVelocity", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>,
                  x: f64,
                  y: f64,
                  z: rquickjs::function::Opt<f64>|
                  -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .apply_impulse(n, [x as f32, y as f32, z.0.unwrap_or(0.0) as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("applyImpulse", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>,
                  x: f64,
                  y: f64,
                  z: rquickjs::function::Opt<f64>|
                  -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .set_angular_velocity(n, [x as f32, y as f32, z.0.unwrap_or(0.0) as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("setAngularVelocity", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>,
                  x: f64,
                  y: f64,
                  z: rquickjs::function::Opt<f64>|
                  -> bool {
                std::str::from_utf8(name.as_bytes()).is_ok_and(|n| {
                    h.borrow_mut()
                        .apply_angular_impulse(n, [x as f32, y as f32, z.0.unwrap_or(0.0) as f32])
                })
            },
        )
        .map_err(js_err)?;
        bridge.set("applyAngularImpulse", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json_spec: String| -> bool {
            let Ok(spec) = serde_json::from_str::<SpawnEntitySpec>(&json_spec) else {
                return false;
            };
            h.borrow_mut().spawn_entity(spec)
        })
        .map_err(js_err)?;
        bridge.set("_spawnEntityJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String| -> bool {
            h.borrow_mut().despawn_entity(&name)
        })
        .map_err(js_err)?;
        bridge.set("despawnEntity", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |child: String,
                  parent: rquickjs::function::Opt<Option<String>>,
                  bone: rquickjs::function::Opt<Option<String>>|
                  -> bool {
                let p = parent.0.flatten();
                let b = bone.0.flatten();
                h.borrow_mut()
                    .set_parent(&child, p.as_deref(), b.as_deref())
            },
        )
        .map_err(js_err)?;
        bridge.set("_setParent", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |pos: Value<'js>,
                  target: Value<'js>,
                  ortho: rquickjs::function::Opt<Value<'js>>| {
                let Some(p) = js_val_to_vec3(&pos) else {
                    return;
                };
                let Some(t) = js_val_to_vec3(&target) else {
                    return;
                };
                let ortho_h = ortho
                    .0
                    .and_then(|v| (!v.is_undefined()).then(|| v.as_number()))
                    .flatten()
                    .map(|n| n as f32);
                h.borrow_mut().set_camera(p, t, ortho_h);
            },
        )
        .map_err(js_err)?;
        bridge.set("setCamera", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |degrees: rquickjs::function::Opt<Value<'js>>| {
                if let Some(degrees) = degrees.0.as_ref().and_then(js_val_to_f32) {
                    h.borrow_mut().set_camera_fov(degrees);
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("setCameraFov", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |intensity: f64, duration: f64| {
            h.borrow_mut()
                .shake_camera(intensity as f32, duration as f32);
        })
        .map_err(js_err)?;
        bridge.set("shakeCamera", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json: String| {
            if let Ok(spec) = serde_json::from_str::<PostProcessUpdateSpec>(&json) {
                h.borrow_mut().set_post_process(spec);
            }
        })
        .map_err(js_err)?;
        bridge.set("_setPostProcessJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |slot: String| -> bool {
            h.borrow_mut().save_slot(&slot)
        })
        .map_err(js_err)?;
        bridge.set("saveSlot", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |slot: String| -> bool {
            h.borrow_mut().load_slot(&slot)
        })
        .map_err(js_err)?;
        bridge.set("loadSlot", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |slot: String| {
            match h.borrow_mut().load_slot_status(&slot) {
                SlotLoad::Loaded => "loaded",
                SlotLoad::Missing => "missing",
                SlotLoad::Invalid => "invalid",
                SlotLoad::Unavailable => "unavailable",
            }
        })
        .map_err(js_err)?;
        bridge.set("loadSlotStatus", f).map_err(js_err)?;
    }
    let debug_obj = Object::new(ctx.clone()).map_err(js_err)?;
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || {
            h.borrow_mut().debug_clear();
        })
        .map_err(js_err)?;
        debug_obj.set("clear", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |args: rquickjs::function::Rest<f64>| {
            let a = &args.0;
            if a.len() >= 10 {
                h.borrow_mut().debug_line(
                    [a[0] as f32, a[1] as f32, a[2] as f32],
                    [a[3] as f32, a[4] as f32, a[5] as f32],
                    [a[6] as f32, a[7] as f32, a[8] as f32, a[9] as f32],
                );
            }
        })
        .map_err(js_err)?;
        debug_obj.set("_line", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |args: rquickjs::function::Rest<f64>| {
            let a = &args.0;
            if a.len() >= 10 {
                h.borrow_mut().debug_box(
                    [a[0] as f32, a[1] as f32, a[2] as f32],
                    [a[3] as f32, a[4] as f32, a[5] as f32],
                    [a[6] as f32, a[7] as f32, a[8] as f32, a[9] as f32],
                );
            }
        })
        .map_err(js_err)?;
        debug_obj.set("_box", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |args: rquickjs::function::Rest<f64>| {
            let a = &args.0;
            if a.len() >= 8 {
                h.borrow_mut().debug_sphere(
                    [a[0] as f32, a[1] as f32, a[2] as f32],
                    a[3] as f32,
                    [a[4] as f32, a[5] as f32, a[6] as f32, a[7] as f32],
                );
            }
        })
        .map_err(js_err)?;
        debug_obj.set("_sphere", f).map_err(js_err)?;
    }
    bridge.set("debug", debug_obj).map_err(js_err)?;
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |clip: String,
                  vol: rquickjs::function::Opt<Option<f64>>,
                  pitch: rquickjs::function::Opt<Option<f64>>,
                  bus: rquickjs::function::Opt<Option<String>>| {
                let bus_opt = bus.0.flatten();
                h.borrow_mut().play_sound_on_bus(
                    clip,
                    vol.0.flatten().unwrap_or(1.0) as f32,
                    pitch.0.flatten().unwrap_or(1.0) as f32,
                    bus_opt.as_deref(),
                );
            },
        )
        .map_err(js_err)?;
        bridge.set("playSound", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |clip: String,
                  position: Vec<f32>,
                  vol: rquickjs::function::Opt<f64>,
                  pitch: rquickjs::function::Opt<f64>,
                  max_dist: rquickjs::function::Opt<f64>,
                  radius: rquickjs::function::Opt<f64>,
                  bus: rquickjs::function::Opt<Option<String>>| {
                let Ok(position) = position.try_into() else {
                    return;
                };
                let bus_opt = bus.0.flatten();
                h.borrow_mut().play_sound_at_on_bus(
                    clip,
                    position,
                    vol.0.unwrap_or(1.0) as f32,
                    pitch.0.unwrap_or(1.0) as f32,
                    max_dist.0.unwrap_or(20.0) as f32,
                    radius.0.unwrap_or(0.) as f32,
                    bus_opt.as_deref(),
                );
            },
        )
        .map_err(js_err)?;
        bridge.set("_playSoundAt", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |clip: String,
                  vol: rquickjs::function::Opt<f64>,
                  looping: rquickjs::function::Opt<bool>,
                  pitch: rquickjs::function::Opt<f64>,
                  fade: rquickjs::function::Opt<f64>| {
                h.borrow_mut().play_music(
                    clip,
                    vol.0.unwrap_or(0.6) as f32,
                    looping.0.unwrap_or(true),
                    pitch.0.unwrap_or(1.0) as f32,
                    fade.0.unwrap_or(0.) as f32,
                );
            },
        )
        .map_err(js_err)?;
        bridge.set("playMusic", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |fade: rquickjs::function::Opt<f64>| {
            h.borrow_mut().stop_music(fade.0.unwrap_or(0.) as f32);
        })
        .map_err(js_err)?;
        bridge.set("stopMusic", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json: String| -> bool {
            let Ok(spec) = serde_json::from_str::<kardyn_core::audio::MusicTransitionSpec>(&json)
            else {
                return false;
            };
            h.borrow_mut().transition_music(spec)
        })
        .map_err(js_err)?;
        bridge.set("_transitionMusicJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |bus: String, volume: f64, fade: rquickjs::function::Opt<Value<'js>>| -> bool {
                let fade_secs = match fade.0 {
                    None => 0.0f32,
                    Some(v) if v.is_undefined() => 0.0f32,
                    Some(v) => match v.as_number() {
                        Some(n) if n.is_finite() => n as f32,
                        _ => return false,
                    },
                };
                h.borrow_mut()
                    .set_audio_bus_volume_ramp(&bus, volume as f32, fade_secs)
            },
        )
        .map_err(js_err)?;
        bridge.set("setAudioBusVolume", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |bus: String| -> f64 {
            h.borrow().get_audio_bus_volume(&bus) as f64
        })
        .map_err(js_err)?;
        bridge.set("getAudioBusVolume", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |bus: String, json: String| -> bool {
            let Ok(parsed) =
                serde_json::from_str::<Option<kardyn_core::audio::BusFilterSpec>>(&json)
            else {
                return false;
            };
            let spec = parsed.unwrap_or_default();
            h.borrow_mut().set_audio_bus_filter(&bus, spec)
        })
        .map_err(js_err)?;
        bridge.set("_setAudioBusFilterJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |bus: String| -> String {
            let spec = h.borrow().get_audio_bus_filter(&bus);
            serde_json::to_string(&spec).unwrap_or_else(|_| r#"{"mode":"off"}"#.to_string())
        })
        .map_err(js_err)?;
        bridge.set("_getAudioBusFilterJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |bus: String, level: f64, fade: rquickjs::function::Opt<Value<'js>>| -> bool {
                let fade_secs = match fade.0 {
                    None => 0.0f32,
                    Some(v) if v.is_undefined() => 0.0f32,
                    Some(v) => match v.as_number() {
                        Some(n) if n.is_finite() => n as f32,
                        _ => return false,
                    },
                };
                h.borrow_mut()
                    .set_audio_bus_send(&bus, level as f32, fade_secs)
            },
        )
        .map_err(js_err)?;
        bridge.set("setAudioBusSend", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |bus: String| -> f64 {
            h.borrow().get_audio_bus_send(&bus) as f64
        })
        .map_err(js_err)?;
        bridge.set("getAudioBusSend", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json: String| -> bool {
            let Ok(parsed) =
                serde_json::from_str::<Option<kardyn_core::audio::AuxEffectSpec>>(&json)
            else {
                return false;
            };
            let spec = parsed.unwrap_or_default();
            h.borrow_mut().set_audio_aux_effect(spec)
        })
        .map_err(js_err)?;
        bridge.set("_setAudioAuxEffectJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || -> String {
            let spec = h.borrow().get_audio_aux_effect();
            serde_json::to_string(&spec).unwrap_or_else(|_| r#"{"mode":"off"}"#.to_string())
        })
        .map_err(js_err)?;
        bridge.set("_getAudioAuxEffectJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |rel: String| -> bool {
            h.borrow_mut().load_scene(rel)
        })
        .map_err(js_err)?;
        bridge.set("loadScene", f).map_err(js_err)?;
        let h = host.clone();
        let preload = Function::new(ctx.clone(), move |path: String| {
            h.borrow_mut().preload_scene(path)
        })
        .map_err(js_err)?;
        bridge.set("preloadScene", preload).map_err(js_err)?;
        let h = host.clone();
        let persistent = Function::new(ctx.clone(), move |name: String, enabled: bool| {
            h.borrow_mut().set_persistent(&name, enabled)
        })
        .map_err(js_err)?;
        bridge.set("setPersistent", persistent).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  name: rquickjs::CString<'js>,
                  dx: rquickjs::function::Opt<Value<'js>>,
                  dy: rquickjs::function::Opt<Value<'js>>,
                  dz: rquickjs::function::Opt<Value<'js>>,
                  opts_val: rquickjs::function::Opt<Value<'js>>|
                  -> rquickjs::Result<Value<'js>> {
                let Ok(name_str) = std::str::from_utf8(name.as_bytes()) else {
                    return Ok(Value::new_null(ctx));
                };
                let dx = dx.0.and_then(|v| v.as_number()).unwrap_or(0.0) as f32;
                let dy = dy.0.and_then(|v| v.as_number()).unwrap_or(0.0) as f32;
                let dz = dz.0.and_then(|v| v.as_number()).unwrap_or(0.0) as f32;
                let opts = if let Some(obj) = opts_val.0.as_ref().and_then(Value::as_object) {
                    CharacterMoveOptionsSpec {
                        capsule_half_height: obj
                            .get::<_, f64>("capsuleHalfHeight")
                            .ok()
                            .map(|v| v as f32),
                        max_slope_deg: obj
                            .get::<_, f64>("maxSlopeDeg")
                            .map_or_else(|_| default_max_slope_deg(), |v| v as f32),
                        step_height: obj
                            .get::<_, f64>("stepHeight")
                            .map_or_else(|_| default_step_height(), |v| v as f32),
                        skin_width: obj
                            .get::<_, f64>("skinWidth")
                            .map_or_else(|_| default_skin_width(), |v| v as f32),
                        max_slides: obj
                            .get("maxSlides")
                            .unwrap_or_else(|_| default_max_slides()),
                    }
                } else {
                    CharacterMoveOptionsSpec::default()
                };
                let res = h.borrow_mut().move_character(name_str, [dx, dy, dz], opts);
                match res {
                    Some(r) => Ok(third_person::movement_object(&ctx, r)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("moveCharacter", f).map_err(js_err)?;
    }
    let state_obj = Object::new(ctx.clone()).map_err(js_err)?;
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, key: String| -> rquickjs::Result<Value<'js>> {
                match h.borrow().state_get(&key) {
                    Some(s) => Ok(rquickjs::String::from_str(ctx, &s)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        state_obj.set("_getJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |key: String, val: String| {
            h.borrow_mut().state_set(key, val);
        })
        .map_err(js_err)?;
        state_obj.set("_setJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |key: String| -> bool {
            h.borrow_mut().state_delete(&key)
        })
        .map_err(js_err)?;
        state_obj.set("delete", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            let keys = h.borrow().state_keys();
            let arr = rquickjs::Array::new(ctx.clone())?;
            for (i, k) in keys.into_iter().enumerate() {
                arr.set(i, k)?;
            }
            Ok::<_, rquickjs::Error>(arr)
        })
        .map_err(js_err)?;
        state_obj.set("keys", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || {
            h.borrow_mut().state_clear();
        })
        .map_err(js_err)?;
        state_obj.set("clear", f).map_err(js_err)?;
    }
    bridge.set("state", state_obj).map_err(js_err)?;
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |origin: Value<'js>,
                  radius: Value<'js>,
                  options: rquickjs::function::Opt<Value<'js>>|
                  -> Vec<String> {
                let Some(mut spec) = parse_spatial_options(options.0) else {
                    return Vec::new();
                };
                let Some(orig) = js_val_to_vec3(&origin) else {
                    return Vec::new();
                };
                let Some(rad) = radius.as_number().filter(|v| v.is_finite()) else {
                    return Vec::new();
                };
                spec.origin = orig;
                spec.radius = Some(rad as f32);
                h.borrow().spatial_query(spec)
            },
        )
        .map_err(js_err)?;
        bridge.set("overlapSphere", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |origin: Value<'js>,
                  direction: Value<'js>,
                  radius: Value<'js>,
                  half_angle_deg: Value<'js>,
                  options: rquickjs::function::Opt<Value<'js>>|
                  -> Vec<String> {
                let Some(mut spec) = parse_spatial_options(options.0) else {
                    return Vec::new();
                };
                let Some(orig) = js_val_to_vec3(&origin) else {
                    return Vec::new();
                };
                let Some(dir) = js_val_to_vec3(&direction) else {
                    return Vec::new();
                };
                let Some(rad) = radius.as_number().filter(|v| v.is_finite()) else {
                    return Vec::new();
                };
                let Some(ang) = half_angle_deg.as_number().filter(|v| v.is_finite()) else {
                    return Vec::new();
                };
                spec.origin = orig;
                spec.direction = Some(dir);
                spec.radius = Some(rad as f32);
                spec.half_angle_deg = Some(ang as f32);
                h.borrow().spatial_query(spec)
            },
        )
        .map_err(js_err)?;
        bridge.set("visionCone", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |origin: Value<'js>,
                  target: Value<'js>,
                  options: rquickjs::function::Opt<Value<'js>>|
                  -> bool {
                let Some(mut spec) = parse_spatial_options(options.0) else {
                    return false;
                };
                let Some(orig) = js_val_to_vec3(&origin) else {
                    return false;
                };
                let Some(tgt) = target.as_string().and_then(|s| s.to_string().ok()) else {
                    return false;
                };
                spec.origin = orig;
                spec.target = Some(tgt);
                !h.borrow().spatial_query(spec).is_empty()
            },
        )
        .map_err(js_err)?;
        bridge.set("hasLineOfSight", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |actor: String, json: String| -> String {
            let result = serde_json::from_str::<abilities::Request>(&json)
                .map(|request| h.borrow_mut().ability(&actor, request))
                .unwrap_or_default();
            serde_json::to_string(&result).unwrap_or_else(|_| "null".to_owned())
        })
        .map_err(js_err)?;
        bridge.set("_ability", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  actor: Value<'js>,
                  id: Value<'js>|
                  -> rquickjs::Result<Value<'js>> {
                let (Some(a), Some(i)) = (actor.as_string(), id.as_string()) else {
                    return Ok(Value::new_null(ctx));
                };
                let a_str = a.to_string()?;
                let i_str = i.to_string()?;
                match h
                    .borrow_mut()
                    .ability(&a_str, abilities::Request::Cooldown { id: i_str })
                {
                    abilities::Reply::Ticks(t) => Ok(Value::new_float(ctx, t as f64)),
                    _ => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("_abilityCooldown", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  actor: Value<'js>,
                  id: Value<'js>|
                  -> rquickjs::Result<Value<'js>> {
                let (Some(a), Some(i)) = (actor.as_string(), id.as_string()) else {
                    return Ok(Value::new_null(ctx));
                };
                let a_str = a.to_string()?;
                let i_str = i.to_string()?;
                match h
                    .borrow_mut()
                    .ability(&a_str, abilities::Request::Status { id: i_str })
                {
                    abilities::Reply::Status(eff) => {
                        let json =
                            serde_json::to_string(&eff).unwrap_or_else(|_| "null".to_owned());
                        ctx.json_parse(json)
                    }
                    _ => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("_abilityStatus", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |actor: Value<'js>, key: Value<'js>| -> i32 {
                let (Some(a), Some(k)) = (actor.as_string(), key.as_string()) else {
                    return 0;
                };
                let (Ok(a_str), Ok(k_str)) = (a.to_string(), k.to_string()) else {
                    return 0;
                };
                match h
                    .borrow_mut()
                    .ability(&a_str, abilities::Request::Modifier { key: k_str })
                {
                    abilities::Reply::Modifier(m) => m,
                    _ => 0,
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("_abilityModifier", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json: String| -> String {
            let result = serde_json::from_str::<inventory::Request>(&json)
                .map(|request| h.borrow_mut().inventory(request))
                .unwrap_or_default();
            serde_json::to_string(&result).unwrap_or_else(|_| "null".to_owned())
        })
        .map_err(js_err)?;
        bridge.set("_inventory", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |owner: Value<'js>, item: Value<'js>| -> u32 {
                let (Some(o), Some(i)) = (owner.as_string(), item.as_string()) else {
                    return 0;
                };
                let (Ok(o_str), Ok(i_str)) = (o.to_string(), i.to_string()) else {
                    return 0;
                };
                match h.borrow_mut().inventory(inventory::Request::Count {
                    owner: o_str,
                    item: i_str,
                }) {
                    inventory::Reply::Count(c) => c,
                    _ => 0,
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("_inventoryCount", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  owner: Value<'js>,
                  slot: Value<'js>|
                  -> rquickjs::Result<Value<'js>> {
                let (Some(o), Some(s)) = (owner.as_string(), slot.as_string()) else {
                    return Ok(Value::new_null(ctx));
                };
                let o_str = o.to_string()?;
                let s_str = s.to_string()?;
                match h.borrow_mut().inventory(inventory::Request::Equipped {
                    owner: o_str,
                    slot: s_str,
                }) {
                    inventory::Reply::Equipped(Some(item)) => {
                        Ok(rquickjs::String::from_str(ctx, &item)?.into_value())
                    }
                    _ => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("_inventoryEquipped", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |owner: Value<'js>, key: Value<'js>| -> i32 {
                let (Some(o), Some(k)) = (owner.as_string(), key.as_string()) else {
                    return 0;
                };
                let (Ok(o_str), Ok(k_str)) = (o.to_string(), k.to_string()) else {
                    return 0;
                };
                match h.borrow_mut().inventory(inventory::Request::Modifier {
                    owner: o_str,
                    key: k_str,
                }) {
                    inventory::Reply::Modifier(m) => m,
                    _ => 0,
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("_inventoryModifier", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json: String| -> String {
            if json.len() > 16384 {
                return "null".into();
            }
            let result = serde_json::from_str::<components::Request>(&json)
                .map(|request| h.borrow_mut().component_data(request))
                .unwrap_or_default();
            serde_json::to_string(&result).unwrap_or_else(|_| "null".to_owned())
        })
        .map_err(js_err)?;
        bridge.set("_componentData", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |entity: Value<'js>, key: Value<'js>| -> bool {
                let (Some(e), Some(k)) = (entity.as_string(), key.as_string()) else {
                    return false;
                };
                let (Ok(e_str), Ok(k_str)) = (e.to_string(), k.to_string()) else {
                    return false;
                };
                matches!(
                    h.borrow_mut().component_data(components::Request::Has {
                        entity: e_str,
                        key: k_str,
                    }),
                    components::Reply::Success(true)
                )
            },
        )
        .map_err(js_err)?;
        bridge.set("_componentHas", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |json: String| -> String {
            let result = serde_json::from_str::<navigation::Request>(&json)
                .map(|request| h.borrow_mut().navigation(request))
                .unwrap_or_default();
            serde_json::to_string(&result).unwrap_or_else(|_| "null".to_owned())
        })
        .map_err(js_err)?;
        bridge.set("_navigation", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: Value<'js>| -> &'static str {
            let Some(s) = name.into_string() else {
                return "idle";
            };
            let Ok(cs) = s.to_cstring() else {
                return "idle";
            };
            std::str::from_utf8(cs.as_bytes())
                .map_or("idle", |n| h.borrow_mut().navigation_status(n))
        })
        .map_err(js_err)?;
        bridge.set("navigationStatus", f).map_err(js_err)?;
    }
    // Strictly returns JS `null` (not `undefined`) when ray misses, matching sdk/kardyn.d.ts.
    for all in [false, true] {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  args: rquickjs::function::Rest<Value<'js>>|
                  -> rquickjs::Result<Value<'js>> {
                let miss = || {
                    if all {
                        Ok(rquickjs::Array::new(ctx.clone())?.into_value())
                    } else {
                        Ok(Value::new_null(ctx.clone()))
                    }
                };
                let mut values = [0.0f32; 7];
                if args.0.len() < 7 {
                    return miss();
                }
                for (dst, arg) in values.iter_mut().zip(&args.0) {
                    let Some(v) = arg.as_number() else {
                        return miss();
                    };
                    *dst = v as f32;
                }
                let [ox, oy, oz, dx, dy, dz, range] = values;
                let exclude = args
                    .0
                    .get(7)
                    .and_then(Value::as_string)
                    .map(|s| s.to_string())
                    .transpose()?;
                if all {
                    let hits = h.borrow().raycast_all(
                        [ox, oy, oz],
                        [dx, dy, dz],
                        range,
                        exclude.as_deref(),
                    );
                    let array = rquickjs::Array::new(ctx.clone())?;
                    for (index, span) in hits.iter().enumerate() {
                        array.set(index, span_to_js(&ctx, span)?)?;
                    }
                    return Ok(array.into_value());
                }
                let hit = h
                    .borrow()
                    .raycast([ox, oy, oz], [dx, dy, dz], range, exclude.as_deref());
                match hit {
                    Some(hit) => Ok(raycast_to_js(&ctx, &hit)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        bridge
            .set(if all { "raycastAll" } else { "raycast" }, f)
            .map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, json: String| -> rquickjs::Result<rquickjs::Array<'js>> {
                let array = rquickjs::Array::new(ctx.clone())?;
                if let Ok(spec) = serde_json::from_str::<RoundSpec>(&json) {
                    for (index, impact) in h.borrow_mut().fire_round(spec).iter().enumerate() {
                        let obj = span_to_js(&ctx, &impact.span)?;
                        obj.set("energyIn", impact.energy_in)?;
                        obj.set("energyOut", impact.energy_out)?;
                        obj.set("impulse", impact.impulse)?;
                        array.set(index, obj)?;
                    }
                }
                Ok(array)
            },
        )
        .map_err(js_err)?;
        bridge.set("_fireRoundJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String, json: String| -> bool {
            let Ok(spec) = serde_json::from_str::<AnimationControlSpec>(&json) else {
                return false;
            };
            h.borrow_mut().set_animation(&name, spec)
        })
        .map_err(js_err)?;
        bridge.set("_setAnimationJson", f).map_err(js_err)?;
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String, json: String| {
            serde_json::from_str::<Option<MotionSpec>>(&json)
                .is_ok_and(|spec| h.borrow_mut().set_animation_motion(&name, spec))
        })
        .map_err(js_err)?;
        bridge.set("_setAnimationMotion", f).map_err(js_err)?;
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String| {
            serde_json::to_string(&h.borrow().animation_events(&name))
                .unwrap_or_else(|_| "[]".into())
        })
        .map_err(js_err)?;
        bridge.set("_animationEvents", f).map_err(js_err)?;
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String| {
            serde_json::to_string(&h.borrow().root_motion(&name)).unwrap_or_else(|_| "null".into())
        })
        .map_err(js_err)?;
        bridge.set("_rootMotion", f).map_err(js_err)?;
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String, json: String| -> bool {
            let Ok(chains) = serde_json::from_str::<Vec<kardyn_core::ik::Chain>>(&json) else {
                return false;
            };
            h.borrow_mut().set_ik(&name, chains)
        })
        .map_err(js_err)?;
        bridge.set("_setIKJson", f).map_err(js_err)?;
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String, json: String| -> bool {
            json.len() <= 98304
                && serde_json::from_str::<MixControl>(&json)
                    .is_ok_and(|command| h.borrow_mut().animation_mix(&name, command))
        })
        .map_err(js_err)?;
        bridge.set("_animationMix", f).map_err(js_err)?;
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: rquickjs::CString<'js>| -> rquickjs::Result<Value<'js>> {
                let Ok(name_str) = std::str::from_utf8(name.as_bytes()) else {
                    return Ok(Value::new_null(ctx));
                };
                match h.borrow().animation_state(name_str) {
                    Some(state) => Ok(rquickjs::String::from_str(ctx, &state)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("animationState", f).map_err(js_err)?;
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>, key: rquickjs::CString<'js>, v: Value<'js>| {
                let (Ok(name_str), Ok(key_str)) = (
                    std::str::from_utf8(name.as_bytes()),
                    std::str::from_utf8(key.as_bytes()),
                ) else {
                    return false;
                };
                let value = if let Some(flag) = v.as_bool() {
                    Parameter::Flag(flag)
                } else if let Some(n) = v.as_number() {
                    Parameter::Number(n as f32)
                } else {
                    return false;
                };
                h.borrow_mut()
                    .set_animation_parameter(name_str, key_str, value)
            },
        )
        .map_err(js_err)?;
        bridge.set("setAnimationParameter", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: rquickjs::CString<'js>,
                  spec_val: rquickjs::function::Opt<Value<'js>>|
                  -> bool {
                let Ok(name_str) = std::str::from_utf8(name.as_bytes()) else {
                    return false;
                };
                let Some(spec) = parse_point_light_js(spec_val.0) else {
                    return false;
                };
                h.borrow_mut().set_light(name_str, spec)
            },
        )
        .map_err(js_err)?;
        bridge.set("setLight", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String, json: String| -> bool {
            let Ok(spec) = serde_json::from_str::<Option<ParticleEmitterDesc>>(&json) else {
                return false;
            };
            h.borrow_mut().set_emitter(&name, spec)
        })
        .map_err(js_err)?;
        bridge.set("_setEmitterJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |name: String, json: String| -> bool {
            let Ok(spec) = serde_json::from_str::<Option<TrailDesc>>(&json) else {
                return false;
            };
            h.borrow_mut().set_trail(&name, spec)
        })
        .map_err(js_err)?;
        bridge.set("_setTrailJson", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |spec_val: rquickjs::function::Opt<Value<'js>>| -> bool {
                let Some(spec) = parse_particle_burst_js(spec_val.0) else {
                    return false;
                };
                h.borrow_mut().spawn_particles(spec)
            },
        )
        .map_err(js_err)?;
        bridge.set("spawnParticles", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  nx: f64,
                  ny: f64,
                  aspect: rquickjs::function::Opt<f64>|
                  -> rquickjs::Result<Object<'js>> {
                let (origin, dir) = h.borrow().camera_ray(
                    nx as f32,
                    ny as f32,
                    aspect.0.unwrap_or(4.0 / 3.0) as f32,
                );
                let obj = Object::new(ctx.clone())?;
                obj.set("origin", vec3_to_js(&ctx, origin)?)?;
                obj.set("direction", vec3_to_js(&ctx, dir)?)?;
                Ok(obj)
            },
        )
        .map_err(js_err)?;
        bridge.set("cameraRay", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow_mut().next_rand() as f64)
            .map_err(js_err)?;
        bridge.set("rand", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |msg: String| {
            h.borrow_mut().log(msg);
        })
        .map_err(js_err)?;
        bridge.set("log", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |cond: bool, msg: rquickjs::function::Opt<String>| {
                if !cond {
                    let text = msg.0.unwrap_or_else(|| "assertion failed".to_string());
                    h.borrow_mut().record_assertion_failure(text);
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("assert", f).map_err(js_err)?;
    }

    globals.set("__kardyn_bridge", bridge).map_err(js_err)?;

    ctx.eval::<(), _>(
        r#"
        globalThis.__kardyn_world = Object.create(globalThis.__kardyn_bridge);
        globalThis.__kardyn_world.network = {
            snapshot: globalThis.__kardyn_bridge._networkSnapshot,
            submitInput: input => {
                try {
                    const json = JSON.stringify(input);
                    return typeof json === "string" && globalThis.__kardyn_bridge._networkSubmitInput(json);
                } catch (_) { return false; }
            }
        };
        globalThis.__kardyn_world.tick = 0;
        globalThis.__kardyn_world.dt = 0;
        globalThis.__kardyn_world.elapsedSecs = 0;
        globalThis.__kardyn_world.input = Object.create(globalThis.__kardyn_bridge.input);
        globalThis.__kardyn_world.input.defineProfile = function(name, bindings) {
            if (typeof name !== "string" || bindings === null || typeof bindings !== "object" || Array.isArray(bindings)) return false;
            try {
                const json = JSON.stringify(bindings, (_, value) => {
                    if (typeof value === "undefined" || typeof value === "function" || typeof value === "symbol")
                        throw new TypeError("Expected input bindings");
                    return value;
                });
                return globalThis.__kardyn_bridge.input._defineProfileJson(name, json);
            } catch (_) { return false; }
        };

        {
            const native = globalThis.__kardyn_bridge.i18n;
            const record = value => value !== null && typeof value === "object" && !Array.isArray(value)
                && (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null);
            // Reject unsupported values before JSON can silently omit or coerce them.
            const encode = value => JSON.stringify(value, (_, v) => {
                if (typeof v === "undefined" || typeof v === "function" || typeof v === "symbol")
                    throw new TypeError("Expected localization data");
                return v;
            });
            globalThis.__kardyn_world.i18n = {
                configure(config) {
                    try {
                        if (!record(config) || !record(config.catalogs)) return false;
                        for (const catalog of Object.values(config.catalogs)) {
                            if (!record(catalog) || Object.values(catalog).some(v => typeof v !== "string")) return false;
                        }
                        return native._configure(encode(config));
                    } catch (_) { return false; }
                },
                setLocale(locale) { return typeof locale === "string" && native._setLocale(locale); },
                locale() { return native.locale(); },
                t(key, params = {}) {
                    if (typeof key !== "string") return "";
                    try {
                        if (!record(params) || Object.values(params).some(v => typeof v !== "string")) return key;
                        return native._t(key, encode(params));
                    } catch (_) { return key; }
                }
            };
        }

        globalThis.__kardyn_world.hasReplay = false;
        globalThis.__kardyn_world.isTest = false;
        {
            const nav = spec => JSON.parse(globalThis.__kardyn_bridge._navigation(JSON.stringify(spec)));
            const world = globalThis.__kardyn_world;
            const ability = (actor, request) => typeof actor === "string"
                ? JSON.parse(globalThis.__kardyn_bridge._ability(actor, JSON.stringify(request))) : null;
            world.abilities = {
                define: (actor, id, spec) => ability(actor, { op: "define", id, spec }) === true,
                cast: (actor, id) => ability(actor, { op: "cast", id }),
                cooldown: globalThis.__kardyn_bridge._abilityCooldown,
                apply: (actor, effect) => ability(actor, { op: "apply", effect }) === true,
                remove: (actor, id) => ability(actor, { op: "remove", id }) === true,
                status: globalThis.__kardyn_bridge._abilityStatus,
                modifier: globalThis.__kardyn_bridge._abilityModifier,
            };
            const componentData = spec => {
                let json;
                try {
                    json = JSON.stringify(spec, (_, value) => {
                        if (typeof value === "undefined" || typeof value === "function" ||
                            typeof value === "symbol" || (typeof value === "number" && !Number.isFinite(value))) {
                            throw new TypeError("Expected JSON data");
                        }
                        return value;
                    });
                } catch (_) { return null; }
                return JSON.parse(globalThis.__kardyn_bridge._componentData(json));
            };
            world.impacts = {
                watch: (entity, spec) => componentData({ watchImpacts: { entity, spec } }) === true,
                stop: entity => componentData({ stopImpacts: { entity } }) === true,
                get: entity => componentData({ impact: { entity } }),
            };
            world.components = {
                set: (entity, key, value) => componentData({ set: { entity, key, value } }) === true,
                get: (entity, key) => componentData({ get: { entity, key } }),
                has: globalThis.__kardyn_bridge._componentHas,
                remove: (entity, key) => componentData({ remove: { entity, key } }) === true,
                keys: entity => componentData({ keys: { entity } }) ?? [],
                query: (...keys) => componentData({ query: { keys } }) ?? [],
            };
            world.events = {
                emit: (topic, payload = null) => componentData({ emit: { topic, payload } }) === true,
                read: (topic = null) => componentData({ read: { topic } }) ?? [],
            };
            const mix = (name, request) => {
                if (typeof name !== "string") return false;
                let json;
                try {
                    json = JSON.stringify(request, (_, v) => {
                        if (typeof v === "number" && !Number.isFinite(v)) throw new TypeError();
                        return v;
                    });
                } catch (_) { return false; }
                return globalThis.__kardyn_bridge._animationMix(name, json);
            };
            world.setAnimationMix = (name, configure) => mix(name, { configure });
            world.setAnimationBlendValue = (name, blend) => mix(name, { blend });
            world.setAnimationLayerWeight = (name, index, weight) => mix(name, { layer: { index, weight } });
            const inventory = spec => JSON.parse(globalThis.__kardyn_bridge._inventory(JSON.stringify(spec)));
            world.inventory = {
                configure: (owner, catalog) => inventory({ op: "configure", owner, catalog }) === true,
                add: (owner, item, count = 1) => inventory({ op: "add", owner, item, count }) === true,
                remove: (owner, item, count = 1) => inventory({ op: "remove", owner, item, count }) === true,
                transfer: (from, to, item, count = 1) => inventory({ op: "transfer", from, to, item, count }) === true,
                equip: (owner, slot, item) => inventory({ op: "equip", owner, slot, item }) === true,
                unequip: (owner, slot) => inventory({ op: "unequip", owner, slot }) === true,
                inspect: owner => inventory({ op: "inspect", owner }),
                count: globalThis.__kardyn_bridge._inventoryCount,
                equipped: globalThis.__kardyn_bridge._inventoryEquipped,
                modifier: globalThis.__kardyn_bridge._inventoryModifier,
            };
            world.configureNpc = (name, spec) => nav({ op: "configureNpc", name, spec }) === true;
            world.stopNpc = name => nav({ op: "stopNpc", name }) === true;
            world.npcState = name => nav({ op: "npcState", name });
            world.configureNavigation = surface => nav({ op: "configure", surface }) === true;
            world.findPath = (start, goal, radius = 0) => nav({ op: "path", start, goal, radius });
            world.setDestination = (name, goal, { speed, radius }) =>
                nav({ op: "destination", name, goal, speed, radius }) === true;
            world.stopNavigation = name => nav({ op: "stop", name }) === true;
        }
        globalThis.__kardyn_world.interactionTarget = (actor, arc) =>
            globalThis.__kardyn_bridge._interactionTarget(actor, JSON.stringify(arc ?? null));
        globalThis.__kardyn_world.startMelee = (actor, spec) =>
            globalThis.__kardyn_bridge._startMelee(actor, JSON.stringify(spec ?? null));
        globalThis.__kardyn_world.fireRound = function(spec) {
            return globalThis.__kardyn_bridge._fireRoundJson(JSON.stringify(spec));
        };
        globalThis.__kardyn_world.spawnEntity = function(spec) {
            return globalThis.__kardyn_bridge._spawnEntityJson(JSON.stringify(spec));
        };
        globalThis.__kardyn_world.setParent = function(child, parent, bone) {
            return globalThis.__kardyn_bridge._setParent(
                child,
                parent === undefined ? null : parent,
                bone === undefined ? null : bone,
            );
        };
        globalThis.__kardyn_world.setIK = function(name, chains) {
            if (typeof name !== "string" || !Array.isArray(chains) || chains.length > 8) return false;
            try { return globalThis.__kardyn_bridge._setIKJson(name, JSON.stringify(chains)); }
            catch (_) { return false; }
        };
        globalThis.__kardyn_world.setAnimationMotion = (name, spec) =>
            (spec === null || typeof spec === "object") &&
            globalThis.__kardyn_bridge._setAnimationMotion(name, JSON.stringify(spec));
        globalThis.__kardyn_world.animationEvents = name => JSON.parse(globalThis.__kardyn_bridge._animationEvents(name));
        globalThis.__kardyn_world.rootMotion = name => JSON.parse(globalThis.__kardyn_bridge._rootMotion(name));
        globalThis.__kardyn_world.setAnimation = function(name, spec) {
            return globalThis.__kardyn_bridge._setAnimationJson(name, JSON.stringify(spec || {}));
        };
        globalThis.__kardyn_world.setEmitter = function(name, spec) {
            return globalThis.__kardyn_bridge._setEmitterJson(name, JSON.stringify(spec));
        };
        globalThis.__kardyn_world.setTrail = function(name, spec) {
            return globalThis.__kardyn_bridge._setTrailJson(name, JSON.stringify(spec));
        };
        globalThis.__kardyn_world.setPostProcess = function(spec) {
            globalThis.__kardyn_bridge._setPostProcessJson(JSON.stringify(spec || {}));
        };
        globalThis.__kardyn_bridge.debug.line = function(from, to, color) {
            const a = from || [0, 0, 0];
            const b = to || [0, 0, 0];
            const c = color || [0.15, 1.0, 0.45, 1.0];
            globalThis.__kardyn_bridge.debug._line(
                a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2], c[3],
            );
        };
        globalThis.__kardyn_bridge.debug.box = function(center, halfExtents, color) {
            const p = center || [0, 0, 0];
            const h = halfExtents || [0.5, 0.5, 0.5];
            const c = color || [0.15, 1.0, 0.45, 1.0];
            globalThis.__kardyn_bridge.debug._box(
                p[0], p[1], p[2], h[0], h[1], h[2], c[0], c[1], c[2], c[3],
            );
        };
        globalThis.__kardyn_bridge.debug.sphere = function(center, radius, color) {
            const p = center || [0, 0, 0];
            const r = radius === undefined ? 0.5 : radius;
            const c = color || [0.15, 1.0, 0.45, 1.0];
            globalThis.__kardyn_bridge.debug._sphere(
                p[0], p[1], p[2], r, c[0], c[1], c[2], c[3],
            );
        };
        globalThis.__kardyn_world.playSoundAt = function(clip, pos, volume, pitch, maxDistance, radius, bus) {
            const p = pos || [0, 0, 0];
            globalThis.__kardyn_bridge._playSoundAt(
                clip,
                [p[0] || 0, p[1] || 0, p[2] || 0],
                volume === undefined ? 1.0 : volume,
                pitch === undefined ? 1.0 : pitch,
                maxDistance === undefined ? 20.0 : maxDistance,
                radius === undefined ? 0.0 : radius,
                bus === undefined ? null : bus,
            );
        };
        globalThis.__kardyn_world.transitionMusic = function(spec) {
            if (!spec || typeof spec !== "object" || Array.isArray(spec)) return false;
            try { return globalThis.__kardyn_bridge._transitionMusicJson(JSON.stringify(spec)); }
            catch (_) { return false; }
        };
        globalThis.__kardyn_world.setAudioBusFilter = function(bus, spec) {
            if (typeof bus !== "string") return false;
            if (spec === null) return globalThis.__kardyn_bridge._setAudioBusFilterJson(bus, "null");
            if (!spec || typeof spec !== "object" || Array.isArray(spec)) return false;
            try { return globalThis.__kardyn_bridge._setAudioBusFilterJson(bus, JSON.stringify(spec)); }
            catch (_) { return false; }
        };
        globalThis.__kardyn_world.getAudioBusFilter = function(bus) {
            return JSON.parse(globalThis.__kardyn_bridge._getAudioBusFilterJson(String(bus)));
        };
        globalThis.__kardyn_world.setAudioAuxEffect = function(spec) {
            if (spec === null) return globalThis.__kardyn_bridge._setAudioAuxEffectJson("null");
            if (!spec || typeof spec !== "object" || Array.isArray(spec)) return false;
            try { return globalThis.__kardyn_bridge._setAudioAuxEffectJson(JSON.stringify(spec)); }
            catch (_) { return false; }
        };
        globalThis.__kardyn_world.getAudioAuxEffect = function() {
            return JSON.parse(globalThis.__kardyn_bridge._getAudioAuxEffectJson());
        };
        globalThis.__kardyn_bridge.state.get = function(key) {
            const raw = globalThis.__kardyn_bridge.state._getJson(key);
            if (raw === null || raw === undefined) return null;
            try { return JSON.parse(raw); } catch (_) { return null; }
        };
        globalThis.__kardyn_bridge.state.set = function(key, value) {
            if (value === undefined) {
                globalThis.__kardyn_bridge.state.delete(key);
                return;
            }
            globalThis.__kardyn_bridge.state._setJson(key, JSON.stringify(value));
        };
        globalThis.__kardyn_bridge.ui.setMenu = spec => globalThis.__kardyn_bridge.ui._setMenu(JSON.stringify(spec));
        globalThis.__kardyn_bridge.ui.menuAction = () => JSON.parse(globalThis.__kardyn_bridge.ui._menuAction());
        globalThis.__kardyn_scripts = [];
        globalThis.__kardyn_hooks_init = [];
        globalThis.__kardyn_hooks_fixed = [];
        globalThis.__kardyn_hooks_after = [];
        globalThis.__kardyn_hooks_collision = [];
        globalThis.console = {
            log(...args) {
                globalThis.__kardyn_bridge.log(args.map(a => typeof a === 'string' ? a : JSON.stringify(a)).join(' '));
            },
        };
        // Route standard JS randomness and wall clock through simulation state for determinism.
        Math.random = function() {
            return globalThis.__kardyn_bridge.rand();
        };
        const _NativeDate = globalThis.Date;
        function _simNowMs() {
            return Math.floor(globalThis.__kardyn_bridge._elapsedSecs() * 1000);
        }
        function DeterministicDate(...args) {
            if (new.target) {
                if (args.length === 0) {
                    return Reflect.construct(_NativeDate, [_simNowMs()], new.target);
                }
                return Reflect.construct(_NativeDate, args, new.target);
            }
            return new _NativeDate(_simNowMs()).toUTCString();
        }
        Object.setPrototypeOf(DeterministicDate, _NativeDate);
        DeterministicDate.prototype = _NativeDate.prototype;
        DeterministicDate.now = _simNowMs;
        DeterministicDate.parse = _NativeDate.parse;
        DeterministicDate.UTC = _NativeDate.UTC;
        globalThis.Date = DeterministicDate;
        globalThis.performance = {
            now() {
                return globalThis.__kardyn_bridge._elapsedSecs() * 1000;
            },
        };
        "#,
    )
    .catch(&ctx)
    .map_err(|e| ScriptError::Runtime(format_caught(e)))?;

    Ok(())
}

fn js_val_to_f32(v: &Value<'_>) -> Option<f32> {
    v.as_number().map(|n| n as f32)
}

fn js_color_or(v: Option<Value<'_>>, default: [f32; 4]) -> [f32; 4] {
    let Some(v) = v else {
        return default;
    };
    if v.is_undefined() || v.is_null() || v.as_bool() == Some(false) {
        return default;
    }
    let Some(arr) = v.as_array() else {
        return [f32::NAN; 4];
    };
    let mut out = [f32::NAN; 4];
    for (i, dst) in out.iter_mut().enumerate() {
        if let Ok(n) = arr.get::<f64>(i) {
            *dst = n as f32;
        }
    }
    out
}

fn js_opt_u32(v: &Value<'_>) -> Option<Option<u32>> {
    if v.is_undefined() || v.is_null() {
        return Some(None);
    }
    let n = v.as_number()?;
    if !n.is_finite() || n.fract() != 0.0 || n < 0.0 || n > u32::MAX as f64 {
        return None;
    }
    Some(Some(n as u32))
}

fn parse_spatial_options(val: Option<Value<'_>>) -> Option<SpatialQuery> {
    let mut spec = SpatialQuery {
        origin: [0.0; 3],
        radius: None,
        direction: None,
        half_angle_deg: None,
        layers: None,
        occluders: None,
        exclude: None,
        target: None,
    };
    let Some(v) = val else {
        return Some(spec);
    };
    if v.is_undefined() || v.is_null() {
        return Some(spec);
    }
    if v.is_array() {
        return None;
    }
    let Some(obj) = v.as_object() else {
        return Some(spec);
    };
    for key_res in obj.keys::<String>() {
        let key = key_res.ok()?;
        let val: Value<'_> = obj.get(&key).ok()?;
        if val.is_undefined() {
            continue;
        }
        match key.as_str() {
            "layers" => spec.layers = js_opt_u32(&val)?,
            "occluders" => spec.occluders = js_opt_u32(&val)?,
            "exclude" => {
                if val.is_null() {
                    spec.exclude = None;
                } else {
                    spec.exclude = Some(val.as_string()?.to_string().ok()?);
                }
            }
            "origin" | "radius" | "direction" | "halfAngleDeg" | "target" => {}
            _ => return None,
        }
    }
    Some(spec)
}

fn js_val_to_vec3(v: &Value<'_>) -> Option<[f32; 3]> {
    let arr = v.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    Some([
        arr.get::<f64>(0).ok()? as f32,
        arr.get::<f64>(1).ok()? as f32,
        arr.get::<f64>(2).ok()? as f32,
    ])
}

fn js_val_to_vec4(v: &Value<'_>) -> Option<[f32; 4]> {
    let arr = v.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    Some([
        arr.get::<f64>(0).ok()? as f32,
        arr.get::<f64>(1).ok()? as f32,
        arr.get::<f64>(2).ok()? as f32,
        arr.get::<f64>(3).ok()? as f32,
    ])
}

fn parse_point_light_js(val: Option<Value<'_>>) -> Option<PointLightUpdateSpec> {
    let mut spec = PointLightUpdateSpec::default();
    let Some(v) = val else {
        return Some(spec);
    };
    if v.is_undefined() || v.is_null() {
        return Some(spec);
    }
    let obj = v.as_object()?;
    if let Ok(pv) = obj.get::<_, Value>("position")
        && !pv.is_undefined()
    {
        if pv.is_null() {
            spec.position = None;
        } else {
            spec.position = Some(js_val_to_vec3(&pv)?);
        }
    }
    if let Ok(cv) = obj.get::<_, Value>("color")
        && !cv.is_undefined()
    {
        if cv.is_null() {
            spec.color = None;
        } else {
            spec.color = Some(js_val_to_vec3(&cv)?);
        }
    }
    if let Ok(iv) = obj.get::<_, Value>("intensity")
        && !iv.is_undefined()
    {
        if iv.is_null() {
            spec.intensity = None;
        } else {
            spec.intensity = Some(js_val_to_f32(&iv)?);
        }
    }
    if let Ok(rv) = obj.get::<_, Value>("range")
        && !rv.is_undefined()
    {
        if rv.is_null() {
            spec.range = None;
        } else {
            spec.range = Some(js_val_to_f32(&rv)?);
        }
    }
    if let Ok(dv) = obj.get::<_, Value>("direction")
        && !dv.is_undefined()
    {
        if dv.is_null() {
            spec.direction = Some(None);
        } else {
            spec.direction = Some(Some(js_val_to_vec3(&dv)?));
        }
    }
    if let Ok(cv) = obj.get::<_, Value>("coneDeg")
        && !cv.is_undefined()
    {
        if cv.is_null() {
            spec.cone_deg = Some(None);
        } else {
            spec.cone_deg = Some(Some(js_val_to_f32(&cv)?));
        }
    }
    if let Ok(sv) = obj.get::<_, Value>("shadowCaster")
        && !sv.is_undefined()
    {
        if sv.is_null() {
            spec.shadow_caster = None;
        } else {
            spec.shadow_caster = Some(sv.as_bool()?);
        }
    }
    Some(spec)
}

fn parse_particle_burst_js(val: Option<Value<'_>>) -> Option<ParticleBurstSpec> {
    let mut spec = ParticleBurstSpec {
        profile: None,
        tail_offset: [0.0; 3],
        streak_seconds: 0.0,
        camera_space: false,
        position: [0.0; 3],
        velocity: [0.0; 3],
        spread: default_particle_spread(),
        count: default_particle_count(),
        color: default_particle_color(),
        size: default_particle_size(),
        lifetime: default_particle_lifetime(),
        gravity_scale: default_particle_gravity_scale(),
    };
    let Some(v) = val else {
        return Some(spec);
    };
    if v.is_undefined() || v.is_null() {
        return Some(spec);
    }
    let obj = v.as_object()?;
    let profile = obj.get::<_, Value>("profile").ok()?;
    if !profile.is_undefined() {
        let json = profile
            .ctx()
            .json_stringify(&profile)
            .ok()??
            .to_string()
            .ok()?;
        spec.profile = Some(serde_json::from_str(&json).ok()?);
    }
    spec.camera_space = obj.get("cameraSpace").unwrap_or(false);
    if let Ok(v) = obj.get::<_, Value>("tailOffset")
        && !v.is_undefined()
    {
        spec.tail_offset = js_val_to_vec3(&v)?;
    }
    if let Ok(v) = obj.get::<_, Value>("streakSeconds")
        && !v.is_undefined()
    {
        spec.streak_seconds = js_val_to_f32(&v)?;
    }
    if let Ok(pv) = obj.get::<_, Value>("position")
        && !pv.is_undefined()
    {
        spec.position = js_val_to_vec3(&pv)?;
    }
    if let Ok(vv) = obj.get::<_, Value>("velocity")
        && !vv.is_undefined()
    {
        spec.velocity = js_val_to_vec3(&vv)?;
    }
    if let Ok(sv) = obj.get::<_, Value>("spread")
        && !sv.is_undefined()
    {
        spec.spread = js_val_to_f32(&sv)?;
    }
    if let Ok(cv) = obj.get::<_, Value>("count")
        && !cv.is_undefined()
    {
        let n = cv.as_number()?;
        if !n.is_finite() || n < 0.0 || n > u32::MAX as f64 {
            return None;
        }
        spec.count = n as u32;
    }
    if let Ok(cv) = obj.get::<_, Value>("color")
        && !cv.is_undefined()
    {
        spec.color = js_val_to_vec4(&cv)?;
    }
    if let Ok(sv) = obj.get::<_, Value>("size")
        && !sv.is_undefined()
    {
        spec.size = js_val_to_f32(&sv)?;
    }
    if let Ok(lv) = obj.get::<_, Value>("lifetime")
        && !lv.is_undefined()
    {
        spec.lifetime = js_val_to_f32(&lv)?;
    }
    if let Ok(gv) = obj.get::<_, Value>("gravityScale")
        && !gv.is_undefined()
    {
        spec.gravity_scale = js_val_to_f32(&gv)?;
    }
    Some(spec)
}

fn entity_to_js<'js>(ctx: &Ctx<'js>, e: &ScriptEntityView) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("name", e.name.as_str())?;
    let tags = rquickjs::Array::new(ctx.clone())?;
    for (i, t) in e.tags.iter().enumerate() {
        tags.set(i, t.as_str())?;
    }
    obj.set("tags", tags)?;
    obj.set("position", vec3_to_js(ctx, e.position)?)?;
    obj.set("rotation", quat_to_js(ctx, e.rotation)?)?;
    obj.set("linearVelocity", vec3_to_js(ctx, e.linear_velocity)?)?;
    obj.set("angularVelocity", vec3_to_js(ctx, e.angular_velocity)?)?;
    Ok(obj)
}

fn vec3_to_js<'js>(ctx: &Ctx<'js>, v: [f32; 3]) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("x", v[0] as f64)?;
    obj.set("y", v[1] as f64)?;
    obj.set("z", v[2] as f64)?;
    Ok(obj)
}

fn vec2_to_js<'js>(ctx: &Ctx<'js>, v: [f32; 2]) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("x", v[0] as f64)?;
    obj.set("y", v[1] as f64)?;
    Ok(obj)
}

fn quat_to_js<'js>(ctx: &Ctx<'js>, q: [f32; 4]) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("x", q[0] as f64)?;
    obj.set("y", q[1] as f64)?;
    obj.set("z", q[2] as f64)?;
    obj.set("w", q[3] as f64)?;
    Ok(obj)
}

fn collision_to_js<'js>(ctx: &Ctx<'js>, ev: &CollisionEvent) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("tick", ev.tick as f64)?;
    obj.set("entityA", ev.name_a.as_str())?;
    obj.set("entityB", ev.name_b.as_str())?;
    obj.set("point", vec3_to_js(ctx, ev.point)?)?;
    obj.set("normal", vec3_to_js(ctx, ev.normal)?)?;
    obj.set("isSensor", ev.is_sensor)?;
    Ok(obj)
}

fn span_to_js<'js>(ctx: &Ctx<'js>, span: &RaySpan) -> rquickjs::Result<Object<'js>> {
    let obj = raycast_to_js(ctx, &span.entry)?;
    if let Some(exit) = &span.exit {
        obj.set("exit", raycast_to_js(ctx, exit)?)?;
    } else {
        obj.set("exit", Value::new_null(ctx.clone()))?;
    }
    Ok(obj)
}

fn raycast_to_js<'js>(ctx: &Ctx<'js>, hit: &RaycastHit) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("entity", hit.name.as_str())?;
    obj.set("point", vec3_to_js(ctx, hit.point)?)?;
    obj.set("normal", vec3_to_js(ctx, hit.normal)?)?;
    obj.set("distance", hit.distance as f64)?;
    Ok(obj)
}

fn js_err(err: rquickjs::Error) -> ScriptError {
    ScriptError::Runtime(err.to_string())
}

fn format_caught(err: rquickjs::CaughtError<'_>) -> String {
    match err {
        rquickjs::CaughtError::Exception(ex) => {
            let msg = ex.message().unwrap_or_default();
            let stack = ex.stack().unwrap_or_default();
            if stack.is_empty() {
                msg
            } else {
                format!("{msg}\n{stack}")
            }
        }
        rquickjs::CaughtError::Value(v) => format!("JS threw value: {v:?}"),
        rquickjs::CaughtError::Error(e) => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::EntityId;

    #[derive(Default)]
    struct MockHost {
        tick: u64,
        dt: f32,
        ray_misses: bool,
        rand_calls: usize,
        positions_set: Vec<(String, [f32; 3])>,
        impulses: Vec<(String, [f32; 3])>,
        spawned: Vec<SpawnEntitySpec>,
        despawned: Vec<String>,
        sounds: Vec<String>,
        panel_borders: Vec<f32>,
        logs: Vec<String>,
        assertion_failure: Option<String>,
    }

    impl ScriptHost for MockHost {
        fn tick(&self) -> u64 {
            self.tick
        }
        fn dt(&self) -> f32 {
            self.dt
        }
        fn elapsed_secs(&self) -> f64 {
            self.tick as f64 * self.dt as f64
        }
        fn get_entity(&self, name: &str) -> Option<ScriptEntityView> {
            (name == "ball").then(|| ScriptEntityView {
                name: "ball".into(),
                tags: vec!["player".into()],
                position: [0.0, 2.5, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                linear_velocity: [0.0, -1.0, 0.0],
                angular_velocity: [0.0; 3],
            })
        }
        fn list_entities(&self) -> Vec<ScriptEntityView> {
            self.get_entity("ball").into_iter().collect()
        }
        fn set_position(&mut self, name: &str, pos: [f32; 3]) -> bool {
            if name == "ball" {
                self.positions_set.push((name.to_string(), pos));
                true
            } else {
                false
            }
        }
        fn set_velocity(&mut self, name: &str, _vel: [f32; 3]) -> bool {
            name == "ball"
        }
        fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) -> bool {
            if name == "ball" {
                self.impulses.push((name.to_string(), impulse));
                true
            } else {
                false
            }
        }
        fn spawn_entity(&mut self, spec: SpawnEntitySpec) -> bool {
            self.spawned.push(spec);
            true
        }
        fn despawn_entity(&mut self, name: &str) -> bool {
            self.despawned.push(name.to_string());
            true
        }
        fn play_sound(&mut self, clip: String, _vol: f32, _pitch: f32) {
            self.sounds.push(clip);
        }
        fn hud_panel(
            &mut self,
            _x: f32,
            _y: f32,
            _w: f32,
            _h: f32,
            _fill: [f32; 4],
            _border: [f32; 4],
            border_px: f32,
        ) {
            self.panel_borders.push(border_px);
        }
        fn is_key_down(&self, key: &str) -> bool {
            key == "KeyD"
        }
        fn input_axis(&self, name: &str) -> f32 {
            if name == "horizontal" { 1.0 } else { 0.0 }
        }
        fn raycast(
            &self,
            _o: [f32; 3],
            _d: [f32; 3],
            _max: f32,
            _: Option<&str>,
        ) -> Option<RaycastHit> {
            if self.ray_misses {
                return None;
            }
            Some(RaycastHit {
                entity: EntityId::new(0, 1),
                name: "floor".into(),
                point: [0.0, 0.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                distance: 2.5,
            })
        }
        fn next_rand(&mut self) -> f32 {
            self.rand_calls += 1;
            0.25
        }
        fn log(&mut self, message: String) {
            self.logs.push(message);
        }
        fn record_assertion_failure(&mut self, message: String) {
            if self.assertion_failure.is_none() {
                self.assertion_failure = Some(message);
            }
        }
        fn take_assertion_failure(&mut self) -> Option<String> {
            self.assertion_failure.take()
        }
    }

    #[test]
    fn rounded_panels_fall_back_to_existing_panel_hosts() {
        let host = Rc::new(RefCell::new(MockHost::default()));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_source(
            "panel.ts",
            r#"export function onInit(w) {
                w.ui.panel(0, 0, 1, 1);
                w.ui.panel(0, 0, 1, 1, undefined, undefined, 6, 0.5);
                w.ui.panel(0, 0, 1, 1, undefined, undefined, 3, "invalid");
            }"#,
        )
        .unwrap();
        rt.call_init().unwrap();
        assert_eq!(host.borrow().panel_borders, [2., 6.]);
    }

    #[test]
    fn enforces_strict_null_contract_and_deterministic_globals() {
        let host = Rc::new(RefCell::new(MockHost {
            tick: 60,
            dt: 1.0 / 60.0,
            ray_misses: true,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host).unwrap();
        rt.load_source(
            "nulls.ts",
            r#"
            export function onInit(world: any): void {
                const missing = world.getEntity("does_not_exist");
                world.assert(missing === null, "getEntity(missing) must be strictly null");
                const hit = world.raycast(0, 0, 0, 0, -1, 0, 10);
                world.assert(hit === null, "missed raycast must be strictly null");
                world.assert(Math.random() === 0.25, "Math.random must route to deterministic RNG");
                world.assert(Date.now() === 1000, "Date.now must route to simulation clock");
                world.assert(new Date().getTime() === 1000, "new Date().getTime() must route to simulation clock");
                world.assert(new Date(4242).getTime() === 4242, "new Date(ms) must preserve explicit timestamps");
            }
            "#,
        )
        .unwrap();
        rt.call_init().unwrap();
    }

    #[test]
    fn post_step_hooks_follow_the_active_generation() {
        let host = Rc::new(RefCell::new(MockHost {
            tick: 7,
            dt: 0.125,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_source("idle.js", "export function onFixedUpdate() {}")
            .unwrap();
        rt.call_after_fixed_update(0.125).unwrap();
        rt.load_source(
            "feedback.js",
            r#"export function onAfterFixedUpdate(w, dt) {
                w.assert(w.tick === 7 && w.dt === dt && dt === 0.125, "wrong clock");
                w.log("named");
            }"#,
        )
        .unwrap();
        rt.load_source(
            "ui.js",
            r#"export default { onAfterFixedUpdate(w) { w.log("default"); } }"#,
        )
        .unwrap();
        rt.call_after_fixed_update(0.125).unwrap();
        assert!(
            rt.reload_source("broken.js", "throw new Error('bad')")
                .is_err()
        );
        rt.call_after_fixed_update(0.125).unwrap();
        rt.reload_source("idle.js", "export function onFixedUpdate() {}")
            .unwrap();
        rt.call_after_fixed_update(0.125).unwrap();
        assert_eq!(host.borrow().logs, ["named", "default", "named", "default"]);
        rt.reload_source(
            "fail.js",
            r#"export function onAfterFixedUpdate(w) { w.assert(false, "late"); }"#,
        )
        .unwrap();
        assert!(matches!(rt.call_after_fixed_update(0.125),
            Err(ScriptError::AssertionFailed(message)) if message == "late"));
    }

    #[test]
    fn evaluation_failure_is_isolated_and_subsequent_retry_succeeds() {
        let dir = std::env::temp_dir().join("kardyn_ts_eval_isolation_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let dep = dir.join("dep.ts");
        let entry = dir.join("entry.ts");
        std::fs::write(&dep, "export const VAL = 1;\n").unwrap();
        std::fs::write(
            &entry,
            r#"
            import { VAL } from "./dep";
            export function onFixedUpdate(world: any): void {
                const leaked = (globalThis as any).__leaked_flag ?? "clean";
                world.log(`val=${VAL} flag=${leaked}`);
            }
            "#,
        )
        .unwrap();

        let host = Rc::new(RefCell::new(MockHost {
            tick: 1,
            dt: 1.0 / 60.0,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_file(&entry).unwrap();
        rt.call_fixed_update(1.0 / 60.0).unwrap();
        assert_eq!(host.borrow().logs, vec!["val=1 flag=clean"]);

        // Candidate mutates globalThis, calls Math.random(), console.log, and host setPosition, then throws.
        std::fs::write(
            &dep,
            r#"
            (globalThis as any).__leaked_flag = "poisoned";
            Math.random();
            console.log("leaked_candidate_log");
            (globalThis as any).__kardyn_world.setPosition("ball", 9, 2, 0);
            throw new Error("boom during module eval");
            export const VAL = 2;
            "#,
        )
        .unwrap();
        assert!(rt.reload_files(&[&entry]).is_err());

        // Active context AND live simulation host must remain completely untouched.
        assert_eq!(host.borrow().rand_calls, 0);
        assert!(host.borrow().positions_set.is_empty());
        assert_eq!(host.borrow().logs, vec!["val=1 flag=clean"]);
        rt.call_fixed_update(1.0 / 60.0).unwrap();
        assert_eq!(
            host.borrow().logs,
            vec!["val=1 flag=clean", "val=1 flag=clean"]
        );

        // Fixing the dependency must cleanly reload on the very next attempt.
        std::fs::write(&dep, "export const VAL = 3;\n").unwrap();
        rt.reload_files(&[&entry]).unwrap();
        rt.call_fixed_update(1.0 / 60.0).unwrap();
        assert_eq!(
            host.borrow().logs,
            vec!["val=1 flag=clean", "val=1 flag=clean", "val=3 flag=clean"]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_module_identity_is_consistent_across_initial_load_and_reload() {
        let dir = std::env::temp_dir().join("kardyn_ts_shared_identity_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let shared = dir.join("shared.ts");
        let entry_a = dir.join("a.ts");
        let entry_b = dir.join("b.ts");
        std::fs::write(
            &shared,
            "let count = 0; export function bump(): number { count += 1; return count; }\n",
        )
        .unwrap();
        std::fs::write(
            &entry_a,
            r#"
            import { bump } from "./shared";
            export function onFixedUpdate(world: any): void { world.log("a=" + bump()); }
            "#,
        )
        .unwrap();
        std::fs::write(
            &entry_b,
            r#"
            import { bump } from "./shared";
            export function onFixedUpdate(world: any): void { world.log("b=" + bump()); }
            "#,
        )
        .unwrap();

        let host = Rc::new(RefCell::new(MockHost {
            tick: 1,
            dt: 1.0 / 60.0,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_file(&entry_a).unwrap();
        rt.load_file(&entry_b).unwrap();
        rt.call_fixed_update(1.0 / 60.0).unwrap();
        assert_eq!(host.borrow().logs, vec!["a=1", "b=2"]);

        rt.reload_files(&[&entry_a, &entry_b]).unwrap();
        rt.call_fixed_update(1.0 / 60.0).unwrap();
        assert_eq!(host.borrow().logs, vec!["a=1", "b=2", "a=1", "b=2"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_reload_preserves_previously_working_hooks() {
        let host = Rc::new(RefCell::new(MockHost {
            tick: 1,
            dt: 1.0 / 60.0,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_source(
            "good.ts",
            r#"
            export function onFixedUpdate(world: any): void {
                world.log("still_working");
            }
            "#,
        )
        .unwrap();

        // Broken TypeScript must fail reload without clearing existing hooks.
        let err = rt.reload_source("broken.ts", "export function onFixedUpdate( { syntax error");
        assert!(err.is_err());

        rt.call_fixed_update(1.0 / 60.0).unwrap();
        assert_eq!(host.borrow().logs, vec!["still_working"]);
    }

    #[test]
    fn resolves_relative_typescript_imports_and_tracks_dependencies() {
        let dir = std::env::temp_dir().join("kardyn_ts_imports_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let helper = dir.join("helper.ts");
        let main_ts = dir.join("main.ts");
        std::fs::write(&helper, "export const BOOST: number = 4.5;\n").unwrap();
        std::fs::write(
            &main_ts,
            r#"
            import { BOOST } from "./helper";
            export function onInit(world: any): void {
                world.log("boost=" + BOOST.toFixed(1));
            }
            "#,
        )
        .unwrap();

        let host = Rc::new(RefCell::new(MockHost {
            tick: 1,
            dt: 1.0 / 60.0,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_file(&main_ts).unwrap();
        rt.call_init().unwrap();
        assert_eq!(host.borrow().logs, vec!["boost=4.5"]);
        assert_eq!(rt.loaded_dependencies().len(), 2);

        // Edit imported helper and verify reload picks up the updated export!
        std::fs::write(&helper, "export const BOOST: number = 9.0;\n").unwrap();
        rt.reload_files(&[&main_ts]).unwrap();
        rt.call_init().unwrap();
        assert_eq!(host.borrow().logs, vec!["boost=4.5", "boost=9.0"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn infinite_loop_is_interrupted_by_timeout_guard() {
        let host = Rc::new(RefCell::new(MockHost::default()));
        let mut rt = ScriptRuntime::new(host).unwrap();
        rt.set_hook_timeout_ms(50);
        rt.load_source(
            "loop.ts",
            "export function onInit(): void { while (true) {} }",
        )
        .unwrap();
        let err = rt.call_init().unwrap_err();
        assert!(err.to_string().contains("interrupted"));
    }

    #[test]
    fn direct_native_bindings_match_contract_and_empty_hooks_short_circuit() {
        #[derive(Default)]
        struct BridgeHost {
            logs: Vec<String>,
            hud_calls: usize,
            online: bool,
        }
        impl ScriptHost for BridgeHost {
            fn tick(&self) -> u64 {
                5
            }
            fn dt(&self) -> f32 {
                1.0 / 60.0
            }
            fn elapsed_secs(&self) -> f64 {
                5.0 / 60.0
            }
            fn get_entity(&self, _: &str) -> Option<ScriptEntityView> {
                None
            }
            fn list_entities(&self) -> Vec<ScriptEntityView> {
                Vec::new()
            }
            fn set_position(&mut self, _: &str, _: [f32; 3]) -> bool {
                false
            }
            fn set_velocity(&mut self, _: &str, _: [f32; 3]) -> bool {
                false
            }
            fn apply_impulse(&mut self, _: &str, _: [f32; 3]) -> bool {
                false
            }
            fn spawn_entity(&mut self, _: SpawnEntitySpec) -> bool {
                false
            }
            fn despawn_entity(&mut self, _: &str) -> bool {
                false
            }
            fn play_sound(&mut self, _: String, _: f32, _: f32) {}
            fn is_key_down(&self, _: &str) -> bool {
                false
            }
            fn input_axis(&self, _: &str) -> f32 {
                0.0
            }
            fn raycast(
                &self,
                _: [f32; 3],
                _: [f32; 3],
                _: f32,
                _: Option<&str>,
            ) -> Option<RaycastHit> {
                None
            }
            fn next_rand(&mut self) -> f32 {
                0.5
            }
            fn log(&mut self, message: String) {
                self.logs.push(message);
            }
            fn record_assertion_failure(&mut self, msg: String) {
                panic!("script assertion failed: {msg}");
            }
            fn take_assertion_failure(&mut self) -> Option<String> {
                None
            }
            fn network_snapshot(&self) -> network::SessionSnapshot {
                if self.online {
                    network::SessionSnapshot {
                        online: true,
                        tick: 9,
                        local_player_id: Some(2),
                        players: vec![network::PlayerInput {
                            player_id: 2,
                            input: network::LocalInput {
                                buttons: 3,
                                axes: [0.5, -0.25],
                            },
                        }],
                    }
                } else {
                    network::SessionSnapshot::default()
                }
            }
            fn ability(&mut self, actor: &str, request: abilities::Request) -> abilities::Reply {
                match (actor, request) {
                    ("hero", abilities::Request::Cooldown { id }) if id == "dash" => {
                        abilities::Reply::Ticks(42)
                    }
                    ("hero", abilities::Request::Modifier { key }) if key == "dmg" => {
                        abilities::Reply::Modifier(7)
                    }
                    ("hero", abilities::Request::Status { id }) if id == "burn" => {
                        abilities::Reply::Status(kardyn_core::abilities::ActiveEffect {
                            spec: kardyn_core::abilities::EffectSpec {
                                id: "burn".into(),
                                duration_ticks: 60,
                                max_stacks: 1,
                                pulse: None,
                                silence: false,
                                modifiers: Default::default(),
                            },
                            remaining_ticks: 15,
                            stacks: 1,
                            next_pulse_ticks: None,
                        })
                    }
                    _ => abilities::Reply::Unavailable,
                }
            }
            fn inventory(&mut self, request: inventory::Request) -> inventory::Reply {
                match request {
                    inventory::Request::Count { owner, item }
                        if owner == "hero" && item == "cell" =>
                    {
                        inventory::Reply::Count(3)
                    }
                    inventory::Request::Equipped { owner, slot }
                        if owner == "hero" && slot == "hand" =>
                    {
                        inventory::Reply::Equipped(Some("blade".into()))
                    }
                    inventory::Request::Modifier { owner, key }
                        if owner == "hero" && key == "jump" =>
                    {
                        inventory::Reply::Modifier(2)
                    }
                    _ => inventory::Reply::Unavailable,
                }
            }
            fn component_data(&mut self, request: components::Request) -> components::Reply {
                match request {
                    components::Request::Has { entity, key }
                        if entity == "hero" && key == "tag" =>
                    {
                        components::Reply::Success(true)
                    }
                    _ => components::Reply::Unavailable,
                }
            }
            fn navigation_status(&mut self, name: &str) -> &'static str {
                if name == "bot0" { "arrived" } else { "idle" }
            }
            fn spatial_query(&self, spec: SpatialQuery) -> Vec<String> {
                if spec.layers == Some(2) && spec.radius == Some(1.5) {
                    vec!["crate".into()]
                } else {
                    Vec::new()
                }
            }
            fn hud_rect(&mut self, _: f32, _: f32, _: f32, _: f32, _: [f32; 4]) {
                self.hud_calls += 1;
            }
            fn hud_bar(
                &mut self,
                _: f32,
                _: f32,
                _: f32,
                _: f32,
                _: f32,
                _: [f32; 4],
                _: [f32; 4],
            ) {
                self.hud_calls += 1;
            }
            fn hud_text(&mut self, _: f32, _: f32, text: String, _: f32, _: [f32; 4], align: &str) {
                self.hud_calls += 1;
                self.logs.push(format!("hud:{text}:{align}"));
            }
        }

        // Verify transpile cache hits cleanly and does not cache syntax errors.
        let src = "export const ANSWER: number = 42;";
        let js1 = transpile_typescript("cache_check.ts", src).unwrap();
        let js2 = transpile_typescript("cache_check.ts", src).unwrap();
        assert_eq!(js1, js2);
        assert!(transpile_typescript("bad.ts", "export const = ;").is_err());

        let host = Rc::new(RefCell::new(BridgeHost {
            online: true,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_source(
            "bindings.ts",
            r#"
            export function onInit(w: any): void {
                w.assert(w.abilities.cooldown("hero", "dash") === 42, "cooldown hit");
                w.assert(w.abilities.cooldown("hero", "missing") === null, "cooldown miss");
                w.assert(w.abilities.cooldown(123, "dash") === null, "cooldown non-string");
                w.assert(w.abilities.modifier("hero", "dmg") === 7, "ability modifier hit");
                w.assert(w.abilities.modifier("hero", "none") === 0, "ability modifier miss");
                const burn = w.abilities.status("hero", "burn");
                w.assert(burn !== null && burn.remainingTicks === 15 && burn.spec.id === "burn", "status hit");
                w.assert(w.abilities.status("hero", "none") === null, "status miss");

                w.assert(w.inventory.count("hero", "cell") === 3, "inv count hit");
                w.assert(w.inventory.count("hero", "none") === 0, "inv count miss");
                w.assert(w.inventory.equipped("hero", "hand") === "blade", "inv equipped hit");
                w.assert(w.inventory.equipped("hero", "feet") === null, "inv equipped miss");
                w.assert(w.inventory.modifier("hero", "jump") === 2, "inv modifier hit");

                w.assert(w.components.has("hero", "tag") === true, "comp has hit");
                w.assert(w.components.has("hero", "other") === false, "comp has miss");

                w.assert(w.navigationStatus("bot0") === "arrived", "nav status hit");
                w.assert(w.navigationStatus("unknown") === "idle", "nav status miss");
                w.assert(w.navigationStatus(99) === "idle", "nav status non-string");

                const net = w.network.snapshot();
                w.assert(net.online === true && net.tick === 9 && net.localPlayerId === 2, "net header");
                w.assert(net.players.length === 1 && net.players[0].input.buttons === 3, "net player");

                const hits = w.overlapSphere([0, 0, 0], 1.5, { layers: 2 });
                w.assert(hits.length === 1 && hits[0] === "crate", "overlapSphere hit");
                const bad = w.overlapSphere([0, 0, 0], 1.5, { layers: 2, bogus: 1 });
                w.assert(bad.length === 0, "overlapSphere rejects unknown options");

                w.ui.rect(0.1, 0.1, 0.2, 0.2);
                w.ui.bar(0.1, 0.2, 0.2, 0.05, 0.5);
                w.ui.text(0.1, 0.3, 12345, undefined, undefined, "right");
            }
            "#,
        )
        .unwrap();
        assert!(rt.vm.has_init.get());
        assert!(!rt.vm.has_fixed_update.get());
        assert!(!rt.vm.has_collision.get());
        assert!(!rt.vm.has_after_update.get());

        rt.call_init().unwrap();
        // Empty hooks must be safe no-ops.
        rt.call_fixed_update(1.0 / 60.0).unwrap();
        rt.call_collision(&CollisionEvent {
            tick: 1,
            entity_a: EntityId::new(1, 1),
            entity_b: EntityId::new(2, 1),
            name_a: "a".into(),
            name_b: "b".into(),
            point: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            is_sensor: false,
        })
        .unwrap();

        let h = host.borrow();
        assert_eq!(h.hud_calls, 3);
        assert_eq!(h.logs, vec!["hud:12345:right"]);
    }
}
