//! Headless-safe deterministic audio clip definitions, WAV/OGG decoding, bus volumes, event log, and offline mixer.

pub mod stream;

pub use stream::{StreamAudioConfig, StreamAudioStats, WavStreamHeader, inspect_wav_header};

use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

pub const AUDIO_BUS_COUNT: usize = 6;
pub const AUDIO_SUB_BUS_COUNT: usize = 5;
pub const DEFAULT_MAX_VOICES: usize = 64;
pub const MAX_TRANSITION_MUSIC_VOICES: usize = 4;
pub const LIVE_MASTER_HEADROOM: f32 = 0.85;
pub const MAX_AUDIO_RAMP_SECS: f32 = 60.0;
pub const MIN_FILTER_CUTOFF_HZ: f32 = 20.0;
pub const MAX_FILTER_CUTOFF_HZ: f32 = 20_000.0;
pub const MIN_FILTER_Q: f32 = 0.5;
pub const MAX_FILTER_Q: f32 = 10.0;
pub const DEFAULT_FILTER_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
pub const MIN_AUX_DELAY_SECS: f32 = 0.01;
pub const MAX_AUX_DELAY_SECS: f32 = 1.0;
pub const MIN_AUX_ROOM_SIZE: f32 = 0.25;
pub const MAX_AUX_ROOM_SIZE: f32 = 2.0;
pub const MAX_AUX_FEEDBACK: f32 = 0.85;
pub const MIN_AUX_DAMPING_HZ: f32 = 200.0;
pub const MAX_AUX_DAMPING_HZ: f32 = 20_000.0;
pub const MAX_AUX_BUFFER_FRAMES: usize = 96_000;
const MIX_CHUNK_FRAMES: usize = 128;

#[inline]
fn flush_denormal(x: f32) -> f32 {
    if x.abs() < 1e-20 || !x.is_finite() {
        0.0
    } else {
        x
    }
}

pub fn is_valid_audio_ramp_secs(seconds: f32) -> bool {
    seconds.is_finite() && (0.0..=MAX_AUDIO_RAMP_SECS).contains(&seconds)
}

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("failed to read audio file {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("unsupported or invalid WAV file {path}: {message}")]
    InvalidWav { path: String, message: String },
    #[error("unsupported or invalid OGG Vorbis file {path}: {message}")]
    InvalidOgg { path: String, message: String },
    #[error("unsupported streaming audio source {path}: {message}")]
    UnsupportedStream { path: String, message: String },
}

/// Logical mixer bus for runtime volume scaling, filtering, and aux sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioBus {
    Master,
    Sfx,
    Music,
    Ambience,
    Voice,
    Ui,
}

impl AudioBus {
    pub const ALL: [Self; AUDIO_BUS_COUNT] = [
        Self::Master,
        Self::Sfx,
        Self::Music,
        Self::Ambience,
        Self::Voice,
        Self::Ui,
    ];

    pub const SUB_BUSES: [Self; AUDIO_SUB_BUS_COUNT] = [
        Self::Sfx,
        Self::Music,
        Self::Ambience,
        Self::Voice,
        Self::Ui,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "master" => Some(Self::Master),
            "sfx" | "effects" => Some(Self::Sfx),
            "music" | "bgm" => Some(Self::Music),
            "ambience" | "ambient" => Some(Self::Ambience),
            "voice" | "dialogue" | "dialog" => Some(Self::Voice),
            "ui" => Some(Self::Ui),
            _ => None,
        }
    }

    pub fn parse_sub_bus(name: &str) -> Option<Self> {
        Self::parse(name).filter(|b| b.is_sub_bus())
    }

    pub fn is_sub_bus(self) -> bool {
        !matches!(self, Self::Master)
    }

    pub fn all_index(self) -> usize {
        match self {
            Self::Master => 0,
            Self::Sfx => 1,
            Self::Music => 2,
            Self::Ambience => 3,
            Self::Voice => 4,
            Self::Ui => 5,
        }
    }

    pub fn sub_bus_index(self) -> Option<usize> {
        match self {
            Self::Master => None,
            Self::Sfx => Some(0),
            Self::Music => Some(1),
            Self::Ambience => Some(2),
            Self::Voice => Some(3),
            Self::Ui => Some(4),
        }
    }
}

/// Per-bus linear volume multipliers (`[0.0, 2.0]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioBusVolumes {
    #[serde(default = "default_bus_volume")]
    pub master: f32,
    #[serde(default = "default_bus_volume")]
    pub sfx: f32,
    #[serde(default = "default_bus_volume")]
    pub music: f32,
    #[serde(default = "default_bus_volume")]
    pub ambience: f32,
    #[serde(default = "default_bus_volume")]
    pub voice: f32,
    #[serde(default = "default_bus_volume")]
    pub ui: f32,
}

fn default_bus_volume() -> f32 {
    1.0
}

impl Default for AudioBusVolumes {
    fn default() -> Self {
        Self {
            master: 1.0,
            sfx: 1.0,
            music: 1.0,
            ambience: 1.0,
            voice: 1.0,
            ui: 1.0,
        }
    }
}

impl AudioBusVolumes {
    pub fn get(&self, bus: AudioBus) -> f32 {
        match bus {
            AudioBus::Master => self.master,
            AudioBus::Sfx => self.sfx,
            AudioBus::Music => self.music,
            AudioBus::Ambience => self.ambience,
            AudioBus::Voice => self.voice,
            AudioBus::Ui => self.ui,
        }
    }

    pub fn set(&mut self, bus: AudioBus, volume: f32) -> bool {
        if !volume.is_finite() {
            return false;
        }
        let clamped = volume.clamp(0.0, 2.0);
        match bus {
            AudioBus::Master => self.master = clamped,
            AudioBus::Sfx => self.sfx = clamped,
            AudioBus::Music => self.music = clamped,
            AudioBus::Ambience => self.ambience = clamped,
            AudioBus::Voice => self.voice = clamped,
            AudioBus::Ui => self.ui = clamped,
        }
        true
    }

    pub fn effective_gain(&self, is_music: bool) -> f32 {
        if is_music {
            self.master * self.music
        } else {
            self.master * self.sfx
        }
    }

    pub fn effective_gain_for_bus(&self, bus: AudioBus) -> f32 {
        match bus {
            AudioBus::Master => self.master,
            sub => self.master * self.get(sub),
        }
    }
}

fn default_filter_q() -> f32 {
    DEFAULT_FILTER_Q
}

fn default_filter_mix() -> f32 {
    1.0
}

fn default_aux_delay_secs() -> f32 {
    0.25
}

fn default_delay_feedback() -> f32 {
    0.35
}

fn default_delay_damping_hz() -> f32 {
    6_000.0
}

fn default_delay_cross_feed() -> f32 {
    0.25
}

fn default_room_size() -> f32 {
    1.0
}

fn default_room_feedback() -> f32 {
    0.55
}

fn default_room_damping_hz() -> f32 {
    4_500.0
}

fn default_aux_return_gain() -> f32 {
    1.0
}

fn default_music_volume() -> f32 {
    0.6
}

fn default_true() -> bool {
    true
}

fn default_pitch() -> f32 {
    1.0
}

fn default_transition_fade_secs() -> f32 {
    0.5
}

/// Per-bus 2-pole state-variable filter configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
pub enum BusFilterSpec {
    Off {
        #[serde(default, rename = "fadeSeconds", skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
    LowPass {
        #[serde(rename = "cutoffHz")]
        cutoff_hz: f32,
        #[serde(default = "default_filter_q")]
        q: f32,
        #[serde(default = "default_filter_mix")]
        mix: f32,
        #[serde(default, rename = "fadeSeconds", skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
    HighPass {
        #[serde(rename = "cutoffHz")]
        cutoff_hz: f32,
        #[serde(default = "default_filter_q")]
        q: f32,
        #[serde(default = "default_filter_mix")]
        mix: f32,
        #[serde(default, rename = "fadeSeconds", skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
    BandPass {
        #[serde(rename = "cutoffHz")]
        cutoff_hz: f32,
        #[serde(default = "default_filter_q")]
        q: f32,
        #[serde(default = "default_filter_mix")]
        mix: f32,
        #[serde(default, rename = "fadeSeconds", skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
}

impl Default for BusFilterSpec {
    fn default() -> Self {
        Self::Off { fade_secs: 0.0 }
    }
}

impl BusFilterSpec {
    pub fn validate(&self) -> bool {
        match *self {
            Self::Off { fade_secs } => is_valid_audio_ramp_secs(fade_secs),
            Self::LowPass {
                cutoff_hz,
                q,
                mix,
                fade_secs,
            }
            | Self::HighPass {
                cutoff_hz,
                q,
                mix,
                fade_secs,
            }
            | Self::BandPass {
                cutoff_hz,
                q,
                mix,
                fade_secs,
            } => {
                cutoff_hz.is_finite()
                    && (MIN_FILTER_CUTOFF_HZ..=MAX_FILTER_CUTOFF_HZ).contains(&cutoff_hz)
                    && q.is_finite()
                    && (MIN_FILTER_Q..=MAX_FILTER_Q).contains(&q)
                    && mix.is_finite()
                    && (0.0..=1.0).contains(&mix)
                    && is_valid_audio_ramp_secs(fade_secs)
            }
        }
    }

    pub fn without_fade(self) -> Self {
        match self {
            Self::Off { .. } => Self::Off { fade_secs: 0.0 },
            Self::LowPass {
                cutoff_hz, q, mix, ..
            } => Self::LowPass {
                cutoff_hz,
                q,
                mix,
                fade_secs: 0.0,
            },
            Self::HighPass {
                cutoff_hz, q, mix, ..
            } => Self::HighPass {
                cutoff_hz,
                q,
                mix,
                fade_secs: 0.0,
            },
            Self::BandPass {
                cutoff_hz, q, mix, ..
            } => Self::BandPass {
                cutoff_hz,
                q,
                mix,
                fade_secs: 0.0,
            },
        }
    }
}

/// Shared stereo aux effect processor configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
pub enum AuxEffectSpec {
    Off {
        #[serde(default, rename = "fadeSeconds", skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
    Delay {
        #[serde(default = "default_aux_delay_secs", rename = "delaySeconds")]
        delay_secs: f32,
        #[serde(default = "default_delay_feedback")]
        feedback: f32,
        #[serde(default = "default_delay_damping_hz", rename = "dampingHz")]
        damping_hz: f32,
        #[serde(default = "default_delay_cross_feed", rename = "crossFeed")]
        cross_feed: f32,
        #[serde(default = "default_aux_return_gain", rename = "returnGain")]
        return_gain: f32,
        #[serde(default, rename = "fadeSeconds", skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
    Room {
        #[serde(default = "default_room_size", rename = "roomSize")]
        room_size: f32,
        #[serde(default = "default_room_feedback")]
        feedback: f32,
        #[serde(default = "default_room_damping_hz", rename = "dampingHz")]
        damping_hz: f32,
        #[serde(default = "default_aux_return_gain", rename = "returnGain")]
        return_gain: f32,
        #[serde(default, rename = "fadeSeconds", skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
}

impl Default for AuxEffectSpec {
    fn default() -> Self {
        Self::Off { fade_secs: 0.0 }
    }
}

impl AuxEffectSpec {
    pub fn validate(&self) -> bool {
        match *self {
            Self::Off { fade_secs } => is_valid_audio_ramp_secs(fade_secs),
            Self::Delay {
                delay_secs,
                feedback,
                damping_hz,
                cross_feed,
                return_gain,
                fade_secs,
            } => {
                delay_secs.is_finite()
                    && (MIN_AUX_DELAY_SECS..=MAX_AUX_DELAY_SECS).contains(&delay_secs)
                    && feedback.is_finite()
                    && (0.0..=MAX_AUX_FEEDBACK).contains(&feedback)
                    && damping_hz.is_finite()
                    && (MIN_AUX_DAMPING_HZ..=MAX_AUX_DAMPING_HZ).contains(&damping_hz)
                    && cross_feed.is_finite()
                    && (0.0..=1.0).contains(&cross_feed)
                    && return_gain.is_finite()
                    && (0.0..=1.0).contains(&return_gain)
                    && is_valid_audio_ramp_secs(fade_secs)
            }
            Self::Room {
                room_size,
                feedback,
                damping_hz,
                return_gain,
                fade_secs,
            } => {
                room_size.is_finite()
                    && (MIN_AUX_ROOM_SIZE..=MAX_AUX_ROOM_SIZE).contains(&room_size)
                    && feedback.is_finite()
                    && (0.0..=MAX_AUX_FEEDBACK).contains(&feedback)
                    && damping_hz.is_finite()
                    && (MIN_AUX_DAMPING_HZ..=MAX_AUX_DAMPING_HZ).contains(&damping_hz)
                    && return_gain.is_finite()
                    && (0.0..=1.0).contains(&return_gain)
                    && is_valid_audio_ramp_secs(fade_secs)
            }
        }
    }

    pub fn without_fade(self) -> Self {
        match self {
            Self::Off { .. } => Self::Off { fade_secs: 0.0 },
            Self::Delay {
                delay_secs,
                feedback,
                damping_hz,
                cross_feed,
                return_gain,
                ..
            } => Self::Delay {
                delay_secs,
                feedback,
                damping_hz,
                cross_feed,
                return_gain,
                fade_secs: 0.0,
            },
            Self::Room {
                room_size,
                feedback,
                damping_hz,
                return_gain,
                ..
            } => Self::Room {
                room_size,
                feedback,
                damping_hz,
                return_gain,
                fade_secs: 0.0,
            },
        }
    }
}

/// How a dynamic music transition handles outgoing tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MusicTransitionMode {
    #[default]
    Crossfade,
    FadeOutIn,
    Replace,
}

/// Fade envelope shape for music transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MusicFadeCurve {
    Linear,
    #[default]
    EqualPower,
}

/// Playback position policy for the incoming track in a music transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MusicContinuity {
    #[default]
    Restart,
    SyncTime,
}

/// Configuration for [`AudioEvent::music_transition`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicTransitionSpec {
    pub clip: String,
    #[serde(default = "default_music_volume")]
    pub volume: f32,
    #[serde(default = "default_true")]
    pub looping: bool,
    #[serde(default = "default_pitch")]
    pub pitch: f32,
    #[serde(default = "default_transition_fade_secs", rename = "fadeSeconds")]
    pub fade_secs: f32,
    #[serde(default)]
    pub mode: MusicTransitionMode,
    #[serde(default)]
    pub curve: MusicFadeCurve,
    #[serde(default)]
    pub continuity: MusicContinuity,
}

impl MusicTransitionSpec {
    pub fn validate(&self) -> bool {
        !self.clip.trim().is_empty()
            && self.volume.is_finite()
            && self.volume > 0.0
            && self.volume <= 2.0
            && self.pitch.is_finite()
            && (0.125..=8.0).contains(&self.pitch)
            && is_valid_audio_ramp_secs(self.fade_secs)
    }
}

/// Deterministic mixer control payload attached to an [`AudioEvent`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AudioMixerCommand {
    /// Clear voices, effect history and bus settings before the destination scene starts.
    SceneReset,
    BusFilter {
        bus: AudioBus,
        spec: BusFilterSpec,
    },
    BusSend {
        bus: AudioBus,
        level: f32,
        #[serde(default, skip_serializing_if = "zero_fade")]
        fade_secs: f32,
    },
    AuxEffect {
        spec: AuxEffectSpec,
    },
    MusicTransition {
        mode: MusicTransitionMode,
        curve: MusicFadeCurve,
        continuity: MusicContinuity,
    },
}

/// Simulation-side target mixer state returned by script/host getter APIs.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioMixerState {
    pub volumes: AudioBusVolumes,
    pub filters: [BusFilterSpec; AUDIO_BUS_COUNT],
    pub sends: [f32; AUDIO_SUB_BUS_COUNT],
    pub aux_effect: AuxEffectSpec,
}

impl Default for AudioMixerState {
    fn default() -> Self {
        Self {
            volumes: AudioBusVolumes::default(),
            filters: [BusFilterSpec::default(); AUDIO_BUS_COUNT],
            sends: [0.0; AUDIO_SUB_BUS_COUNT],
            aux_effect: AuxEffectSpec::default(),
        }
    }
}

impl AudioMixerState {
    pub fn get_filter(&self, bus: AudioBus) -> BusFilterSpec {
        self.filters[bus.all_index()]
    }

    pub fn set_filter(&mut self, bus: AudioBus, spec: BusFilterSpec) -> bool {
        if !spec.validate() {
            return false;
        }
        self.filters[bus.all_index()] = spec.without_fade();
        true
    }

    pub fn get_send(&self, bus: AudioBus) -> f32 {
        bus.sub_bus_index().map(|i| self.sends[i]).unwrap_or(0.0)
    }

    pub fn set_send(&mut self, bus: AudioBus, level: f32, fade_secs: f32) -> bool {
        let Some(idx) = bus.sub_bus_index() else {
            return false;
        };
        if !level.is_finite()
            || !(0.0..=1.0).contains(&level)
            || !is_valid_audio_ramp_secs(fade_secs)
        {
            return false;
        }
        self.sends[idx] = level;
        true
    }

    pub fn get_aux_effect(&self) -> AuxEffectSpec {
        self.aux_effect
    }

    pub fn set_aux_effect(&mut self, spec: AuxEffectSpec) -> bool {
        if !spec.validate() {
            return false;
        }
        self.aux_effect = spec.without_fade();
        true
    }
}

/// Audio clip declaration in a scene file (synthesized tone or PCM WAV/OGG asset).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioClipDesc {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default = "default_freq")]
    pub frequency_hz: f32,
    #[serde(default = "default_duration")]
    pub duration_secs: f32,
    #[serde(default = "default_gain")]
    pub gain: f32,
    /// Opt in to bounded native disk streaming for long PCM WAV files instead of eager decode.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stream: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_freq() -> f32 {
    440.0
}

fn default_duration() -> f32 {
    0.15
}

fn default_gain() -> f32 {
    0.35
}

/// Deterministic audio trigger emitted during simulation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioEvent {
    pub tick: u64,
    pub clip: String,
    pub volume: f32,
    pub pitch: f32,
    /// Stereo pan in `[-1.0, 1.0]` (`-1.0` = hard left, `0.0` = center, `1.0` = hard right).
    #[serde(default)]
    pub pan: f32,
    /// Optional 3D world position recorded for spatial audio events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    /// Whether this event loops until replaced or stopped.
    #[serde(default)]
    pub looping: bool,
    /// True when this event targets the dedicated music channel (`clip == ""` stops active music).
    #[serde(default)]
    pub is_music: bool,
    /// Seconds to ramp in, or out for an empty music clip. Zero is immediate.
    #[serde(default, skip_serializing_if = "zero_fade")]
    pub fade_secs: f32,
    /// Optional deterministic bus-volume update (`(bus, linear_volume)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus_change: Option<(AudioBus, f32)>,
    /// Optional sub-bus target for sound playback (`None` routes music to `Music`, others to `Sfx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus: Option<AudioBus>,
    /// Optional per-bus filter, aux effect send, or dynamic music transition command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixer_command: Option<AudioMixerCommand>,
}

fn zero_fade(seconds: &f32) -> bool {
    *seconds == 0.0
}

/// Frame-counted linear parameter ramp with seamless interruption continuity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamRamp {
    start: f32,
    target: f32,
    frames: u64,
    elapsed: u64,
}

impl ParamRamp {
    pub fn constant(value: f32) -> Self {
        Self {
            start: value,
            target: value,
            frames: 0,
            elapsed: 0,
        }
    }

    fn frames_for(seconds: f32, rate: u32) -> u64 {
        if seconds.is_finite() && seconds > 0.0 {
            (seconds.min(MAX_AUDIO_RAMP_SECS) * rate as f32)
                .round()
                .max(1.0) as u64
        } else {
            0
        }
    }

    pub fn set_target(&mut self, target: f32, seconds: f32, rate: u32) {
        let cur = self.value();
        let frames = Self::frames_for(seconds, rate);
        self.target = target;
        self.frames = frames;
        self.elapsed = 0;
        self.start = if frames == 0 { target } else { cur };
    }

    pub fn snap(&mut self, value: f32) {
        self.start = value;
        self.target = value;
        self.frames = 0;
        self.elapsed = 0;
    }

    pub fn value(&self) -> f32 {
        if self.elapsed >= self.frames {
            return self.target;
        }
        let t = (self.elapsed as f64 / self.frames as f64) as f32;
        self.start + (self.target - self.start) * t
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn is_settled(&self) -> bool {
        self.elapsed >= self.frames
    }

    #[inline]
    pub fn next_value(&mut self) -> f32 {
        let v = self.value();
        if self.elapsed < self.frames {
            self.elapsed += 1;
        }
        v
    }

    pub fn advance(&mut self, count: u64) {
        if self.elapsed < self.frames {
            self.elapsed = self.elapsed.saturating_add(count).min(self.frames);
        }
    }
}

/// Gain at the next output frame, independent of clip pitch, cursor and loop count.
#[derive(Clone, Copy, Debug)]
pub struct MusicFade {
    from: f32,
    frames: u64,
    elapsed: u64,
    delay_frames: u64,
    stopping: bool,
    curve: MusicFadeCurve,
}

impl MusicFade {
    pub(crate) fn frames(seconds: f32, rate: u32) -> u64 {
        if seconds.is_finite() && seconds > 0.0 {
            (seconds.min(MAX_AUDIO_RAMP_SECS) * rate as f32)
                .round()
                .max(1.0) as u64
        } else {
            0
        }
    }

    pub fn new(seconds: f32, rate: u32) -> Self {
        Self::new_with_options(seconds, rate, MusicFadeCurve::Linear, 0)
    }

    pub fn new_with_options(
        seconds: f32,
        rate: u32,
        curve: MusicFadeCurve,
        delay_frames: u64,
    ) -> Self {
        Self {
            from: 0.0,
            frames: Self::frames(seconds, rate),
            elapsed: 0,
            delay_frames,
            stopping: false,
            curve,
        }
    }

    pub fn stop(&mut self, seconds: f32, rate: u32) {
        self.stop_with_curve(seconds, rate, MusicFadeCurve::Linear);
    }

    pub fn stop_with_curve(&mut self, seconds: f32, rate: u32, curve: MusicFadeCurve) {
        if self.delay_frames > 0 {
            // Voice has not begun playing yet; cancel immediately without a click.
            self.from = 0.0;
            self.frames = 0;
            self.elapsed = 0;
            self.delay_frames = 0;
            self.stopping = true;
            self.curve = curve;
            return;
        }
        self.from = self.gain();
        self.frames = Self::frames(seconds, rate);
        self.elapsed = 0;
        self.stopping = true;
        self.curve = curve;
    }

    pub fn is_delayed(&self) -> bool {
        self.delay_frames > 0
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping
    }

    pub fn finished(&self) -> bool {
        self.stopping && self.delay_frames == 0 && self.elapsed >= self.frames
    }

    pub fn gain(&self) -> f32 {
        if self.delay_frames > 0 {
            return 0.0;
        }
        if self.elapsed >= self.frames {
            return if self.stopping { 0.0 } else { 1.0 };
        }
        let t = (self.elapsed as f64 / self.frames as f64) as f32;
        match (self.stopping, self.curve) {
            (false, MusicFadeCurve::Linear) => t,
            (true, MusicFadeCurve::Linear) => self.from * (1.0 - t),
            (false, MusicFadeCurve::EqualPower) => (t * std::f32::consts::FRAC_PI_2).sin(),
            (true, MusicFadeCurve::EqualPower) => {
                self.from * (t * std::f32::consts::FRAC_PI_2).cos()
            }
        }
    }

    pub fn next_gain(&mut self) -> f32 {
        if self.delay_frames > 0 {
            self.delay_frames -= 1;
            return 0.0;
        }
        let value = self.gain();
        if self.elapsed < self.frames {
            self.elapsed += 1;
        }
        value
    }
}

impl AudioEvent {
    /// Construct a standard non-spatial centered one-shot audio event.
    pub fn one_shot(tick: u64, clip: String, volume: f32, pitch: f32) -> Self {
        Self {
            tick,
            clip,
            volume,
            pitch,
            pan: 0.0,
            position: None,
            looping: false,
            is_music: false,
            fade_secs: 0.0,
            bus_change: None,
            bus: None,
            mixer_command: None,
        }
    }

    /// Construct a non-spatial centered one-shot routed to a specific sub-bus.
    pub fn one_shot_on_bus(
        tick: u64,
        clip: String,
        volume: f32,
        pitch: f32,
        bus: AudioBus,
    ) -> Self {
        let mut ev = Self::one_shot(tick, clip, volume, pitch);
        if bus != AudioBus::Sfx && bus.is_sub_bus() {
            ev.bus = Some(bus);
        }
        ev
    }

    /// Construct a deterministic bus-volume control event (immediate).
    pub fn bus_volume(tick: u64, bus: AudioBus, volume: f32) -> Self {
        Self::bus_volume_ramp(tick, bus, volume, 0.0)
    }

    /// Construct a deterministic bus-volume control event with optional linear ramp.
    pub fn bus_volume_ramp(tick: u64, bus: AudioBus, volume: f32, fade_secs: f32) -> Self {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 2.0)
        } else {
            1.0
        };
        let fade = if is_valid_audio_ramp_secs(fade_secs) {
            fade_secs
        } else {
            0.0
        };
        Self {
            tick,
            clip: String::new(),
            volume: clamped,
            pitch: 1.0,
            pan: 0.0,
            position: None,
            looping: false,
            is_music: false,
            fade_secs: fade,
            bus_change: Some((bus, clamped)),
            bus: None,
            mixer_command: None,
        }
    }

    /// Construct a per-bus filter configuration event.
    pub fn bus_filter(tick: u64, bus: AudioBus, spec: BusFilterSpec) -> Self {
        Self {
            tick,
            clip: String::new(),
            volume: 0.0,
            pitch: 1.0,
            pan: 0.0,
            position: None,
            looping: false,
            is_music: false,
            fade_secs: 0.0,
            bus_change: None,
            bus: None,
            mixer_command: Some(AudioMixerCommand::BusFilter { bus, spec }),
        }
    }

    /// Construct a per-sub-bus aux effect send level event.
    pub fn bus_send(tick: u64, bus: AudioBus, level: f32, fade_secs: f32) -> Self {
        Self {
            tick,
            clip: String::new(),
            volume: 0.0,
            pitch: 1.0,
            pan: 0.0,
            position: None,
            looping: false,
            is_music: false,
            fade_secs: 0.0,
            bus_change: None,
            bus: None,
            mixer_command: Some(AudioMixerCommand::BusSend {
                bus,
                level,
                fade_secs,
            }),
        }
    }

    /// Construct a shared stereo aux effect configuration event.
    pub fn aux_effect(tick: u64, spec: AuxEffectSpec) -> Self {
        Self {
            tick,
            clip: String::new(),
            volume: 0.0,
            pitch: 1.0,
            pan: 0.0,
            position: None,
            looping: false,
            is_music: false,
            fade_secs: 0.0,
            bus_change: None,
            bus: None,
            mixer_command: Some(AudioMixerCommand::AuxEffect { spec }),
        }
    }

    pub fn scene_reset(tick: u64) -> Self {
        Self {
            mixer_command: Some(AudioMixerCommand::SceneReset),
            ..Self::one_shot(tick, String::new(), 0.0, 1.0)
        }
    }

    /// Construct a dynamic music transition event.
    pub fn music_transition(tick: u64, spec: MusicTransitionSpec) -> Self {
        Self {
            tick,
            clip: spec.clip,
            volume: spec.volume,
            pitch: spec.pitch,
            pan: 0.0,
            position: None,
            looping: spec.looping,
            is_music: true,
            fade_secs: spec.fade_secs,
            bus_change: None,
            bus: None,
            mixer_command: Some(AudioMixerCommand::MusicTransition {
                mode: spec.mode,
                curve: spec.curve,
                continuity: spec.continuity,
            }),
        }
    }

    /// Resolve which sub-bus this playback event targets.
    pub fn resolved_sub_bus(&self) -> AudioBus {
        if self.is_music {
            AudioBus::Music
        } else if let Some(bus) = self.bus.filter(|b| b.is_sub_bus()) {
            bus
        } else {
            AudioBus::Sfx
        }
    }

    /// Returns true if this event is a mixer control event (not a clip trigger).
    pub fn is_mixer_control(&self) -> bool {
        self.bus_change.is_some()
            || matches!(
                self.mixer_command,
                Some(
                    AudioMixerCommand::SceneReset
                        | AudioMixerCommand::BusFilter { .. }
                        | AudioMixerCommand::BusSend { .. }
                        | AudioMixerCommand::AuxEffect { .. }
                )
            )
    }
}

/// Extract audio events for a tick window `[start_tick, end_tick]`, preserving settled
/// pre-window mixer configuration (bus volumes, filters, sends, aux effect) at tick 0.
pub fn slice_audio_events_for_window(
    events: &[AudioEvent],
    start_tick: u64,
    end_tick: u64,
) -> Vec<AudioEvent> {
    let mut in_window: Vec<AudioEvent> = events
        .iter()
        .filter(|ev| ev.tick >= start_tick && ev.tick <= end_tick)
        .cloned()
        .map(|mut ev| {
            ev.tick -= start_tick;
            ev
        })
        .collect();
    if in_window.is_empty() || start_tick == 0 {
        return in_window;
    }

    let mut state = AudioMixerState::default();
    let mut touched_vol = [false; AUDIO_BUS_COUNT];
    let mut touched_filter = [false; AUDIO_BUS_COUNT];
    let mut touched_send = [false; AUDIO_SUB_BUS_COUNT];
    let mut touched_aux = false;

    for ev in events.iter().filter(|ev| ev.tick < start_tick) {
        if let Some((bus, vol)) = ev.bus_change
            && state.volumes.set(bus, vol)
        {
            touched_vol[bus.all_index()] = true;
        }
        if let Some(cmd) = &ev.mixer_command {
            match cmd {
                AudioMixerCommand::BusFilter { bus, spec } => {
                    if state.set_filter(*bus, *spec) {
                        touched_filter[bus.all_index()] = true;
                    }
                }
                AudioMixerCommand::BusSend {
                    bus,
                    level,
                    fade_secs,
                } => {
                    if state.set_send(*bus, *level, *fade_secs)
                        && let Some(idx) = bus.sub_bus_index()
                    {
                        touched_send[idx] = true;
                    }
                }
                AudioMixerCommand::AuxEffect { spec } => {
                    if state.set_aux_effect(*spec) {
                        touched_aux = true;
                    }
                }
                AudioMixerCommand::SceneReset => {
                    state = AudioMixerState::default();
                    touched_vol.fill(false);
                    touched_filter.fill(false);
                    touched_send.fill(false);
                    touched_aux = false;
                }
                AudioMixerCommand::MusicTransition { .. } => {}
            }
        }
    }

    let mut prefix = Vec::new();
    for bus in AudioBus::ALL {
        let idx = bus.all_index();
        if touched_vol[idx] {
            prefix.push(AudioEvent::bus_volume(0, bus, state.volumes.get(bus)));
        }
        if touched_filter[idx] {
            prefix.push(AudioEvent::bus_filter(0, bus, state.get_filter(bus)));
        }
    }
    for bus in AudioBus::SUB_BUSES {
        if let Some(idx) = bus.sub_bus_index()
            && touched_send[idx]
        {
            prefix.push(AudioEvent::bus_send(0, bus, state.get_send(bus), 0.0));
        }
    }
    if touched_aux {
        prefix.push(AudioEvent::aux_effect(0, state.get_aux_effect()));
    }
    prefix.append(&mut in_window);
    prefix
}

/// Compute equal-power stereo pan in `[-1.0, 1.0]` and smooth quadratic distance attenuation in `[0.0, 1.0]`
/// for a 3D sound source relative to a camera listener.
pub fn compute_spatial_pan_and_gain(
    source: [f32; 3],
    listener_pos: [f32; 3],
    listener_target: [f32; 3],
    listener_up: [f32; 3],
    max_distance: f32,
) -> (f32, f32) {
    spatial_with_radius(
        source,
        listener_pos,
        listener_target,
        listener_up,
        max_distance,
        0.0,
    )
}

/// Preserve full volume within a source radius. Beyond it use the usual quadratic falloff.
pub fn spatial_with_radius(
    source: [f32; 3],
    listener_pos: [f32; 3],
    listener_target: [f32; 3],
    listener_up: [f32; 3],
    max_distance: f32,
    radius: f32,
) -> (f32, f32) {
    let src = Vec3::from_array(source);
    let pos = Vec3::from_array(listener_pos);
    let target = Vec3::from_array(listener_target);
    let up = Vec3::from_array(listener_up).normalize_or(Vec3::Y);
    let forward = (target - pos).normalize_or(Vec3::NEG_Z);
    let right = forward.cross(up).normalize_or(Vec3::X);

    let to_src = src - pos;
    let dist = to_src.length();
    let range = max_distance.max(0.1);
    let radius = if (0.0..range).contains(&radius) {
        radius
    } else {
        0.0
    };
    let norm = ((dist - radius) / (range - radius)).clamp(0.0, 1.0);
    let attenuation = (1.0 - norm) * (1.0 - norm);
    let pan = if dist > 1e-4 {
        (to_src / dist).dot(right).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (pan, attenuation)
}

/// Equal-power left/right stereo channel gains for pan in `[-1.0, 1.0]`.
pub fn stereo_pan_gains(pan: f32) -> (f32, f32) {
    let clamped = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let angle = (clamped + 1.0) * std::f32::consts::FRAC_PI_4;
    (angle.cos(), angle.sin())
}

/// Decoded mono floating-point audio buffer.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

/// Decode an audio file (PCM RIFF `.wav` or OGG Vorbis `.ogg`) into mono `f32` samples.
pub fn decode_audio_file(path: impl AsRef<Path>) -> Result<DecodedAudio, AudioError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|source| AudioError::Io {
        path: path.display().to_string(),
        source,
    })?;
    decode_audio_bytes(&bytes, &path.display().to_string())
}

/// Decode WAV or OGG Vorbis bytes into mono `f32` samples.
pub fn decode_audio_bytes(bytes: &[u8], label: &str) -> Result<DecodedAudio, AudioError> {
    if bytes.len() >= 4 && &bytes[0..4] == b"OggS" {
        return decode_ogg_bytes(bytes, label);
    }
    decode_wav_bytes(bytes, label)
}

/// Decode an OGG Vorbis stream into mono `f32` samples.
pub fn decode_ogg_bytes(bytes: &[u8], label: &str) -> Result<DecodedAudio, AudioError> {
    let err = |msg: String| AudioError::InvalidOgg {
        path: label.to_string(),
        message: msg,
    };
    let mut reader = lewton::inside_ogg::OggStreamReader::new(Cursor::new(bytes))
        .map_err(|e| err(e.to_string()))?;
    let sample_rate = reader.ident_hdr.audio_sample_rate;
    let channels = reader.ident_hdr.audio_channels as usize;
    if sample_rate == 0 || channels == 0 {
        return Err(err("invalid sample rate or channel count".to_string()));
    }
    let mut mono = Vec::new();
    while let Some(packet) = reader
        .read_dec_packet_itl()
        .map_err(|e| err(e.to_string()))?
    {
        if channels == 1 {
            mono.extend(packet.into_iter().map(|s| s as f32 / i16::MAX as f32));
        } else {
            let inv = 1.0 / (channels as f32 * i16::MAX as f32);
            for frame in packet.chunks_exact(channels) {
                let sum: f32 = frame.iter().map(|&s| s as f32).sum();
                mono.push(sum * inv);
            }
        }
    }
    Ok(DecodedAudio {
        sample_rate,
        samples: mono,
    })
}

/// Decode an uncompressed PCM RIFF WAV file (8-bit unsigned or 16-bit signed, mono or stereo) into mono `f32` samples.
pub fn decode_wav_file(path: impl AsRef<Path>) -> Result<DecodedAudio, AudioError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|source| AudioError::Io {
        path: path.display().to_string(),
        source,
    })?;
    decode_wav_bytes(&bytes, &path.display().to_string())
}

pub fn decode_wav_bytes(bytes: &[u8], label: &str) -> Result<DecodedAudio, AudioError> {
    let err = |msg: &str| AudioError::InvalidWav {
        path: label.to_string(),
        message: msg.to_string(),
    };
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(err("missing RIFF/WAVE header"));
    }
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let riff_end = 8usize.saturating_add(riff_size);
    if riff_end > bytes.len() {
        return Err(err("truncated RIFF payload"));
    }

    let mut pos = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= riff_end {
        let tag = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start
            .checked_add(size)
            .ok_or_else(|| err("chunk size overflow"))?;
        if payload_end > riff_end {
            return Err(err("truncated WAV chunk payload"));
        }
        let payload = &bytes[payload_start..payload_end];

        if tag == b"fmt " {
            if payload.len() < 16 {
                return Err(err("fmt chunk too short"));
            }
            audio_format = u16::from_le_bytes(payload[0..2].try_into().unwrap());
            channels = u16::from_le_bytes(payload[2..4].try_into().unwrap());
            sample_rate = u32::from_le_bytes(payload[4..8].try_into().unwrap());
            bits_per_sample = u16::from_le_bytes(payload[14..16].try_into().unwrap());
        } else if tag == b"data" {
            data_slice = Some(payload);
        }

        // RIFF chunks are word-aligned.
        let padded = size.checked_add(size % 2).unwrap_or(size);
        pos = payload_start.saturating_add(padded);
    }

    if audio_format != 1 {
        return Err(err(
            "only uncompressed PCM (format=1) WAV files are supported",
        ));
    }
    if channels == 0 || channels > 2 || sample_rate == 0 {
        return Err(err("invalid channel count or sample rate"));
    }
    let data = data_slice.ok_or_else(|| err("missing data chunk"))?;

    const INV_I16_MAX: f32 = i16::MAX as f32;
    let mono = match (channels, bits_per_sample) {
        (1, 16) => {
            let (frames, rem) = data.as_chunks::<2>();
            if !rem.is_empty() {
                return Err(err("data chunk length is not aligned to 16-bit PCM frames"));
            }
            let mut mono = Vec::with_capacity(frames.len());
            for frame in frames {
                let s = i16::from_le_bytes(*frame);
                mono.push(s as f32 / INV_I16_MAX);
            }
            mono
        }
        (2, 16) => {
            let (frames, rem) = data.as_chunks::<4>();
            if !rem.is_empty() {
                return Err(err("data chunk length is not aligned to 16-bit PCM frames"));
            }
            let mut mono = Vec::with_capacity(frames.len());
            for frame in frames {
                let s0 = i16::from_le_bytes([frame[0], frame[1]]) as f32 / INV_I16_MAX;
                let s1 = i16::from_le_bytes([frame[2], frame[3]]) as f32 / INV_I16_MAX;
                mono.push((s0 + s1) / 2.0);
            }
            mono
        }
        (1, 8) => {
            let mut mono = Vec::with_capacity(data.len());
            for &b in data {
                mono.push((b as f32 - 128.0) / 128.0);
            }
            mono
        }
        (2, 8) => {
            let (frames, rem) = data.as_chunks::<2>();
            if !rem.is_empty() {
                return Err(err("data chunk length is not aligned to 8-bit PCM frames"));
            }
            let mut mono = Vec::with_capacity(frames.len());
            for frame in frames {
                let s0 = (frame[0] as f32 - 128.0) / 128.0;
                let s1 = (frame[1] as f32 - 128.0) / 128.0;
                mono.push((s0 + s1) / 2.0);
            }
            mono
        }
        _ => return Err(err("only 8-bit and 16-bit PCM WAV files are supported")),
    };

    Ok(DecodedAudio {
        sample_rate,
        samples: mono,
    })
}

/// Mix recorded [`AudioEvent`]s into mono 16-bit PCM samples.
///
/// Decodes WAV assets declared on [`AudioClipDesc::path`] (relative to `asset_root`) when present,
/// otherwise synthesizes declared tones. Unknown clip names are skipped rather than inventing tones.
pub fn mix_events_pcm(
    sample_rate: u32,
    fixed_dt: f32,
    total_ticks: u64,
    clips: &[AudioClipDesc],
    events: &[AudioEvent],
    asset_root: Option<&Path>,
) -> Result<Vec<i16>, AudioError> {
    let clip_map: HashMap<&str, &AudioClipDesc> =
        clips.iter().map(|c| (c.name.as_str(), c)).collect();

    let mut decoded_assets: HashMap<&str, DecodedAudio> = HashMap::new();
    for clip in clips {
        if let Some(rel) = &clip.path {
            let full = match asset_root {
                Some(root) if !Path::new(rel).is_absolute() => root.join(rel),
                _ => Path::new(rel).to_path_buf(),
            };
            let audio = decode_audio_file(&full)?;
            decoded_assets.insert(clip.name.as_str(), audio);
        }
    }

    // Compute exact required mix duration so trailing sounds are never truncated.
    let mut max_end_secs = (total_ticks as f64 * fixed_dt as f64).max(0.1);
    for ev in events {
        let Some(clip) = clip_map.get(ev.clip.as_str()) else {
            continue;
        };
        let pitch = ev.pitch.clamp(0.25, 4.0) as f64;
        let start_sec = ev.tick as f64 * fixed_dt as f64;
        let clip_dur = if let Some(wav) = decoded_assets.get(clip.name.as_str()) {
            (wav.samples.len() as f64 / wav.sample_rate as f64) / pitch
        } else {
            clip.duration_secs.max(0.0) as f64
        };
        max_end_secs = max_end_secs.max(start_sec + clip_dur);
    }

    let total_samples = ((max_end_secs * sample_rate as f64).ceil() as usize).max(1);
    let mut mix = vec![0.0f32; total_samples];

    for ev in events {
        let Some(clip) = clip_map.get(ev.clip.as_str()) else {
            continue;
        };
        let start_sec = ev.tick as f64 * fixed_dt as f64;
        let start_idx = (start_sec * sample_rate as f64) as usize;
        let pitch = ev.pitch.clamp(0.25, 4.0) as f64;
        let amp = (clip.gain * ev.volume.clamp(0.0, 2.0)).clamp(0.0, 1.0);

        if let Some(wav) = decoded_assets.get(clip.name.as_str()) {
            let ratio = (wav.sample_rate as f64 / sample_rate as f64) * pitch;
            let out_len = ((wav.samples.len() as f64) / ratio).ceil() as usize;
            for i in 0..out_len {
                let idx = start_idx + i;
                if idx >= mix.len() {
                    break;
                }
                let src_pos = i as f64 * ratio;
                let s0 = src_pos.floor() as usize;
                let frac = (src_pos - s0 as f64) as f32;
                let a = wav.samples.get(s0).copied().unwrap_or(0.0);
                let b = wav.samples.get(s0 + 1).copied().unwrap_or(a);
                mix[idx] += (a + (b - a) * frac) * amp;
            }
        } else {
            let len_samples = ((clip.duration_secs.max(0.0) as f64) * sample_rate as f64) as usize;
            let actual_freq = clip.frequency_hz as f64 * pitch;
            for i in 0..len_samples {
                let idx = start_idx + i;
                if idx >= mix.len() {
                    break;
                }
                let t = i as f64 / sample_rate as f64;
                let env = 1.0 - (i as f32 / len_samples.max(1) as f32);
                let sample = (std::f64::consts::TAU * actual_freq * t).sin() as f32 * amp * env;
                mix[idx] += sample;
            }
        }
    }

    Ok(mix
        .into_iter()
        .map(|s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterMode {
    Off,
    LowPass,
    HighPass,
    BandPass,
}

#[derive(Debug, Clone)]
struct BusFilterState {
    sample_rate: u32,
    active_mode: FilterMode,
    target_mode: FilterMode,
    log_cutoff: ParamRamp,
    q: ParamRamp,
    mix: ParamRamp,
    ic1eq: [f32; 2],
    ic2eq: [f32; 2],
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
}

impl BusFilterState {
    fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            sample_rate: sample_rate.max(8_000),
            active_mode: FilterMode::Off,
            target_mode: FilterMode::Off,
            log_cutoff: ParamRamp::constant(1_000.0_f32.ln()),
            q: ParamRamp::constant(DEFAULT_FILTER_Q),
            mix: ParamRamp::constant(0.0),
            ic1eq: [0.0; 2],
            ic2eq: [0.0; 2],
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            k: 1.0 / DEFAULT_FILTER_Q,
        };
        s.recompute_coeffs(1_000.0, DEFAULT_FILTER_Q);
        s
    }

    fn reset(&mut self) {
        self.active_mode = FilterMode::Off;
        self.target_mode = FilterMode::Off;
        self.log_cutoff.snap(1_000.0_f32.ln());
        self.q.snap(DEFAULT_FILTER_Q);
        self.mix.snap(0.0);
        self.clear_state();
        self.recompute_coeffs(1_000.0, DEFAULT_FILTER_Q);
    }

    fn clear_state(&mut self) {
        self.ic1eq = [0.0; 2];
        self.ic2eq = [0.0; 2];
    }

    fn has_energy(&self) -> bool {
        self.ic1eq[0].abs() > 1e-12
            || self.ic1eq[1].abs() > 1e-12
            || self.ic2eq[0].abs() > 1e-12
            || self.ic2eq[1].abs() > 1e-12
    }

    #[inline]
    fn recompute_coeffs(&mut self, cutoff_hz: f32, q: f32) {
        let max_cutoff =
            (self.sample_rate as f32 * 0.45).clamp(MIN_FILTER_CUTOFF_HZ, MAX_FILTER_CUTOFF_HZ);
        let fc = cutoff_hz.clamp(MIN_FILTER_CUTOFF_HZ, max_cutoff) as f64;
        let q = q.clamp(MIN_FILTER_Q, MAX_FILTER_Q);
        let g = (std::f64::consts::PI * fc / self.sample_rate as f64).tan() as f32;
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        self.a1 = a1;
        self.a2 = a2;
        self.a3 = a3;
        self.k = k;
    }

    fn apply(&mut self, spec: BusFilterSpec) {
        if !spec.validate() {
            return;
        }
        match spec {
            BusFilterSpec::Off { fade_secs } => {
                self.target_mode = FilterMode::Off;
                if self.active_mode == FilterMode::Off || fade_secs == 0.0 {
                    self.active_mode = FilterMode::Off;
                    self.mix.snap(0.0);
                    self.clear_state();
                } else {
                    self.mix.set_target(0.0, fade_secs, self.sample_rate);
                }
            }
            BusFilterSpec::LowPass {
                cutoff_hz,
                q,
                mix,
                fade_secs,
            }
            | BusFilterSpec::HighPass {
                cutoff_hz,
                q,
                mix,
                fade_secs,
            }
            | BusFilterSpec::BandPass {
                cutoff_hz,
                q,
                mix,
                fade_secs,
            } => {
                let new_mode = match spec {
                    BusFilterSpec::LowPass { .. } => FilterMode::LowPass,
                    BusFilterSpec::HighPass { .. } => FilterMode::HighPass,
                    BusFilterSpec::BandPass { .. } => FilterMode::BandPass,
                    BusFilterSpec::Off { .. } => FilterMode::Off,
                };
                let max_cutoff = (self.sample_rate as f32 * 0.45)
                    .clamp(MIN_FILTER_CUTOFF_HZ, MAX_FILTER_CUTOFF_HZ);
                let clamped_cutoff = cutoff_hz.clamp(MIN_FILTER_CUTOFF_HZ, max_cutoff);
                let target_log = clamped_cutoff.ln();
                self.target_mode = new_mode;
                if self.active_mode == FilterMode::Off {
                    self.clear_state();
                    self.active_mode = new_mode;
                    self.log_cutoff.snap(target_log);
                    self.q.snap(q);
                    self.recompute_coeffs(clamped_cutoff, q);
                    self.mix.set_target(mix, fade_secs, self.sample_rate);
                } else {
                    self.active_mode = new_mode;
                    self.log_cutoff
                        .set_target(target_log, fade_secs, self.sample_rate);
                    self.q.set_target(q, fade_secs, self.sample_rate);
                    self.mix.set_target(mix, fade_secs, self.sample_rate);
                    if self.log_cutoff.is_settled() && self.q.is_settled() {
                        self.recompute_coeffs(self.log_cutoff.value().exp(), self.q.value());
                    }
                }
            }
        }
    }

    #[inline]
    fn step_channel(&mut self, ch: usize, v0: f32) -> f32 {
        let v3 = v0 - self.ic2eq[ch];
        let v1 = self.a1 * self.ic1eq[ch] + self.a2 * v3;
        let v2 = self.ic2eq[ch] + self.a2 * self.ic1eq[ch] + self.a3 * v3;
        self.ic1eq[ch] = flush_denormal(2.0 * v1 - self.ic1eq[ch]);
        self.ic2eq[ch] = flush_denormal(2.0 * v2 - self.ic2eq[ch]);
        match self.active_mode {
            FilterMode::LowPass => v2,
            FilterMode::HighPass => v0 - self.k * v1 - v2,
            FilterMode::BandPass => self.k * v1,
            FilterMode::Off => v0,
        }
    }

    fn process_chunk(&mut self, buf: &mut [f32], frames: usize, has_input: bool) -> bool {
        if self.active_mode == FilterMode::Off {
            return has_input;
        }
        if !has_input && !self.has_energy() {
            let need_coeff = !self.log_cutoff.is_settled() || !self.q.is_settled();
            self.log_cutoff.advance(frames as u64);
            self.q.advance(frames as u64);
            self.mix.advance(frames as u64);
            if need_coeff {
                self.recompute_coeffs(self.log_cutoff.value().exp(), self.q.value());
            }
            if self.target_mode == FilterMode::Off && self.mix.is_settled() {
                self.active_mode = FilterMode::Off;
                self.clear_state();
            }
            return false;
        }

        let settled = self.log_cutoff.is_settled() && self.q.is_settled() && self.mix.is_settled();
        if settled {
            let mix = self.mix.value();
            if mix <= 0.0 {
                if self.target_mode == FilterMode::Off {
                    self.active_mode = FilterMode::Off;
                    self.clear_state();
                }
                return has_input;
            }
            let dry_gain = 1.0 - mix;
            for f in 0..frames {
                let dl = buf[f * 2];
                let dr = buf[f * 2 + 1];
                let wl = self.step_channel(0, dl);
                let wr = self.step_channel(1, dr);
                buf[f * 2] = dl * dry_gain + wl * mix;
                buf[f * 2 + 1] = dr * dry_gain + wr * mix;
            }
        } else {
            for f in 0..frames {
                let moving = !self.log_cutoff.is_settled() || !self.q.is_settled();
                let log_c = self.log_cutoff.next_value();
                let q_val = self.q.next_value();
                if moving {
                    self.recompute_coeffs(log_c.exp(), q_val);
                }
                let mix = self.mix.next_value();
                let dry_gain = 1.0 - mix;
                let dl = buf[f * 2];
                let dr = buf[f * 2 + 1];
                let wl = self.step_channel(0, dl);
                let wr = self.step_channel(1, dr);
                buf[f * 2] = dl * dry_gain + wl * mix;
                buf[f * 2 + 1] = dr * dry_gain + wr * mix;
            }
        }

        if self.target_mode == FilterMode::Off && self.mix.is_settled() {
            self.active_mode = FilterMode::Off;
            self.clear_state();
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuxActiveMode {
    Off,
    Delay,
    Room,
}

#[inline]
fn damping_coeff(damping_hz: f32, sample_rate: u32) -> f32 {
    let hz = damping_hz.clamp(
        MIN_AUX_DAMPING_HZ,
        (sample_rate as f32 * 0.49).max(MIN_AUX_DAMPING_HZ),
    );
    ((-std::f64::consts::TAU * hz as f64) / sample_rate as f64).exp() as f32
}

/// Bounded, zero-callback-allocation stereo aux processor supporting damped stereo delay
/// and 4-line Hadamard FDN room reverb using one pre-allocated stereo ring buffer.
#[derive(Debug, Clone)]
struct AuxEffectProcessor {
    sample_rate: u32,
    buf_len: usize,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    active_mode: AuxActiveMode,
    target_mode: AuxActiveMode,
    return_ramp: ParamRamp,
    delay_frames: usize,
    feedback: f32,
    damping: f32,
    cross_feed: f32,
    write_idx: usize,
    room_write_idx: usize,
    room_taps: [usize; 4],
    damp: [f32; 4],
    active_tail: bool,
    quiet_frames: usize,
}

impl AuxEffectProcessor {
    fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(8_000);
        let buf_len = (rate as usize).clamp(8_000, MAX_AUX_BUFFER_FRAMES);
        let default_delay = ((0.25 * rate as f32).round() as usize).clamp(1, buf_len - 1);
        let half = buf_len / 2;
        let mut s = Self {
            sample_rate: rate,
            buf_len,
            buf_l: vec![0.0; buf_len],
            buf_r: vec![0.0; buf_len],
            active_mode: AuxActiveMode::Off,
            target_mode: AuxActiveMode::Off,
            return_ramp: ParamRamp::constant(0.0),
            delay_frames: default_delay,
            feedback: 0.35,
            damping: damping_coeff(6_000.0, rate),
            cross_feed: 0.25,
            write_idx: 0,
            room_write_idx: 0,
            room_taps: [1; 4],
            damp: [0.0; 4],
            active_tail: false,
            quiet_frames: 0,
        };
        s.set_room_taps(1.0, half);
        s
    }

    fn set_room_taps(&mut self, room_size: f32, half: usize) {
        const BASE_TAPS_SECS: [f32; 4] = [0.0297, 0.0371, 0.0411, 0.0437];
        let max_tap = half.saturating_sub(1).max(1);
        for (k, &base) in BASE_TAPS_SECS.iter().enumerate() {
            self.room_taps[k] =
                ((base * room_size * self.sample_rate as f32).round() as usize).clamp(1, max_tap);
        }
    }

    fn clear_buffers(&mut self) {
        if self.active_tail || self.damp.iter().any(|&v| v != 0.0) {
            self.buf_l.fill(0.0);
            self.buf_r.fill(0.0);
            self.damp = [0.0; 4];
        }
        self.write_idx = 0;
        self.room_write_idx = 0;
        self.active_tail = false;
        self.quiet_frames = 0;
    }

    fn reset(&mut self) {
        self.clear_buffers();
        self.active_mode = AuxActiveMode::Off;
        self.target_mode = AuxActiveMode::Off;
        self.return_ramp.snap(0.0);
    }

    fn is_active(&self) -> bool {
        self.active_mode != AuxActiveMode::Off
    }

    fn apply(&mut self, spec: AuxEffectSpec) {
        if !spec.validate() {
            return;
        }
        match spec {
            AuxEffectSpec::Off { fade_secs } => {
                self.target_mode = AuxActiveMode::Off;
                if self.active_mode == AuxActiveMode::Off || fade_secs == 0.0 {
                    self.clear_buffers();
                    self.active_mode = AuxActiveMode::Off;
                    self.return_ramp.snap(0.0);
                } else {
                    self.return_ramp
                        .set_target(0.0, fade_secs, self.sample_rate);
                }
            }
            AuxEffectSpec::Delay {
                delay_secs,
                feedback,
                damping_hz,
                cross_feed,
                return_gain,
                fade_secs,
            } => {
                if self.active_mode != AuxActiveMode::Delay {
                    self.clear_buffers();
                    self.active_mode = AuxActiveMode::Delay;
                    self.return_ramp.snap(0.0);
                }
                self.target_mode = AuxActiveMode::Delay;
                self.delay_frames = ((delay_secs * self.sample_rate as f32).round() as usize)
                    .clamp(1, self.buf_len - 1);
                self.feedback = feedback;
                self.damping = damping_coeff(damping_hz, self.sample_rate);
                self.cross_feed = cross_feed;
                self.return_ramp
                    .set_target(return_gain, fade_secs, self.sample_rate);
            }
            AuxEffectSpec::Room {
                room_size,
                feedback,
                damping_hz,
                return_gain,
                fade_secs,
            } => {
                if self.active_mode != AuxActiveMode::Room {
                    self.clear_buffers();
                    self.active_mode = AuxActiveMode::Room;
                    self.return_ramp.snap(0.0);
                }
                self.target_mode = AuxActiveMode::Room;
                let half = self.buf_len / 2;
                self.set_room_taps(room_size, half);
                self.feedback = feedback;
                self.damping = damping_coeff(damping_hz, self.sample_rate);
                self.return_ramp
                    .set_target(return_gain, fade_secs, self.sample_rate);
            }
        }
    }

    fn process_add_chunk(
        &mut self,
        send_in: &[f32],
        master_out: &mut [f32],
        frames: usize,
        has_input: bool,
    ) -> bool {
        if self.active_mode == AuxActiveMode::Off {
            return false;
        }
        if !has_input && !self.active_tail {
            self.return_ramp.advance(frames as u64);
            if self.target_mode == AuxActiveMode::Off && self.return_ramp.is_settled() {
                self.clear_buffers();
                self.active_mode = AuxActiveMode::Off;
            }
            return false;
        }
        if has_input {
            self.active_tail = true;
        }

        match self.active_mode {
            AuxActiveMode::Off => return false,
            AuxActiveMode::Delay => {
                let len = self.buf_len;
                let delay = self.delay_frames;
                let fb = self.feedback;
                let damp_c = self.damping;
                let cf = self.cross_feed;
                let inv_cf = 1.0 - cf;
                for f in 0..frames {
                    let in_l = if has_input { send_in[f * 2] } else { 0.0 };
                    let in_r = if has_input { send_in[f * 2 + 1] } else { 0.0 };
                    let w = self.write_idx;
                    let r = if w >= delay {
                        w - delay
                    } else {
                        w + len - delay
                    };
                    let dl = self.buf_l[r];
                    let dr = self.buf_r[r];
                    self.damp[0] = flush_denormal(dl + damp_c * (self.damp[0] - dl));
                    self.damp[1] = flush_denormal(dr + damp_c * (self.damp[1] - dr));
                    let fb_l = inv_cf * self.damp[0] + cf * self.damp[1];
                    let fb_r = inv_cf * self.damp[1] + cf * self.damp[0];
                    self.buf_l[w] = flush_denormal(in_l + fb_l * fb);
                    self.buf_r[w] = flush_denormal(in_r + fb_r * fb);
                    self.write_idx = if w + 1 < len { w + 1 } else { 0 };
                    let ret = self.return_ramp.next_value();
                    master_out[f * 2] += dl * ret;
                    master_out[f * 2 + 1] += dr * ret;
                    if in_l.abs() + in_r.abs() + dl.abs() + dr.abs() > 1e-7 {
                        self.quiet_frames = 0;
                    } else {
                        self.quiet_frames = self.quiet_frames.saturating_add(1);
                    }
                }
                if self.quiet_frames > delay + 16 {
                    self.clear_buffers();
                }
            }
            AuxActiveMode::Room => {
                let half = self.buf_len / 2;
                let taps = self.room_taps;
                let fb = self.feedback;
                let damp_c = self.damping;
                for f in 0..frames {
                    let in_l = if has_input { send_in[f * 2] } else { 0.0 };
                    let in_r = if has_input { send_in[f * 2 + 1] } else { 0.0 };
                    let w = self.room_write_idx;
                    let r0 = if w >= taps[0] {
                        w - taps[0]
                    } else {
                        w + half - taps[0]
                    };
                    let r1 = if w >= taps[1] {
                        w - taps[1]
                    } else {
                        w + half - taps[1]
                    };
                    let r2 = if w >= taps[2] {
                        w - taps[2]
                    } else {
                        w + half - taps[2]
                    };
                    let r3 = if w >= taps[3] {
                        w - taps[3]
                    } else {
                        w + half - taps[3]
                    };
                    let d0 = self.buf_l[r0];
                    let d1 = self.buf_l[half + r1];
                    let d2 = self.buf_r[r2];
                    let d3 = self.buf_r[half + r3];

                    self.damp[0] = flush_denormal(d0 + damp_c * (self.damp[0] - d0));
                    self.damp[1] = flush_denormal(d1 + damp_c * (self.damp[1] - d1));
                    self.damp[2] = flush_denormal(d2 + damp_c * (self.damp[2] - d2));
                    self.damp[3] = flush_denormal(d3 + damp_c * (self.damp[3] - d3));

                    let a = self.damp[0] + self.damp[1];
                    let b = self.damp[0] - self.damp[1];
                    let c = self.damp[2] + self.damp[3];
                    let d = self.damp[2] - self.damp[3];
                    let fb0 = 0.5 * (a + c) * fb;
                    let fb1 = 0.5 * (b + d) * fb;
                    let fb2 = 0.5 * (a - c) * fb;
                    let fb3 = 0.5 * (b - d) * fb;

                    let mono_in = 0.5 * (in_l + in_r);
                    let side_in = 0.5 * (in_l - in_r);
                    self.buf_l[w] = flush_denormal(in_l * 0.5 + fb0);
                    self.buf_l[half + w] = flush_denormal(in_r * 0.5 + fb1);
                    self.buf_r[w] = flush_denormal(mono_in * 0.5 + side_in * 0.25 + fb2);
                    self.buf_r[half + w] = flush_denormal(mono_in * 0.5 - side_in * 0.25 + fb3);
                    self.room_write_idx = if w + 1 < half { w + 1 } else { 0 };

                    let wet_l = 0.5 * (d0 + d2);
                    let wet_r = 0.5 * (d1 + d3);
                    let ret = self.return_ramp.next_value();
                    master_out[f * 2] += wet_l * ret;
                    master_out[f * 2 + 1] += wet_r * ret;

                    if in_l.abs() + in_r.abs() + wet_l.abs() + wet_r.abs() > 1e-7 {
                        self.quiet_frames = 0;
                    } else {
                        self.quiet_frames = self.quiet_frames.saturating_add(1);
                    }
                }
                if self.quiet_frames > taps[3] * 2 + 16 {
                    self.clear_buffers();
                }
            }
        }

        if self.target_mode == AuxActiveMode::Off && self.return_ramp.is_settled() {
            self.clear_buffers();
            self.active_mode = AuxActiveMode::Off;
        }
        true
    }
}

/// Pre-loaded clip source stored in [`SoftwareMixer`].
#[derive(Debug, Clone)]
pub enum MixerClipData {
    Pcm {
        samples: Arc<Vec<f32>>,
        sample_rate: u32,
    },
    Synth {
        frequency_hz: f32,
        duration_secs: f32,
        gain: f32,
    },
    Stream {
        clip_index: usize,
        sample_rate: u32,
        total_frames: u64,
    },
}

#[derive(Debug, Clone)]
struct MixerVoice {
    clip: MixerClipData,
    start_pos: f64,
    rendered_frames: u64,
    step: f64,
    pitch: f64,
    gain_l: f32,
    gain_r: f32,
    looping: bool,
    is_music: bool,
    sub_bus: usize,
    fade: MusicFade,
    stream_state: Option<stream::StreamVoiceState>,
}

impl MixerVoice {
    #[inline]
    fn current_pos(&self) -> f64 {
        self.start_pos + self.rendered_frames as f64 * self.step
    }

    fn playback_time_secs(&self, mixer_sample_rate: u32) -> f64 {
        let pos = self.current_pos();
        match &self.clip {
            MixerClipData::Pcm {
                samples,
                sample_rate,
            } => {
                let p = if self.looping && !samples.is_empty() {
                    pos.rem_euclid(samples.len() as f64)
                } else {
                    pos
                };
                p / (*sample_rate).max(1) as f64
            }
            MixerClipData::Synth { .. } => pos / mixer_sample_rate.max(1) as f64,
            MixerClipData::Stream {
                sample_rate,
                total_frames,
                ..
            } => {
                let p = if self.looping && *total_frames > 0 {
                    pos.rem_euclid(*total_frames as f64)
                } else {
                    pos
                };
                p / (*sample_rate).max(1) as f64
            }
        }
    }
}

/// Pre-decoded / header-inspected audio clip table ready to swap into [`SoftwareMixer`]
/// without holding a real-time audio mutex across disk I/O, decoding, or thread startup.
#[derive(Debug)]
pub struct PreparedAudioClips {
    clips: HashMap<String, MixerClipData>,
    stream_metas: Arc<[stream::StreamClipMeta]>,
    stream_config: Option<StreamAudioConfig>,
    prepared_worker: Option<stream::PreparedStreamWorker>,
}

/// Deferred cleanup returned by [`SoftwareMixer::swap_prepared_clips`] so callers can drop
/// old PCM buffers, join retired streaming workers, and await file-handle closes off-lock.
#[derive(Debug)]
pub struct ClipSwapCleanup {
    _old_clips: HashMap<String, MixerClipData>,
    stream_cleanup: stream::StreamReplaceCleanup,
}

impl ClipSwapCleanup {
    /// Complete all deferred cleanup (worker shutdown/join, cancel ack wait, buffer drops).
    pub fn finish(&mut self) {
        self.stream_cleanup.finish();
        self._old_clips.clear();
    }
}

/// Shared pure-Rust polyphonic bus mixer with per-bus filtering, smooth parameter ramps,
/// bounded aux effect sends, and dynamic music transitions.
///
/// Used directly by both live playback (`kardyn-audio`) and offline stereo export
/// (`mix_events_stereo_pcm`) for deterministic live/offline parity and zero callback allocation.
#[derive(Debug)]
pub struct SoftwareMixer {
    sample_rate: u32,
    max_voices: usize,
    output_scale: f32,
    soft_limit: bool,
    clips: HashMap<String, MixerClipData>,
    voices: Vec<MixerVoice>,
    bus_volumes: AudioBusVolumes,
    bus_vol_ramps: [ParamRamp; AUDIO_BUS_COUNT],
    bus_filters: [BusFilterState; AUDIO_BUS_COUNT],
    bus_send_ramps: [ParamRamp; AUDIO_SUB_BUS_COUNT],
    aux_effect: AuxEffectProcessor,
    stream_engine: Option<stream::StreamEngine>,
}

impl SoftwareMixer {
    pub fn new(sample_rate: u32, output_scale: f32, soft_limit: bool) -> Self {
        let rate = sample_rate.max(8_000);
        Self {
            sample_rate: rate,
            max_voices: DEFAULT_MAX_VOICES,
            output_scale,
            soft_limit,
            clips: HashMap::new(),
            voices: Vec::with_capacity(DEFAULT_MAX_VOICES),
            bus_volumes: AudioBusVolumes::default(),
            bus_vol_ramps: [ParamRamp::constant(1.0); AUDIO_BUS_COUNT],
            bus_filters: std::array::from_fn(|_| BusFilterState::new(rate)),
            bus_send_ramps: [ParamRamp::constant(0.0); AUDIO_SUB_BUS_COUNT],
            aux_effect: AuxEffectProcessor::new(rate),
            stream_engine: None,
        }
    }

    /// Create a live mixer capable of native opt-in disk streaming for `stream = true` WAV clips.
    pub fn new_streaming(
        sample_rate: u32,
        output_scale: f32,
        soft_limit: bool,
        config: StreamAudioConfig,
    ) -> Self {
        let mut mixer = Self::new(sample_rate, output_scale, soft_limit);
        mixer.stream_engine = Some(stream::StreamEngine::new(config));
        mixer
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.len()
    }

    pub fn loaded_clip_count(&self) -> usize {
        self.clips.len()
    }

    /// Diagnostics snapshot for bounded disk audio streaming.
    pub fn stream_stats(&self) -> StreamAudioStats {
        let active_streams = self
            .voices
            .iter()
            .filter(|v| v.stream_state.is_some())
            .count();
        self.stream_engine
            .as_ref()
            .map(|engine| engine.stats(active_streams))
            .unwrap_or_default()
    }

    /// Wait off the audio callback thread until currently active streamed voices fill their
    /// ring buffers or reach EOF/error. Returns `true` when ready before `timeout`.
    pub fn wait_for_stream_prefill(&self, timeout: Duration) -> bool {
        let Some(engine) = self.stream_engine.as_ref() else {
            return true;
        };
        let mut slots = [(0usize, 0u64); stream::MAX_CONFIGURED_ACTIVE_STREAMS];
        let mut count = 0usize;
        for voice in &self.voices {
            if let Some(sv) = voice.stream_state
                && count < slots.len()
            {
                slots[count] = (sv.slot_index, sv.generation);
                count += 1;
            }
        }
        engine.wait_for_prefill(&slots[..count], timeout)
    }

    pub fn clear_voices(&mut self) {
        if let Some(engine) = self.stream_engine.as_mut() {
            engine.cancel_all_slots();
        }
        self.voices.clear();
    }

    pub fn reset_effects(&mut self) {
        self.bus_volumes = AudioBusVolumes::default();
        self.bus_vol_ramps = [ParamRamp::constant(1.0); AUDIO_BUS_COUNT];
        for filter in &mut self.bus_filters {
            filter.reset();
        }
        self.bus_send_ramps = [ParamRamp::constant(0.0); AUDIO_SUB_BUS_COUNT];
        self.aux_effect.reset();
    }

    pub fn reset_all(&mut self) {
        self.clear_voices();
        self.reset_effects();
    }

    pub fn set_bus_volume(&mut self, bus: AudioBus, volume: f32) -> bool {
        self.set_bus_volume_ramp(bus, volume, 0.0)
    }

    pub fn set_bus_volume_ramp(&mut self, bus: AudioBus, volume: f32, fade_secs: f32) -> bool {
        if !volume.is_finite() || !is_valid_audio_ramp_secs(fade_secs) {
            return false;
        }
        if !self.bus_volumes.set(bus, volume) {
            return false;
        }
        let target = self.bus_volumes.get(bus);
        self.bus_vol_ramps[bus.all_index()].set_target(target, fade_secs, self.sample_rate);
        true
    }

    pub fn bus_volume(&self, bus: AudioBus) -> f32 {
        self.bus_volumes.get(bus)
    }

    pub fn set_bus_filter(&mut self, bus: AudioBus, spec: BusFilterSpec) -> bool {
        if !spec.validate() {
            return false;
        }
        self.bus_filters[bus.all_index()].apply(spec);
        true
    }

    pub fn set_bus_send(&mut self, bus: AudioBus, level: f32, fade_secs: f32) -> bool {
        let Some(idx) = bus.sub_bus_index() else {
            return false;
        };
        if !level.is_finite()
            || !(0.0..=1.0).contains(&level)
            || !is_valid_audio_ramp_secs(fade_secs)
        {
            return false;
        }
        self.bus_send_ramps[idx].set_target(level, fade_secs, self.sample_rate);
        true
    }

    pub fn bus_send(&self, bus: AudioBus) -> f32 {
        bus.sub_bus_index()
            .map(|idx| self.bus_send_ramps[idx].target())
            .unwrap_or(0.0)
    }

    pub fn set_aux_effect(&mut self, spec: AuxEffectSpec) -> bool {
        if !spec.validate() {
            return false;
        }
        self.aux_effect.apply(spec);
        true
    }

    /// Insert a raw mono PCM buffer at `sample_rate` directly into the clip table.
    pub fn insert_pcm_clip(
        &mut self,
        name: impl Into<String>,
        samples: Arc<Vec<f32>>,
        sample_rate: u32,
    ) {
        self.clips.insert(
            name.into(),
            MixerClipData::Pcm {
                samples,
                sample_rate: sample_rate.max(1),
            },
        );
    }

    fn remove_voice(&mut self, index: usize) {
        let removed = self.voices.remove(index);
        if let Some(sv) = removed.stream_state
            && let Some(engine) = self.stream_engine.as_mut()
        {
            engine.cancel_slot(sv.slot_index);
        }
    }

    fn retain_voices(&mut self, mut keep: impl FnMut(&mut MixerVoice) -> bool) {
        let mut idx = 0;
        while idx < self.voices.len() {
            if keep(&mut self.voices[idx]) {
                idx += 1;
            } else {
                self.remove_voice(idx);
            }
        }
    }

    fn allocate_stream_slot(&mut self) -> Option<usize> {
        let engine = self.stream_engine.as_ref()?;
        let max_slots = engine.max_active_streams();
        if max_slots == 0 || !engine.has_active_pool() {
            return None;
        }
        for slot_idx in 0..max_slots {
            let in_use = self
                .voices
                .iter()
                .any(|v| v.stream_state.is_some_and(|sv| sv.slot_index == slot_idx));
            if !in_use {
                return Some(slot_idx);
            }
        }
        let victim_idx = self
            .voices
            .iter()
            .enumerate()
            .filter(|(_, v)| v.stream_state.is_some())
            .min_by(|(idx_a, a), (idx_b, b)| {
                let rank = |v: &MixerVoice| -> u8 {
                    if v.is_music && v.fade.is_stopping() {
                        0
                    } else if !v.is_music {
                        1
                    } else {
                        2
                    }
                };
                rank(a)
                    .cmp(&rank(b))
                    .then_with(|| a.fade.gain().total_cmp(&b.fade.gain()))
                    .then_with(|| idx_a.cmp(idx_b))
            })
            .map(|(idx, _)| idx)?;
        let victim = self.voices.remove(victim_idx);
        victim.stream_state.map(|sv| sv.slot_index)
    }

    pub fn stream_config(&self) -> Option<StreamAudioConfig> {
        self.stream_engine.as_ref().map(|engine| engine.config())
    }

    pub fn has_active_stream_pool(&self) -> bool {
        self.stream_engine
            .as_ref()
            .is_some_and(|engine| engine.has_active_pool())
    }

    /// Decode eager clips and inspect/prime streaming WAV clips without holding a mixer lock.
    ///
    /// When `preallocate_worker` is true and `clips` contains at least one `stream = true` entry,
    /// the bounded streaming ring pool and background worker thread are also allocated off-lock.
    pub fn prepare_clips(
        clips: &[AudioClipDesc],
        asset_root: Option<&Path>,
        stream_config: Option<StreamAudioConfig>,
        preallocate_worker: bool,
    ) -> Result<PreparedAudioClips, AudioError> {
        let streaming_enabled = stream_config.is_some();
        let sanitized_cfg = stream_config.map(StreamAudioConfig::sanitized);
        let prime_frames = sanitized_cfg.map(|cfg| cfg.prime_frames).unwrap_or(0);
        let mut loaded = HashMap::with_capacity(clips.len());
        let mut stream_metas = Vec::new();
        for clip in clips {
            let data = if clip.stream {
                let Some(rel) = clip.path.as_deref().filter(|p| !p.trim().is_empty()) else {
                    return Err(AudioError::UnsupportedStream {
                        path: clip.name.clone(),
                        message: "streaming clips require a non-empty WAV file path".to_string(),
                    });
                };
                let full = match asset_root {
                    Some(root) if !Path::new(rel).is_absolute() => root.join(rel),
                    _ => Path::new(rel).to_path_buf(),
                };
                if streaming_enabled {
                    let meta = stream::load_wav_stream_clip(&full, clip.gain, prime_frames)?;
                    let clip_index = stream_metas.len();
                    let sample_rate = meta.header.sample_rate.max(1);
                    let total_frames = meta.header.total_frames;
                    stream_metas.push(meta);
                    MixerClipData::Stream {
                        clip_index,
                        sample_rate,
                        total_frames,
                    }
                } else {
                    let mut decoded = decode_audio_file(&full)?;
                    let gain = clip.gain.clamp(0.0, 4.0);
                    if gain != 1.0 {
                        for s in &mut decoded.samples {
                            *s *= gain;
                        }
                    }
                    MixerClipData::Pcm {
                        samples: Arc::new(decoded.samples),
                        sample_rate: decoded.sample_rate.max(1),
                    }
                }
            } else if let Some(rel) = &clip.path {
                let full = match asset_root {
                    Some(root) if !Path::new(rel).is_absolute() => root.join(rel),
                    _ => Path::new(rel).to_path_buf(),
                };
                let mut decoded = decode_audio_file(&full)?;
                let gain = clip.gain.clamp(0.0, 4.0);
                if gain != 1.0 {
                    for s in &mut decoded.samples {
                        *s *= gain;
                    }
                }
                MixerClipData::Pcm {
                    samples: Arc::new(decoded.samples),
                    sample_rate: decoded.sample_rate.max(1),
                }
            } else {
                MixerClipData::Synth {
                    frequency_hz: clip.frequency_hz.max(1.0),
                    duration_secs: clip.duration_secs.max(0.01),
                    gain: clip.gain.clamp(0.0, 4.0),
                }
            };
            loaded.insert(clip.name.clone(), data);
        }

        let arc_metas: Arc<[stream::StreamClipMeta]> = Arc::from(stream_metas);
        let prepared_worker = if let Some(cfg) = sanitized_cfg
            && !arc_metas.is_empty()
            && preallocate_worker
        {
            Some(stream::StreamEngine::prepare_worker(cfg, &arc_metas)?)
        } else {
            None
        };

        Ok(PreparedAudioClips {
            clips: loaded,
            stream_metas: arc_metas,
            stream_config: sanitized_cfg,
            prepared_worker,
        })
    }

    /// Install a [`PreparedAudioClips`] table into the mixer without performing disk I/O,
    /// decoding, worker joins, cancel-ack waits, or large buffer drops under a mixer lock.
    ///
    /// Rejects incompatible stream configurations before mutating any mixer state.
    /// Call [`ClipSwapCleanup::finish`] (or drop the returned token) after releasing any
    /// real-time audio mutex.
    pub fn swap_prepared_clips(
        &mut self,
        mut prepared: PreparedAudioClips,
        reset_effects: bool,
    ) -> Result<ClipSwapCleanup, AudioError> {
        if !prepared.stream_metas.is_empty() || prepared.prepared_worker.is_some() {
            let err_path = || {
                prepared
                    .stream_metas
                    .first()
                    .map(|m| m.path.display().to_string())
                    .unwrap_or_else(|| "kardyn-audio-stream".to_string())
            };
            let Some(target_cfg) = self.stream_config() else {
                return Err(AudioError::UnsupportedStream {
                    path: err_path(),
                    message: "cannot install streamed clips into a non-streaming mixer".to_string(),
                });
            };
            if prepared.stream_config != Some(target_cfg) {
                return Err(AudioError::UnsupportedStream {
                    path: err_path(),
                    message: "prepared stream config does not match target mixer stream config"
                        .to_string(),
                });
            }
        }
        let stream_cleanup = if let Some(engine) = self.stream_engine.as_mut() {
            engine.begin_replace_clips(prepared.stream_metas, prepared.prepared_worker.take())?
        } else {
            stream::StreamReplaceCleanup::none()
        };
        if reset_effects {
            self.reset_effects();
        }
        let old_clips = std::mem::replace(&mut self.clips, prepared.clips);
        self.voices.clear();
        Ok(ClipSwapCleanup {
            _old_clips: old_clips,
            stream_cleanup,
        })
    }

    /// Decode and load all declared scene audio clips.
    ///
    /// When constructed with [`SoftwareMixer::new_streaming`], clips with `stream = true`
    /// inspect only their WAV header and small priming prefix instead of decoding the full file.
    /// Replaces previously loaded clips and clears active voices.
    pub fn load_clips(
        &mut self,
        clips: &[AudioClipDesc],
        asset_root: Option<&Path>,
    ) -> Result<(), AudioError> {
        let stream_config = self.stream_config();
        let preallocate_worker = self
            .stream_engine
            .as_ref()
            .is_some_and(|engine| !engine.has_active_pool());
        let prepared = Self::prepare_clips(clips, asset_root, stream_config, preallocate_worker)?;
        let mut cleanup = self.swap_prepared_clips(prepared, false)?;
        cleanup.finish();
        Ok(())
    }

    pub fn stop_all_music_immediate(&mut self) {
        self.retain_voices(|v| !v.is_music);
    }

    /// Trigger an [`AudioEvent`] (clip playback, music transition, bus ramp, filter, or aux send).
    pub fn trigger(&mut self, event: &AudioEvent) {
        if let Some((bus, volume)) = event.bus_change {
            let fade = if is_valid_audio_ramp_secs(event.fade_secs) {
                event.fade_secs
            } else {
                0.0
            };
            let _ = self.set_bus_volume_ramp(bus, volume, fade);
            return;
        }

        let mut music_transition: Option<(MusicTransitionMode, MusicFadeCurve, MusicContinuity)> =
            None;
        if let Some(cmd) = &event.mixer_command {
            match cmd {
                AudioMixerCommand::BusFilter { bus, spec } => {
                    let _ = self.set_bus_filter(*bus, *spec);
                    return;
                }
                AudioMixerCommand::BusSend {
                    bus,
                    level,
                    fade_secs,
                } => {
                    let _ = self.set_bus_send(*bus, *level, *fade_secs);
                    return;
                }
                AudioMixerCommand::AuxEffect { spec } => {
                    let _ = self.set_aux_effect(*spec);
                    return;
                }
                AudioMixerCommand::SceneReset => {
                    self.reset_all();
                    return;
                }
                AudioMixerCommand::MusicTransition {
                    mode,
                    curve,
                    continuity,
                } => {
                    music_transition = Some((*mode, *curve, *continuity));
                }
            }
        }

        if event.is_music && event.clip.is_empty() && music_transition.is_none() {
            let rate = self.sample_rate;
            self.retain_voices(|v| {
                if !v.is_music {
                    return true;
                }
                v.fade.stop(event.fade_secs, rate);
                !v.fade.finished()
            });
            return;
        }

        let Some(clip_data) = self.clips.get(&event.clip).cloned() else {
            if event.is_music && music_transition.is_none() {
                self.retain_voices(|v| !v.is_music);
            }
            return;
        };
        match &clip_data {
            MixerClipData::Pcm { samples, .. } if samples.is_empty() => return,
            MixerClipData::Stream { total_frames, .. } if *total_frames == 0 => return,
            _ => {}
        }
        if !event.volume.is_finite() || event.volume <= 0.0 {
            // Legacy playMusic replaces the current track even when the new one is silent.
            if event.volume == 0.0 && event.is_music && music_transition.is_none() {
                self.stop_all_music_immediate();
            }
            return;
        }

        let gain = event.volume.clamp(0.0, 2.0);
        let (pl, pr) = stereo_pan_gains(event.pan);
        let pitch = if event.pitch.is_finite() && event.pitch > 0.0 {
            event.pitch.clamp(0.125, 8.0) as f64
        } else {
            1.0
        };

        let mut fade = MusicFade::new(event.fade_secs, self.sample_rate);
        let mut initial_pos = 0.0_f64;

        if event.is_music {
            let (mode, curve, continuity) = music_transition.unwrap_or((
                MusicTransitionMode::Replace,
                MusicFadeCurve::Linear,
                MusicContinuity::Restart,
            ));

            let sync_secs = if continuity == MusicContinuity::SyncTime {
                let primary = self
                    .voices
                    .iter()
                    .filter(|v| v.is_music && !v.fade.is_delayed() && !v.fade.is_stopping())
                    .max_by(|a, b| a.fade.gain().total_cmp(&b.fade.gain()))
                    .or_else(|| {
                        self.voices
                            .iter()
                            .filter(|v| v.is_music && !v.fade.is_delayed())
                            .max_by(|a, b| a.fade.gain().total_cmp(&b.fade.gain()))
                    });
                primary.map(|v| v.playback_time_secs(self.sample_rate))
            } else {
                None
            };

            let rate = self.sample_rate;
            let (in_fade_secs, delay_frames) = match mode {
                MusicTransitionMode::Replace => {
                    self.retain_voices(|v| !v.is_music);
                    (event.fade_secs, 0u64)
                }
                MusicTransitionMode::Crossfade => {
                    self.retain_voices(|v| {
                        if !v.is_music {
                            return true;
                        }
                        v.fade.stop_with_curve(event.fade_secs, rate, curve);
                        !v.fade.finished()
                    });
                    (event.fade_secs, 0u64)
                }
                MusicTransitionMode::FadeOutIn => {
                    let has_active = self
                        .voices
                        .iter()
                        .any(|v| v.is_music && !v.fade.is_delayed());
                    if has_active && event.fade_secs.is_finite() && event.fade_secs > 0.0 {
                        let half = event.fade_secs * 0.5;
                        self.retain_voices(|v| {
                            if !v.is_music {
                                return true;
                            }
                            v.fade.stop_with_curve(half, rate, curve);
                            !v.fade.finished()
                        });
                        (half, MusicFade::frames(half, rate))
                    } else {
                        self.retain_voices(|v| !v.is_music);
                        (event.fade_secs, 0u64)
                    }
                }
            };

            fade = MusicFade::new_with_options(in_fade_secs, self.sample_rate, curve, delay_frames);

            if let Some(mut t_secs) = sync_secs {
                if delay_frames > 0 {
                    t_secs += delay_frames as f64 / self.sample_rate as f64;
                }
                match &clip_data {
                    MixerClipData::Pcm {
                        samples,
                        sample_rate,
                    } => {
                        let len = samples.len() as f64;
                        let pos = t_secs * (*sample_rate as f64);
                        if event.looping {
                            initial_pos = pos.rem_euclid(len);
                        } else if pos < len {
                            initial_pos = pos.max(0.0);
                        } else {
                            return;
                        }
                    }
                    MixerClipData::Synth { duration_secs, .. } => {
                        let total = (*duration_secs as f64 * self.sample_rate as f64).max(1.0);
                        let pos = t_secs * self.sample_rate as f64;
                        if event.looping || pos < total {
                            initial_pos = pos.max(0.0);
                        } else {
                            return;
                        }
                    }
                    MixerClipData::Stream {
                        sample_rate,
                        total_frames,
                        ..
                    } => {
                        let len = *total_frames as f64;
                        let pos = t_secs * (*sample_rate as f64);
                        if event.looping {
                            initial_pos = pos.rem_euclid(len);
                        } else if pos < len {
                            initial_pos = pos.max(0.0);
                        } else {
                            return;
                        }
                    }
                }
            }

            while self.voices.iter().filter(|v| v.is_music).count() >= MAX_TRANSITION_MUSIC_VOICES {
                if let Some((drop_idx, _)) = self
                    .voices
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.is_music)
                    .min_by(|(_, a), (_, b)| {
                        let rank_a = if a.fade.is_stopping() { 0u8 } else { 1u8 };
                        let rank_b = if b.fade.is_stopping() { 0u8 } else { 1u8 };
                        rank_a
                            .cmp(&rank_b)
                            .then_with(|| a.fade.gain().total_cmp(&b.fade.gain()))
                    })
                {
                    self.remove_voice(drop_idx);
                } else {
                    break;
                }
            }
        }

        if self.voices.len() >= self.max_voices {
            if let Some(pos) = self.voices.iter().position(|v| !v.is_music) {
                self.remove_voice(pos);
            } else if let Some(pos) = self
                .voices
                .iter()
                .position(|v| v.is_music && v.fade.is_stopping())
            {
                self.remove_voice(pos);
            } else {
                self.remove_voice(0);
            }
        }

        let stream_state = match &clip_data {
            MixerClipData::Stream {
                clip_index,
                total_frames,
                ..
            } => {
                let Some(slot_index) = self.allocate_stream_slot() else {
                    return;
                };
                let Some(engine) = self.stream_engine.as_mut() else {
                    return;
                };
                let start_frame = initial_pos.floor() as u64;
                let start_frac = initial_pos - start_frame as f64;
                let prime_len = if start_frame == 0 {
                    engine.clip_prime(*clip_index).len() as u64
                } else {
                    0
                };
                let worker_start_frame = if start_frame == 0 {
                    if prime_len >= *total_frames {
                        if event.looping { 0 } else { *total_frames }
                    } else {
                        prime_len
                    }
                } else {
                    start_frame
                };
                let generation =
                    engine.start_slot(slot_index, *clip_index, worker_start_frame, event.looping);
                Some(stream::StreamVoiceState {
                    slot_index,
                    generation,
                    clip_index: *clip_index,
                    start_frac,
                    prime_len,
                    total_frames: *total_frames,
                    buffering: false,
                    last_output_sample: 0.0,
                    resume_from_sample: 0.0,
                    resume_ramp_pos: 0,
                    resume_ramp_len: 0,
                })
            }
            _ => None,
        };

        let step = match &clip_data {
            MixerClipData::Pcm { sample_rate, .. } | MixerClipData::Stream { sample_rate, .. } => {
                (*sample_rate as f64 / self.sample_rate as f64) * pitch
            }
            MixerClipData::Synth { .. } => 1.0,
        };
        let sub_bus = event.resolved_sub_bus().sub_bus_index().unwrap_or(0);

        self.voices.push(MixerVoice {
            clip: clip_data,
            start_pos: initial_pos,
            rendered_frames: 0,
            step,
            pitch,
            gain_l: gain * pl,
            gain_r: gain * pr,
            looping: event.looping,
            is_music: event.is_music,
            sub_bus,
            fade,
            stream_state,
        });
    }

    fn render_chunk_f32(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        if frames == 0 {
            return;
        }
        debug_assert!(frames <= MIX_CHUNK_FRAMES);

        let any_filter_energy = self.bus_filters.iter().any(BusFilterState::has_energy);
        if self.voices.is_empty() && !any_filter_energy && !self.aux_effect.active_tail {
            for r in &mut self.bus_vol_ramps {
                r.advance(frames as u64);
            }
            for f in &mut self.bus_filters {
                f.process_chunk(&mut [], frames, false);
            }
            for r in &mut self.bus_send_ramps {
                r.advance(frames as u64);
            }
            self.aux_effect
                .process_add_chunk(&[], &mut [], frames, false);
            out.fill(0.0);
            return;
        }

        let mut bus_bufs = [[0.0f32; MIX_CHUNK_FRAMES * 2]; AUDIO_SUB_BUS_COUNT];
        let mut bus_has_voice = [false; AUDIO_SUB_BUS_COUNT];

        let mut i = 0;
        while i < self.voices.len() {
            let v = &mut self.voices[i];
            let dst = &mut bus_bufs[v.sub_bus];
            let mut wrote_any = false;
            let mut finished = false;

            match &v.clip {
                MixerClipData::Pcm { samples, .. } => {
                    let len = samples.len();
                    let len_f64 = len as f64;
                    for f in 0..frames {
                        if v.is_music && v.fade.is_delayed() {
                            let _ = v.fade.next_gain();
                            continue;
                        }
                        let mut pos = v.current_pos();
                        if v.looping {
                            pos %= len_f64;
                        }
                        let idx = pos as usize;
                        if idx >= len {
                            finished = true;
                            break;
                        }
                        let frac = (pos - idx as f64) as f32;
                        let s0 = samples[idx];
                        let s1 = if idx + 1 < len {
                            samples[idx + 1]
                        } else if v.looping {
                            samples[0]
                        } else {
                            // Extend the final sample to the end of its frame, as in WAV export.
                            s0
                        };
                        let mut sample = s0 + (s1 - s0) * frac;
                        if v.is_music {
                            sample *= v.fade.next_gain();
                        }
                        dst[f * 2] += sample * v.gain_l;
                        dst[f * 2 + 1] += sample * v.gain_r;
                        wrote_any = true;
                        v.rendered_frames += 1;
                        if v.is_music && v.fade.finished() {
                            break;
                        }
                    }
                    if (v.is_music && v.fade.finished())
                        || (!v.looping && (finished || (v.current_pos() as usize) >= len))
                    {
                        if wrote_any {
                            bus_has_voice[v.sub_bus] = true;
                        }
                        self.voices.swap_remove(i);
                        continue;
                    }
                }
                MixerClipData::Synth {
                    frequency_hz,
                    duration_secs,
                    gain,
                } => {
                    let one_len =
                        (((*duration_secs as f64) * self.sample_rate as f64) as usize).max(1);
                    let actual_freq = *frequency_hz as f64 * v.pitch;
                    let inv_sr = 1.0 / self.sample_rate as f64;
                    let clip_gain = *gain;
                    for f in 0..frames {
                        if v.is_music && v.fade.is_delayed() {
                            let _ = v.fade.next_gain();
                            continue;
                        }
                        let pos = v.current_pos();
                        let pos_u = pos as usize;
                        if !v.looping && pos_u >= one_len {
                            finished = true;
                            break;
                        }
                        let t = pos * inv_sr;
                        let env = if v.looping {
                            1.0
                        } else {
                            1.0 - (pos_u as f32 / one_len as f32)
                        };
                        let mut sample = (std::f64::consts::TAU * actual_freq * t).sin() as f32
                            * clip_gain
                            * env;
                        if v.is_music {
                            sample *= v.fade.next_gain();
                        }
                        dst[f * 2] += sample * v.gain_l;
                        dst[f * 2 + 1] += sample * v.gain_r;
                        wrote_any = true;
                        v.rendered_frames += 1;
                        if v.is_music && v.fade.finished() {
                            break;
                        }
                    }
                    if (v.is_music && v.fade.finished())
                        || (!v.looping && (finished || (v.current_pos() as usize) >= one_len))
                    {
                        if wrote_any {
                            bus_has_voice[v.sub_bus] = true;
                        }
                        self.voices.swap_remove(i);
                        continue;
                    }
                }
                MixerClipData::Stream { .. } => {
                    let Some(mut sv) = v.stream_state else {
                        self.voices.swap_remove(i);
                        continue;
                    };
                    if let Some(engine) = self.stream_engine.as_ref() {
                        let prime = engine.clip_prime(sv.clip_index);
                        let slot = engine.slot(sv.slot_index);
                        let resume_watermark = engine.resume_watermark();
                        let refill_wake_watermark = engine.refill_wake_watermark();
                        let flush_stride = (slot.capacity() / 4).max(1) as u64;
                        let mut need_wake = false;
                        let mut new_read_pos: Option<u64> = None;
                        let mut worker_ready = slot.is_worker_ready(sv.generation);
                        let mut cached_w = if worker_ready {
                            slot.write_pos_acquire()
                        } else {
                            0
                        };
                        let mut last_committed_rp = if worker_ready {
                            Some(slot.read_pos_relaxed())
                        } else {
                            None
                        };

                        for f in 0..frames {
                            if v.is_music && v.fade.is_delayed() {
                                let _ = v.fade.next_gain();
                                continue;
                            }

                            let rel_pos = sv.start_frac + v.rendered_frames as f64 * v.step;
                            let idx0 = rel_pos.floor() as u64;
                            let idx1 = idx0 + 1;
                            let frac = (rel_pos - idx0 as f64) as f32;

                            let sample_res = if idx1 < sv.prime_len {
                                stream::StreamSample::Ready(
                                    prime[idx0 as usize],
                                    prime[idx1 as usize],
                                )
                            } else if idx0 >= sv.prime_len
                                && worker_ready
                                && !sv.buffering
                                && (idx0 - sv.prime_len + 1) < cached_w
                            {
                                let off0 = idx0 - sv.prime_len;
                                let off1 = off0 + 1;
                                new_read_pos = Some(off0);
                                stream::StreamSample::Ready(slot.peek(off0), slot.peek(off1))
                            } else {
                                let res = stream::sample_stream_pair(
                                    prime,
                                    sv.prime_len,
                                    sv.total_frames,
                                    v.looping,
                                    slot,
                                    sv.generation,
                                    idx0,
                                    idx1,
                                    &mut sv.buffering,
                                    resume_watermark,
                                    &mut new_read_pos,
                                );
                                if !worker_ready && slot.is_worker_ready(sv.generation) {
                                    worker_ready = true;
                                    cached_w = slot.write_pos_acquire();
                                    last_committed_rp = Some(slot.read_pos_relaxed());
                                } else if worker_ready {
                                    cached_w = slot.write_pos_acquire();
                                }
                                res
                            };

                            match sample_res {
                                stream::StreamSample::Ready(s0, s1) => {
                                    let mut sample = s0 + (s1 - s0) * frac;
                                    if sv.resume_ramp_pos < sv.resume_ramp_len {
                                        let t = (sv.resume_ramp_pos as f32 + 1.0)
                                            / sv.resume_ramp_len as f32;
                                        sample = sv.resume_from_sample * (1.0 - t) + sample * t;
                                        sv.resume_ramp_pos += 1;
                                    }
                                    sv.last_output_sample = sample;
                                    if v.is_music {
                                        sample *= v.fade.next_gain();
                                    }
                                    dst[f * 2] += sample * v.gain_l;
                                    dst[f * 2 + 1] += sample * v.gain_r;
                                    wrote_any = true;
                                    v.rendered_frames += 1;
                                    if let Some(rp) = new_read_pos
                                        && last_committed_rp.is_none_or(|prev| {
                                            rp.saturating_sub(prev) >= flush_stride
                                        })
                                    {
                                        slot.commit_read_pos(rp);
                                        last_committed_rp = Some(rp);
                                        if slot.available_for_consumer() <= refill_wake_watermark {
                                            need_wake = true;
                                        }
                                    }
                                    if v.is_music && v.fade.finished() {
                                        finished = true;
                                        break;
                                    }
                                }
                                stream::StreamSample::Underrun { entered } => {
                                    if entered {
                                        engine.record_underrun_event();
                                        sv.resume_ramp_pos = 0;
                                        sv.resume_ramp_len =
                                            stream::STREAM_UNDERRUN_RESUME_RAMP_FRAMES;
                                    }
                                    engine.record_underrun_frame();
                                    need_wake = true;
                                    let mut sample = if sv.last_output_sample.abs() > 1e-6 {
                                        sv.last_output_sample *= stream::STREAM_UNDERRUN_DECAY;
                                        sv.last_output_sample
                                    } else {
                                        sv.last_output_sample = 0.0;
                                        0.0
                                    };
                                    sv.resume_from_sample = sv.last_output_sample;
                                    if v.is_music {
                                        let fg = if v.fade.is_stopping() {
                                            v.fade.next_gain()
                                        } else {
                                            v.fade.gain()
                                        };
                                        sample *= fg;
                                    }
                                    if sample != 0.0 {
                                        dst[f * 2] += sample * v.gain_l;
                                        dst[f * 2 + 1] += sample * v.gain_r;
                                        wrote_any = true;
                                    }
                                    if v.is_music && v.fade.finished() {
                                        finished = true;
                                        break;
                                    }
                                }
                                stream::StreamSample::Finished => {
                                    finished = true;
                                    break;
                                }
                            }
                        }

                        if let Some(rp) = new_read_pos
                            && last_committed_rp != Some(rp)
                        {
                            slot.commit_read_pos(rp);
                            if slot.available_for_consumer() <= refill_wake_watermark {
                                need_wake = true;
                            }
                        }
                        if need_wake && !finished {
                            engine.wake_worker();
                        }
                    } else {
                        finished = true;
                    }

                    v.stream_state = Some(sv);
                    if finished || (v.is_music && v.fade.finished()) {
                        if wrote_any {
                            bus_has_voice[v.sub_bus] = true;
                        }
                        if let Some(engine) = self.stream_engine.as_ref() {
                            engine.cancel_slot_fast(sv.slot_index, sv.generation);
                        }
                        self.voices.swap_remove(i);
                        continue;
                    }
                }
            }

            if wrote_any {
                bus_has_voice[v.sub_bus] = true;
            }
            i += 1;
        }

        let mut master_buf = [0.0f32; MIX_CHUNK_FRAMES * 2];
        let mut aux_in = [0.0f32; MIX_CHUNK_FRAMES * 2];
        let mut master_has_signal = false;
        let mut aux_has_input = false;
        let aux_active = self.aux_effect.is_active();

        for sub_idx in 0..AUDIO_SUB_BUS_COUNT {
            let bus_all_idx = sub_idx + 1;
            let buf = &mut bus_bufs[sub_idx];
            let vol_ramp = &mut self.bus_vol_ramps[bus_all_idx];
            let mut active = bus_has_voice[sub_idx];

            if active {
                if vol_ramp.is_settled() {
                    let g = vol_ramp.value();
                    if g == 0.0 {
                        buf[..frames * 2].fill(0.0);
                        active = false;
                    } else if g != 1.0 {
                        for s in &mut buf[..frames * 2] {
                            *s *= g;
                        }
                    }
                } else {
                    for f in 0..frames {
                        let g = vol_ramp.next_value();
                        buf[f * 2] *= g;
                        buf[f * 2 + 1] *= g;
                    }
                }
            } else {
                vol_ramp.advance(frames as u64);
            }

            let filter_active = self.bus_filters[bus_all_idx].process_chunk(buf, frames, active);

            let send_ramp = &mut self.bus_send_ramps[sub_idx];
            if filter_active {
                master_has_signal = true;
                for f in 0..frames * 2 {
                    master_buf[f] += buf[f];
                }
                if aux_active {
                    if send_ramp.is_settled() {
                        let send = send_ramp.value();
                        if send > 0.0 {
                            aux_has_input = true;
                            for f in 0..frames * 2 {
                                aux_in[f] += buf[f] * send;
                            }
                        }
                    } else {
                        aux_has_input = true;
                        for f in 0..frames {
                            let send = send_ramp.next_value();
                            aux_in[f * 2] += buf[f * 2] * send;
                            aux_in[f * 2 + 1] += buf[f * 2 + 1] * send;
                        }
                    }
                } else {
                    send_ramp.advance(frames as u64);
                }
            } else {
                send_ramp.advance(frames as u64);
            }
        }

        if self
            .aux_effect
            .process_add_chunk(&aux_in, &mut master_buf, frames, aux_has_input)
        {
            master_has_signal = true;
        }

        let master_vol = &mut self.bus_vol_ramps[AudioBus::Master.all_index()];
        if master_has_signal {
            if master_vol.is_settled() {
                let g = master_vol.value();
                if g == 0.0 {
                    master_buf[..frames * 2].fill(0.0);
                    master_has_signal = false;
                } else if g != 1.0 {
                    for s in &mut master_buf[..frames * 2] {
                        *s *= g;
                    }
                }
            } else {
                for f in 0..frames {
                    let g = master_vol.next_value();
                    master_buf[f * 2] *= g;
                    master_buf[f * 2 + 1] *= g;
                }
            }
        } else {
            master_vol.advance(frames as u64);
        }

        let final_active = self.bus_filters[AudioBus::Master.all_index()].process_chunk(
            &mut master_buf,
            frames,
            master_has_signal,
        );

        if !final_active {
            out[..frames * 2].fill(0.0);
            return;
        }

        let scale = self.output_scale;
        if self.soft_limit {
            for i in 0..frames * 2 {
                let scaled = master_buf[i] * scale;
                out[i] = if scaled.abs() > 0.95 {
                    scaled.tanh()
                } else {
                    scaled
                };
            }
        } else {
            for i in 0..frames * 2 {
                out[i] = (master_buf[i] * scale).clamp(-1.0, 1.0);
            }
        }
    }

    /// Mix active voices and bus DSP into an interleaved stereo `f32` buffer (`[L0, R0, ...]`).
    /// Performs zero heap allocations.
    pub fn render_stereo_f32(&mut self, out: &mut [f32]) {
        let total_frames = out.len() / 2;
        if total_frames == 0 {
            out.fill(0.0);
            return;
        }
        let mut offset = 0usize;
        while offset < total_frames {
            let chunk = (total_frames - offset).min(MIX_CHUNK_FRAMES);
            self.render_chunk_f32(&mut out[offset * 2..(offset + chunk) * 2]);
            offset += chunk;
        }
        if out.len() % 2 == 1 {
            out[total_frames * 2] = 0.0;
        }
    }

    /// Mix active voices and bus DSP into an interleaved stereo `i16` buffer (`[L0, R0, ...]`).
    /// Performs zero heap allocations.
    pub fn render_stereo_i16(&mut self, out: &mut [i16]) {
        let total_frames = out.len() / 2;
        if total_frames == 0 {
            out.fill(0);
            return;
        }
        let mut scratch = [0.0f32; MIX_CHUNK_FRAMES * 2];
        let mut offset = 0usize;
        while offset < total_frames {
            let chunk = (total_frames - offset).min(MIX_CHUNK_FRAMES);
            let slice = &mut scratch[..chunk * 2];
            self.render_chunk_f32(slice);
            let dst = &mut out[offset * 2..(offset + chunk) * 2];
            for (d, &s) in dst.iter_mut().zip(slice.iter()) {
                *d = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            }
            offset += chunk;
        }
        if out.len() % 2 == 1 {
            out[total_frames * 2] = 0;
        }
    }

    /// Mix active voices and bus DSP into a mono `f32` buffer.
    /// Performs zero heap allocations.
    pub fn render_mono_f32(&mut self, out: &mut [f32]) {
        let total_frames = out.len();
        if total_frames == 0 {
            return;
        }
        let mut scratch = [0.0f32; MIX_CHUNK_FRAMES * 2];
        let mut offset = 0usize;
        while offset < total_frames {
            let chunk = (total_frames - offset).min(MIX_CHUNK_FRAMES);
            let slice = &mut scratch[..chunk * 2];
            self.render_chunk_f32(slice);
            for f in 0..chunk {
                let sum = (slice[f * 2] + slice[f * 2 + 1]) * std::f32::consts::FRAC_1_SQRT_2;
                out[offset + f] = if self.soft_limit && sum.abs() > 0.95 {
                    sum.tanh()
                } else {
                    sum.clamp(-1.0, 1.0)
                };
            }
            offset += chunk;
        }
    }

    /// Mix active voices and bus DSP into a mono `i16` buffer.
    /// Performs zero heap allocations.
    pub fn render_mono_i16(&mut self, out: &mut [i16]) {
        let total_frames = out.len();
        if total_frames == 0 {
            return;
        }
        let mut scratch = [0.0f32; MIX_CHUNK_FRAMES];
        let mut offset = 0usize;
        while offset < total_frames {
            let chunk = (total_frames - offset).min(MIX_CHUNK_FRAMES);
            let slice = &mut scratch[..chunk];
            self.render_mono_f32(slice);
            let dst = &mut out[offset..offset + chunk];
            for (d, &s) in dst.iter_mut().zip(slice.iter()) {
                *d = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            }
            offset += chunk;
        }
    }
}

/// Mix recorded [`AudioEvent`]s into interleaved stereo 16-bit PCM samples (`[L0, R0, L1, R1, ...]`).
///
/// Uses the shared [`SoftwareMixer`] DSP pipeline (per-bus volume ramps, per-bus filters,
/// bounded aux effect sends, equal-power panning, and dynamic music transitions) for parity
/// with live playback.
pub fn mix_events_stereo_pcm(
    sample_rate: u32,
    fixed_dt: f32,
    total_ticks: u64,
    clips: &[AudioClipDesc],
    events: &[AudioEvent],
    asset_root: Option<&Path>,
) -> Result<Vec<i16>, AudioError> {
    let mut mixer = SoftwareMixer::new(sample_rate, 1.0, false);
    mixer.load_clips(clips, asset_root)?;

    let sim_duration_secs = (total_ticks as f64 * fixed_dt as f64).max(0.1);
    let mut max_end_secs = sim_duration_secs;
    for ev in events {
        if ev.is_music || ev.is_mixer_control() {
            continue;
        }
        let Some(clip) = mixer.clips.get(ev.clip.as_str()) else {
            continue;
        };
        let pitch = if ev.pitch.is_finite() && ev.pitch > 0.0 {
            ev.pitch.clamp(0.125, 8.0) as f64
        } else {
            1.0
        };
        let start_sec = ev.tick as f64 * fixed_dt as f64;
        let clip_dur = match clip {
            MixerClipData::Pcm {
                samples,
                sample_rate: src_rate,
            } => (samples.len() as f64 / (*src_rate).max(1) as f64) / pitch,
            MixerClipData::Synth { duration_secs, .. } => (*duration_secs).max(0.0) as f64,
            MixerClipData::Stream {
                total_frames,
                sample_rate: src_rate,
                ..
            } => (*total_frames as f64 / (*src_rate).max(1) as f64) / pitch,
        };
        max_end_secs = max_end_secs.max(start_sec + clip_dur);
    }

    let rate = mixer.sample_rate();
    let total_frames = ((max_end_secs * rate as f64).ceil() as usize).max(1);
    let sim_end_frame = ((sim_duration_secs * rate as f64).ceil() as usize).min(total_frames);

    let mut scheduled: Vec<(usize, &AudioEvent)> = events
        .iter()
        .map(|ev| {
            let frame = ((ev.tick as f64 * fixed_dt as f64) * rate as f64) as usize;
            (frame, ev)
        })
        .collect();
    scheduled.sort_by_key(|(frame, _)| *frame);

    let mut interleaved = vec![0i16; total_frames * 2];
    let mut cursor = 0usize;
    let mut ev_idx = 0usize;
    let mut stopped_music_at_sim_end = false;

    while cursor < total_frames {
        while ev_idx < scheduled.len() && scheduled[ev_idx].0 <= cursor {
            mixer.trigger(scheduled[ev_idx].1);
            ev_idx += 1;
        }
        if !stopped_music_at_sim_end && cursor >= sim_end_frame && total_frames > sim_end_frame {
            mixer.stop_all_music_immediate();
            stopped_music_at_sim_end = true;
        }

        let mut next = scheduled
            .get(ev_idx)
            .map(|(f, _)| *f)
            .unwrap_or(total_frames)
            .min(total_frames);
        if !stopped_music_at_sim_end && sim_end_frame < total_frames && sim_end_frame > cursor {
            next = next.min(sim_end_frame);
        }
        if next > cursor {
            mixer.render_stereo_i16(&mut interleaved[cursor * 2..next * 2]);
            cursor = next;
        } else {
            break;
        }
    }

    Ok(interleaved)
}

/// Write mono 16-bit PCM samples as a standard RIFF WAV file.
pub fn write_wav_mono_i16(
    path: impl AsRef<Path>,
    sample_rate: u32,
    samples: &[i16],
) -> std::io::Result<()> {
    write_wav_i16(path, sample_rate, 1, samples)
}

/// Write interleaved stereo 16-bit PCM samples (`[L0, R0, ...]`) as a standard RIFF WAV file.
pub fn write_wav_stereo_i16(
    path: impl AsRef<Path>,
    sample_rate: u32,
    samples: &[i16],
) -> std::io::Result<()> {
    write_wav_i16(path, sample_rate, 2, samples)
}

fn write_wav_i16(
    path: impl AsRef<Path>,
    sample_rate: u32,
    channels: u16,
    samples: &[i16],
) -> std::io::Result<()> {
    if let Some(parent) = path.as_ref().parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let block_align = channels * 2;
    let data_bytes = (samples.len() * 2) as u32;
    let mut f = std::fs::File::create(path)?;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_bytes).to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&channels.to_le_bytes())?;
    f.write_all(&sample_rate.to_le_bytes())?;
    f.write_all(&(sample_rate * block_align as u32).to_le_bytes())?;
    f.write_all(&block_align.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    for &s in samples {
        f.write_all(&s.to_le_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_music_events_and_invalid_fades_are_immediate() {
        let json = r#"{"tick":0,"clip":"song","pitch":1,"volume":1,"is_music":true}"#;
        let ev: AudioEvent = serde_json::from_str(json).unwrap();
        assert_eq!(ev.fade_secs, 0.);
        assert!(!serde_json::to_string(&ev).unwrap().contains("fade_secs"));
        for duration in [0., -1., f32::NAN, f32::INFINITY] {
            let mut fade = MusicFade::new(duration, 48000);
            assert_eq!(fade.next_gain(), 1.);
            fade.stop(duration, 48000);
            assert!(fade.finished());
        }
    }

    #[test]
    fn offline_music_fades_at_output_rate_and_stays_silent_after_stop() {
        let clip = AudioClipDesc {
            name: "tone".into(),
            path: None,
            frequency_hz: 2.,
            duration_secs: 1.,
            gain: 0.5,
            stream: false,
        };
        let mut start = AudioEvent::one_shot(0, "tone".into(), 1., 1.);
        start.looping = true;
        start.is_music = true;
        start.fade_secs = 0.25;
        let mut stop = start.clone();
        stop.tick = 2;
        stop.clip.clear();
        let pcm = mix_events_stereo_pcm(8000, 0.25, 4, &[clip], &[start, stop], None).unwrap();
        // 2 Hz peaks at 0.125, 0.375 and 0.625 seconds.
        let full = pcm[6000].abs();
        assert!(full > 10000);
        assert!((2 * pcm[2000].abs() - full).abs() <= 2);
        assert!((2 * pcm[10000].abs() - full).abs() <= 2);
        assert!(pcm[12000..].iter().all(|&s| s == 0));
    }

    #[test]
    fn spatial_radius_holds_gain_then_falls_to_zero() {
        let sample = |x, radius| {
            spatial_with_radius(
                [x, 0., 0.],
                [0.; 3],
                [0., 0., -1.],
                [0., 1., 0.],
                10.,
                radius,
            )
        };
        assert_eq!(sample(-2., 2.), (-1., 1.));
        assert_eq!(sample(6., 2.), (1., 0.25));
        assert_eq!(sample(10., 2.), (1., 0.));
        assert_eq!(sample(5., 10.), sample(5., 0.));
    }

    #[test]
    fn mixes_audio_events_deterministically_and_preserves_long_tail() {
        let clips = vec![AudioClipDesc {
            name: "long_bell".into(),
            path: None,
            frequency_hz: 520.0,
            duration_secs: 1.5,
            gain: 0.5,
            stream: false,
        }];
        let events = vec![
            AudioEvent::one_shot(60, "long_bell".into(), 1.0, 1.0),
            AudioEvent::one_shot(60, "unknown_clip".into(), 1.0, 1.0),
        ];
        let a = mix_events_pcm(22050, 1.0 / 60.0, 60, &clips, &events, None).unwrap();
        let b = mix_events_pcm(22050, 1.0 / 60.0, 60, &clips, &events, None).unwrap();
        assert_eq!(a, b);
        // 1.0s start + 1.5s duration = 2.5s -> at least 55125 samples (not truncated at 1.5s!)
        assert!(a.len() >= 55_125);
        assert!(a[50_000..].iter().any(|&s| s.abs() > 100));
    }

    #[test]
    fn decodes_and_mixes_pcm_wav_asset() {
        let dir = std::env::temp_dir().join("kardyn_wav_test");
        let _ = std::fs::create_dir_all(&dir);
        let wav_path = dir.join("beep.wav");
        let raw_samples: Vec<i16> = (0..2205)
            .map(|i| ((i as f32 * 0.2).sin() * 12000.0) as i16)
            .collect();
        write_wav_mono_i16(&wav_path, 22050, &raw_samples).unwrap();

        let clips = vec![AudioClipDesc {
            name: "beep".into(),
            path: Some("beep.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 1.0,
            stream: false,
        }];
        let events = vec![AudioEvent::one_shot(0, "beep".into(), 1.0, 1.0)];
        let mixed = mix_events_pcm(22050, 1.0 / 60.0, 10, &clips, &events, Some(&dir)).unwrap();
        assert!(mixed.iter().any(|&s| s.abs() > 8000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_truncated_or_misaligned_wav_payloads() {
        let dir = std::env::temp_dir().join("kardyn_wav_trunc_test");
        let _ = std::fs::create_dir_all(&dir);
        let wav_path = dir.join("ok.wav");
        write_wav_mono_i16(&wav_path, 22050, &[1000, -1000, 500, -500]).unwrap();
        let valid = std::fs::read(&wav_path).unwrap();

        // Truncate last 2 bytes without updating headers -> must fail.
        assert!(decode_wav_bytes(&valid[..valid.len() - 2], "truncated").is_err());

        // Construct valid header sizes with odd data byte count (3 bytes for 16-bit mono) -> must fail.
        let mut odd = valid[..44 + 3].to_vec();
        let new_riff_size = (odd.len() - 8) as u32;
        odd[4..8].copy_from_slice(&new_riff_size.to_le_bytes());
        odd[40..44].copy_from_slice(&3u32.to_le_bytes());
        assert!(decode_wav_bytes(&odd, "misaligned").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spatial_pan_and_stereo_music_mix_deterministically() {
        // Camera at (0,0,5) looking at (0,0,0) with up (0,1,0) -> right vector is +X.
        let (pan_r, gain_r) = compute_spatial_pan_and_gain(
            [4.0, 0.0, 5.0],
            [0.0, 0.0, 5.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            20.0,
        );
        assert!(
            (pan_r - 1.0).abs() < 1e-4,
            "expected hard right pan, got {pan_r}"
        );
        assert!(gain_r > 0.5 && gain_r < 0.9);

        let (pan_l, _) = compute_spatial_pan_and_gain(
            [-4.0, 0.0, 5.0],
            [0.0, 0.0, 5.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            20.0,
        );
        assert!(
            (pan_l + 1.0).abs() < 1e-4,
            "expected hard left pan, got {pan_l}"
        );

        let (_, gain_far) = compute_spatial_pan_and_gain(
            [30.0, 0.0, 5.0],
            [0.0, 0.0, 5.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            20.0,
        );
        assert_eq!(gain_far, 0.0);

        let clips = vec![AudioClipDesc {
            name: "tone".into(),
            path: None,
            frequency_hz: 440.0,
            duration_secs: 0.2,
            gain: 0.6,
            stream: false,
        }];
        let mut right_ev = AudioEvent::one_shot(0, "tone".into(), 1.0, 1.0);
        right_ev.pan = 1.0;
        let pcm = mix_events_stereo_pcm(22_050, 1.0 / 60.0, 15, &clips, &[right_ev], None).unwrap();
        let left_peak = pcm
            .iter()
            .step_by(2)
            .map(|&s| s.unsigned_abs())
            .max()
            .unwrap_or(0);
        let right_peak = pcm
            .iter()
            .skip(1)
            .step_by(2)
            .map(|&s| s.unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(
            right_peak > 8000,
            "right channel should carry signal, got {right_peak}"
        );
        assert!(
            left_peak < 10,
            "left channel should be silent on pan=1.0, got {left_peak}"
        );
    }

    #[test]
    fn rejects_invalid_ogg_and_applies_audio_bus_volumes() {
        // Malformed OGG header must return typed InvalidOgg error without panicking.
        let bad_ogg = b"OggS\x00\x02not-a-valid-vorbis-stream";
        assert!(matches!(
            decode_audio_bytes(bad_ogg, "bad.ogg"),
            Err(AudioError::InvalidOgg { .. })
        ));

        let clips = vec![AudioClipDesc {
            name: "tone".into(),
            path: None,
            frequency_hz: 440.0,
            duration_secs: 0.25,
            gain: 0.8,
            stream: false,
        }];
        let full_events = vec![AudioEvent::one_shot(0, "tone".into(), 1.0, 1.0)];
        let muted_events = vec![
            AudioEvent::bus_volume(0, AudioBus::Sfx, 0.25),
            AudioEvent::one_shot(0, "tone".into(), 1.0, 1.0),
        ];
        let full =
            mix_events_stereo_pcm(22_050, 1.0 / 60.0, 15, &clips, &full_events, None).unwrap();
        let quiet =
            mix_events_stereo_pcm(22_050, 1.0 / 60.0, 15, &clips, &muted_events, None).unwrap();
        let full_peak = full.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0);
        let quiet_peak = quiet.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(
            full_peak > 10_000 && quiet_peak > 1_000 && quiet_peak * 3 < full_peak,
            "expected sfx bus 0.25 to attenuate peak: full={full_peak} quiet={quiet_peak}"
        );
    }

    #[test]
    fn upsampled_one_shot_holds_the_last_frame_then_stops() {
        let mut mixer = SoftwareMixer::new(16_000, 1.0, false);
        mixer.insert_pcm_clip("one", Arc::new(vec![0.5]), 8_000);
        mixer.trigger(&AudioEvent::one_shot(0, "one".into(), 1.0, 1.0));
        let mut out = [0.0; 6];
        mixer.render_stereo_f32(&mut out);
        assert!(out[0] > 0.);
        assert_eq!(out[..2], out[2..4]);
        assert_eq!(out[4..], [0., 0.]);
    }

    #[test]
    fn silent_music_replacement_stops_music_but_keeps_effects() {
        let mut mixer = SoftwareMixer::new(16_000, 1.0, false);
        mixer.insert_pcm_clip("tone", Arc::new(vec![0.5; 10]), 16_000);
        let mut ev = AudioEvent::one_shot(0, "tone".into(), 1.0, 1.0);
        mixer.trigger(&ev);
        ev.is_music = true;
        ev.looping = true;
        mixer.trigger(&ev);
        assert_eq!(mixer.active_voice_count(), 2);
        ev.volume = 0.0;
        mixer.trigger(&ev);
        assert_eq!(mixer.active_voice_count(), 1);
        assert!(!mixer.voices[0].is_music);
    }

    #[test]
    fn video_window_drops_previous_scene_settings_after_a_reset() {
        let events = [
            AudioEvent::bus_volume(0, AudioBus::Master, 0.0),
            AudioEvent::bus_send(0, AudioBus::Sfx, 1.0, 0.0),
            AudioEvent::scene_reset(1),
            AudioEvent::one_shot(2, "tone".into(), 1.0, 1.0),
        ];
        assert!(events[2].is_mixer_control());
        let sliced = slice_audio_events_for_window(&events, 2, 3);
        assert_eq!(sliced, [AudioEvent::one_shot(0, "tone".into(), 1.0, 1.0)]);
    }

    fn channel_rms(interleaved: &[f32], ch: usize, skip_frames: usize) -> f32 {
        let mut sum_sq = 0.0f64;
        let mut count = 0usize;
        for frame in interleaved.as_chunks::<2>().0.iter().skip(skip_frames) {
            let v = frame[ch] as f64;
            sum_sq += v * v;
            count += 1;
        }
        if count == 0 {
            0.0
        } else {
            (sum_sq / count as f64).sqrt() as f32
        }
    }

    #[test]
    fn bus_filter_lowpass_highpass_bandpass_and_bypass_pcm() {
        let rate = 24_000u32;
        let frames = 2_400usize;
        let make_sine = |freq_hz: f32| -> Arc<Vec<f32>> {
            Arc::new(
                (0..frames)
                    .map(|i| (std::f32::consts::TAU * freq_hz * i as f32 / rate as f32).sin() * 0.5)
                    .collect(),
            )
        };
        let low_clip = make_sine(150.0);
        let mid_clip = make_sine(1_000.0);
        let high_clip = make_sine(4_500.0);

        let render_with_filter = |clip: &Arc<Vec<f32>>, spec: BusFilterSpec| -> Vec<f32> {
            let mut m = SoftwareMixer::new(rate, 1.0, false);
            m.insert_pcm_clip("sig", clip.clone(), rate);
            assert!(m.set_bus_filter(AudioBus::Sfx, spec));
            let mut ev = AudioEvent::one_shot(0, "sig".into(), 1.0, 1.0);
            ev.pan = -1.0;
            m.trigger(&ev);
            let mut out = vec![0.0f32; frames * 2];
            m.render_stereo_f32(&mut out);
            out
        };

        let dry_low = render_with_filter(&low_clip, BusFilterSpec::Off { fade_secs: 0.0 });
        let dry_mid = render_with_filter(&mid_clip, BusFilterSpec::Off { fade_secs: 0.0 });
        let dry_high = render_with_filter(&high_clip, BusFilterSpec::Off { fade_secs: 0.0 });

        // Mix = 0.0 must be bit-identical to Off bypass.
        let mix_zero = render_with_filter(
            &high_clip,
            BusFilterSpec::LowPass {
                cutoff_hz: 300.0,
                q: DEFAULT_FILTER_Q,
                mix: 0.0,
                fade_secs: 0.0,
            },
        );
        assert_eq!(dry_high, mix_zero);

        // Low-pass at 500 Hz passes 150 Hz and strongly attenuates 4500 Hz.
        let lp = BusFilterSpec::LowPass {
            cutoff_hz: 500.0,
            q: DEFAULT_FILTER_Q,
            mix: 1.0,
            fade_secs: 0.0,
        };
        let lp_low = render_with_filter(&low_clip, lp);
        let lp_high = render_with_filter(&high_clip, lp);
        let ratio_lp_low = channel_rms(&lp_low, 0, 400) / channel_rms(&dry_low, 0, 400);
        let ratio_lp_high = channel_rms(&lp_high, 0, 400) / channel_rms(&dry_high, 0, 400);
        assert!(
            ratio_lp_low > 0.90 && ratio_lp_high < 0.03,
            "unexpected LP response: low={ratio_lp_low} high={ratio_lp_high}"
        );

        // High-pass at 2000 Hz strongly attenuates 150 Hz and passes 4500 Hz.
        let hp = BusFilterSpec::HighPass {
            cutoff_hz: 2_000.0,
            q: DEFAULT_FILTER_Q,
            mix: 1.0,
            fade_secs: 0.0,
        };
        let hp_low = render_with_filter(&low_clip, hp);
        let hp_high = render_with_filter(&high_clip, hp);
        let ratio_hp_low = channel_rms(&hp_low, 0, 400) / channel_rms(&dry_low, 0, 400);
        let ratio_hp_high = channel_rms(&hp_high, 0, 400) / channel_rms(&dry_high, 0, 400);
        assert!(
            ratio_hp_low < 0.02 && ratio_hp_high > 0.85,
            "unexpected HP response: low={ratio_hp_low} high={ratio_hp_high}"
        );

        // Band-pass at 1000 Hz (Q=2) preserves 1000 Hz near unity and rejects 150 Hz and 4500 Hz.
        let bp = BusFilterSpec::BandPass {
            cutoff_hz: 1_000.0,
            q: 2.0,
            mix: 1.0,
            fade_secs: 0.0,
        };
        let bp_low = render_with_filter(&low_clip, bp);
        let bp_mid = render_with_filter(&mid_clip, bp);
        let bp_high = render_with_filter(&high_clip, bp);
        let ratio_bp_low = channel_rms(&bp_low, 0, 400) / channel_rms(&dry_low, 0, 400);
        let ratio_bp_mid = channel_rms(&bp_mid, 0, 400) / channel_rms(&dry_mid, 0, 400);
        let ratio_bp_high = channel_rms(&bp_high, 0, 400) / channel_rms(&dry_high, 0, 400);
        assert!(
            ratio_bp_mid > 0.90 && ratio_bp_low < 0.15 && ratio_bp_high < 0.20,
            "unexpected BP response: low={ratio_bp_low} mid={ratio_bp_mid} high={ratio_bp_high}"
        );

        // Smooth fade-out to Off transitions cleanly back to exact dry output.
        let mut sweep = SoftwareMixer::new(rate, 1.0, false);
        sweep.insert_pcm_clip("hi", high_clip.clone(), rate);
        assert!(sweep.set_bus_filter(AudioBus::Sfx, lp));
        let mut ev = AudioEvent::one_shot(0, "hi".into(), 1.0, 1.0);
        ev.pan = -1.0;
        sweep.trigger(&ev);
        let mut part1 = vec![0.0f32; 600 * 2];
        sweep.render_stereo_f32(&mut part1);
        assert!(sweep.set_bus_filter(AudioBus::Sfx, BusFilterSpec::Off { fade_secs: 0.025 }));
        let mut part2 = vec![0.0f32; 1200 * 2];
        sweep.render_stereo_f32(&mut part2);
        let mut part3 = vec![0.0f32; 600 * 2];
        sweep.render_stereo_f32(&mut part3);
        assert!(
            part3
                .iter()
                .zip(&dry_high[1800 * 2..2400 * 2])
                .all(|(a, b)| (a - b).abs() < 1e-6),
            "expected exact dry bypass once filter fade-out finishes"
        );
    }

    #[test]
    fn independent_bus_groups_isolate_volume_filter_and_sends() {
        let rate = 8_000u32;
        let impulse = Arc::new(vec![0.8f32, 0.0, 0.0, 0.0]);
        let high_tone: Arc<Vec<f32>> = Arc::new(
            (0..800)
                .map(|i| (std::f32::consts::TAU * 2_400.0 * i as f32 / rate as f32).sin() * 0.5)
                .collect(),
        );

        // Configure Sfx muted, Ambience sent to Delay, Music low-passed, Ui and Voice untouched.
        let mut mixer = SoftwareMixer::new(rate, 1.0, false);
        mixer.insert_pcm_clip("imp", impulse.clone(), rate);
        mixer.insert_pcm_clip("hi", high_tone.clone(), rate);
        assert!(mixer.set_bus_volume(AudioBus::Sfx, 0.0));
        assert!(mixer.set_bus_filter(
            AudioBus::Music,
            BusFilterSpec::LowPass {
                cutoff_hz: 250.0,
                q: DEFAULT_FILTER_Q,
                mix: 1.0,
                fade_secs: 0.0,
            }
        ));
        assert!(mixer.set_aux_effect(AuxEffectSpec::Delay {
            delay_secs: 0.02, // 160 frames at 8 kHz
            feedback: 0.0,
            damping_hz: 20_000.0,
            cross_feed: 0.0,
            return_gain: 1.0,
            fade_secs: 0.0,
        }));
        assert!(mixer.set_bus_send(AudioBus::Ambience, 0.5, 0.0));

        // 1. Muted Sfx stays strictly silent even with trigger.
        let mut sfx_ev = AudioEvent::one_shot_on_bus(0, "imp".into(), 1.0, 1.0, AudioBus::Sfx);
        sfx_ev.pan = -1.0;
        mixer.trigger(&sfx_ev);
        let mut buf = vec![0.0f32; 256 * 2];
        mixer.render_stereo_f32(&mut buf);
        assert!(buf.iter().all(|&s| s == 0.0));

        // 2. UI bus carries exact dry impulse and zero delay echo at frame 160.
        let mut ui_ev = AudioEvent::one_shot_on_bus(0, "imp".into(), 1.0, 1.0, AudioBus::Ui);
        ui_ev.pan = -1.0;
        mixer.trigger(&ui_ev);
        let mut ui_out = vec![0.0f32; 200 * 2];
        mixer.render_stereo_f32(&mut ui_out);
        assert!((ui_out[0] - 0.8).abs() < 1e-6);
        assert_eq!(ui_out[160 * 2], 0.0);

        // 3. Ambience bus carries both dry impulse at frame 0 and exact delay echo at frame 160.
        let mut amb_ev = AudioEvent::one_shot_on_bus(0, "imp".into(), 1.0, 1.0, AudioBus::Ambience);
        amb_ev.pan = -1.0;
        mixer.trigger(&amb_ev);
        let mut amb_out = vec![0.0f32; 200 * 2];
        mixer.render_stereo_f32(&mut amb_out);
        assert!((amb_out[0] - 0.8).abs() < 1e-6);
        assert!((amb_out[160 * 2] - 0.4).abs() < 1e-5);
        assert_eq!(amb_out[160 * 2 + 1], 0.0);

        // 4. Voice bus is unaffected by Music's low-pass filter.
        let mut voice_ev = AudioEvent::one_shot_on_bus(0, "hi".into(), 1.0, 1.0, AudioBus::Voice);
        voice_ev.pan = -1.0;
        mixer.trigger(&voice_ev);
        let mut voice_out = vec![0.0f32; 800 * 2];
        mixer.render_stereo_f32(&mut voice_out);

        let mut music_ev = AudioEvent::one_shot_on_bus(0, "hi".into(), 1.0, 1.0, AudioBus::Music);
        music_ev.pan = -1.0;
        mixer.trigger(&music_ev);
        let mut music_out = vec![0.0f32; 800 * 2];
        mixer.render_stereo_f32(&mut music_out);

        let voice_rms = channel_rms(&voice_out, 0, 100);
        let music_rms = channel_rms(&music_out, 0, 100);
        assert!(
            voice_rms > 0.30 && music_rms < 0.02,
            "voice should stay unfiltered while music is low-passed: voice={voice_rms} music={music_rms}"
        );

        // 5. Muting Master silences active aux delay return too.
        mixer.trigger(&amb_ev);
        assert!(mixer.set_bus_volume(AudioBus::Master, 0.0));
        let mut master_muted = vec![0.0f32; 200 * 2];
        mixer.render_stereo_f32(&mut master_muted);
        assert!(master_muted.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn aux_delay_ping_pong_and_room_reverb_pcm_and_decay() {
        let rate = 8_000u32;
        let impulse = Arc::new(vec![0.8f32]);

        // Ping-pong delay: delay = 160 frames (0.02s), feedback = 0.5, crossFeed = 1.0.
        let mut delay_m = SoftwareMixer::new(rate, 1.0, false);
        delay_m.insert_pcm_clip("imp", impulse.clone(), rate);
        assert!(delay_m.set_aux_effect(AuxEffectSpec::Delay {
            delay_secs: 0.02,
            feedback: 0.5,
            damping_hz: 20_000.0,
            cross_feed: 1.0,
            return_gain: 1.0,
            fade_secs: 0.0,
        }));
        assert!(delay_m.set_bus_send(AudioBus::Sfx, 1.0, 0.0));
        let mut ev = AudioEvent::one_shot(0, "imp".into(), 1.0, 1.0);
        ev.pan = -1.0;
        delay_m.trigger(&ev);

        let mut out = vec![0.0f32; 800 * 2];
        delay_m.render_stereo_f32(&mut out);
        assert!((out[0] - 0.8).abs() < 1e-6); // dry L
        assert_eq!(out[1], 0.0);
        assert!((out[160 * 2] - 0.8).abs() < 1e-5); // 1st echo L
        assert_eq!(out[160 * 2 + 1], 0.0);
        assert!(out[320 * 2].abs() < 1e-5); // 2nd echo bounces to R
        assert!(out[320 * 2 + 1] > 0.35 && out[320 * 2 + 1] < 0.42);
        assert!(out[480 * 2] > 0.15 && out[480 * 2] < 0.22); // 3rd echo bounces back to L
        assert!(out[480 * 2] < out[320 * 2 + 1] && out[320 * 2 + 1] < out[160 * 2]);

        // After enough quiet time, delay decays to exact zero.
        let mut settle = vec![0.0f32; 8_000 * 2];
        delay_m.render_stereo_f32(&mut settle);
        let mut tail = vec![0.0f32; 256 * 2];
        delay_m.render_stereo_f32(&mut tail);
        assert!(tail.iter().all(|&s| s == 0.0));

        // Room FDN reverb produces diffused stereo tail on both channels and decays cleanly.
        let mut room_m = SoftwareMixer::new(rate, 1.0, false);
        room_m.insert_pcm_clip("imp", impulse, rate);
        assert!(room_m.set_aux_effect(AuxEffectSpec::Room {
            room_size: 0.75,
            feedback: 0.6,
            damping_hz: 3_500.0,
            return_gain: 1.0,
            fade_secs: 0.0,
        }));
        assert!(room_m.set_bus_send(AudioBus::Sfx, 0.8, 0.0));
        room_m.trigger(&ev);

        let mut early = vec![0.0f32; 1_600 * 2];
        room_m.render_stereo_f32(&mut early);
        let mut mid = vec![0.0f32; 3_200 * 2];
        room_m.render_stereo_f32(&mut mid);
        let mut late = vec![0.0f32; 3_200 * 2];
        room_m.render_stereo_f32(&mut late);

        let early_l = channel_rms(&early, 0, 100);
        let early_r = channel_rms(&early, 1, 100);
        let mid_rms = channel_rms(&mid, 0, 0);
        let late_rms = channel_rms(&late, 0, 0);
        assert!(
            early_l > 0.005 && early_r > 0.002,
            "expected stereo diffusion in room tail: L={early_l} R={early_r}"
        );
        assert!(
            mid_rms > late_rms
                && early
                    .iter()
                    .chain(&mid)
                    .chain(&late)
                    .all(|s| s.is_finite() && (-1.0..=1.0).contains(s)),
            "expected bounded decaying room tail: mid={mid_rms} late={late_rms}"
        );
    }

    #[test]
    fn dynamic_music_transitions_ramping_continuity_and_bounds() {
        let rate = 8_000u32;
        let mut mixer = SoftwareMixer::new(rate, 1.0, false);
        // Track A = +0.5 constant, Track B = -0.5 constant, Ramp = 0..1 linear ramp.
        mixer.insert_pcm_clip("a", Arc::new(vec![0.5; 100]), rate);
        mixer.insert_pcm_clip("b", Arc::new(vec![-0.5; 100]), rate);
        let ramp_8k: Vec<f32> = (0..1000).map(|i| i as f32 / 1000.0).collect();
        let ramp_16k: Vec<f32> = (0..2000).map(|i| i as f32 / 2000.0).collect();
        mixer.insert_pcm_clip("ramp_a", Arc::new(ramp_8k), rate);
        mixer.insert_pcm_clip("ramp_b", Arc::new(ramp_16k), rate * 2);

        // 1. Equal-power crossfade from A (+0.5) to B (-0.5) over 80 frames (0.01s).
        let mut start_a = AudioEvent::one_shot(0, "a".into(), 1.0, 1.0);
        start_a.is_music = true;
        start_a.looping = true;
        mixer.trigger(&start_a);
        let mut pre = vec![0.0f32; 10 * 2];
        mixer.render_stereo_f32(&mut pre);
        let center_gain = stereo_pan_gains(0.0).0;
        assert!((pre[0] - 0.5 * center_gain).abs() < 1e-5);

        mixer.trigger(&AudioEvent::music_transition(
            0,
            MusicTransitionSpec {
                clip: "b".into(),
                volume: 1.0,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.01,
                mode: MusicTransitionMode::Crossfade,
                curve: MusicFadeCurve::EqualPower,
                continuity: MusicContinuity::Restart,
            },
        ));
        assert_eq!(mixer.active_voice_count(), 2);

        let mut xfade = vec![0.0f32; 84 * 2];
        mixer.render_stereo_f32(&mut xfade);
        // Frame 0: A=cos(0)=1, B=sin(0)=0 -> +0.5 * center_gain (zero discontinuity with pre!)
        assert!((xfade[0] - 0.5 * center_gain).abs() < 1e-5);
        // Midpoint frame 40: A=cos(pi/4), B=sin(pi/4) -> equal magnitude, opposite sign -> ~0.0
        assert!(xfade[40 * 2].abs() < 1e-5);
        // Frame 80+: A finished and reaped, B at full -0.5 * center_gain
        assert!((xfade[80 * 2] + 0.5 * center_gain).abs() < 1e-5);
        assert_eq!(mixer.active_voice_count(), 1);

        // 2. FadeOutIn over 0.02s (160 frames = 80 out + 80 in) from B (-0.5) to A (+0.5).
        mixer.trigger(&AudioEvent::music_transition(
            0,
            MusicTransitionSpec {
                clip: "a".into(),
                volume: 1.0,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.02,
                mode: MusicTransitionMode::FadeOutIn,
                curve: MusicFadeCurve::Linear,
                continuity: MusicContinuity::Restart,
            },
        ));
        let mut foi = vec![0.0f32; 164 * 2];
        mixer.render_stereo_f32(&mut foi);
        // First half (frames 0..80): strictly <= 0 (only outgoing B fading out)
        assert!(foi[..80 * 2].iter().step_by(2).all(|&s| s <= 1e-6));
        assert!((foi[40 * 2] + 0.25 * center_gain).abs() < 1e-5);
        // Crossover at frame 80: exact zero
        assert!(foi[80 * 2].abs() < 1e-6);
        // Second half (frames 81..160): strictly >= 0 (only incoming A fading in)
        assert!(foi[81 * 2..160 * 2].iter().step_by(2).all(|&s| s >= -1e-6));
        assert!((foi[120 * 2] - 0.25 * center_gain).abs() < 1e-5);
        assert!((foi[160 * 2] - 0.5 * center_gain).abs() < 1e-5);
        assert_eq!(mixer.active_voice_count(), 1);

        // 3. SyncTime continuity across different sample rates (8 kHz -> 16 kHz).
        mixer.clear_voices();
        mixer.trigger(&AudioEvent::music_transition(
            0,
            MusicTransitionSpec {
                clip: "ramp_a".into(),
                volume: 1.0,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.0,
                mode: MusicTransitionMode::Replace,
                curve: MusicFadeCurve::Linear,
                continuity: MusicContinuity::Restart,
            },
        ));
        let mut before_sync = vec![0.0f32; 250 * 2];
        mixer.render_stereo_f32(&mut before_sync);
        mixer.trigger(&AudioEvent::music_transition(
            0,
            MusicTransitionSpec {
                clip: "ramp_b".into(),
                volume: 1.0,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.0,
                mode: MusicTransitionMode::Replace,
                curve: MusicFadeCurve::Linear,
                continuity: MusicContinuity::SyncTime,
            },
        ));
        let mut after_sync = vec![0.0f32; 10 * 2];
        mixer.render_stereo_f32(&mut after_sync);
        let last_before = before_sync[249 * 2] / center_gain;
        let first_after = after_sync[0] / center_gain;
        assert!(
            (last_before - 0.249).abs() < 1e-4 && (first_after - 0.250).abs() < 1e-4,
            "expected seamless SyncTime continuity across sample rates: before={last_before} after={first_after}"
        );

        // 4. Mid-crossfade re-trigger continuity + bounded music voice cap.
        mixer.clear_voices();
        mixer.trigger(&start_a);
        let mut block = vec![0.0f32; 40 * 2];
        mixer.render_stereo_f32(&mut block);
        let before_retrig = block[39 * 2];
        mixer.trigger(&AudioEvent::music_transition(
            0,
            MusicTransitionSpec {
                clip: "b".into(),
                volume: 1.0,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.01,
                mode: MusicTransitionMode::Crossfade,
                curve: MusicFadeCurve::Linear,
                continuity: MusicContinuity::Restart,
            },
        ));
        mixer.render_stereo_f32(&mut block);
        let mid_val = block[39 * 2];
        mixer.trigger(&AudioEvent::music_transition(
            0,
            MusicTransitionSpec {
                clip: "a".into(),
                volume: 1.0,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.01,
                mode: MusicTransitionMode::Crossfade,
                curve: MusicFadeCurve::Linear,
                continuity: MusicContinuity::Restart,
            },
        ));
        let mut next_frame = [0.0f32; 2];
        mixer.render_stereo_f32(&mut next_frame);
        assert!(
            (next_frame[0] - mid_val).abs() < 0.02
                && (before_retrig - 0.5 * center_gain).abs() < 1e-5,
            "expected click-free mid-fade retrigger: mid={mid_val} next={}",
            next_frame[0]
        );

        for _ in 0..20 {
            mixer.trigger(&AudioEvent::music_transition(
                0,
                MusicTransitionSpec {
                    clip: "b".into(),
                    volume: 1.0,
                    looping: true,
                    pitch: 1.0,
                    fade_secs: 1.0,
                    mode: MusicTransitionMode::Crossfade,
                    curve: MusicFadeCurve::EqualPower,
                    continuity: MusicContinuity::Restart,
                },
            ));
        }
        assert!(
            mixer.active_voice_count() <= MAX_TRANSITION_MUSIC_VOICES,
            "music voice count exceeded bound: {}",
            mixer.active_voice_count()
        );
    }

    #[test]
    fn bus_volume_ramp_continuity_and_interruption() {
        let rate = 8_000u32;
        let mut mixer = SoftwareMixer::new(rate, 1.0, false);
        mixer.insert_pcm_clip("dc", Arc::new(vec![0.5; 16]), rate);
        let mut ev = AudioEvent::one_shot(0, "dc".into(), 1.0, 1.0);
        ev.pan = -1.0;
        ev.is_music = true;
        ev.looping = true;
        mixer.trigger(&ev);

        // Ramp Music volume 1.0 -> 0.2 over 80 frames (0.01s).
        assert!(mixer.set_bus_volume_ramp(AudioBus::Music, 0.2, 0.01));
        let mut first_half = vec![0.0f32; 40 * 2];
        mixer.render_stereo_f32(&mut first_half);
        assert!((first_half[0] - 0.5).abs() < 1e-6);
        assert!((first_half[20 * 2] - 0.4).abs() < 1e-5);

        // Interrupt at frame 40 (current gain = 0.6 -> sample = 0.3) back up to 1.0 over 80 frames.
        assert!(mixer.set_bus_volume_ramp(AudioBus::Music, 1.0, 0.01));
        let mut second = vec![0.0f32; 84 * 2];
        mixer.render_stereo_f32(&mut second);
        assert!((second[0] - 0.3).abs() < 1e-5);
        assert!((second[40 * 2] - 0.4).abs() < 1e-5);
        assert!((second[80 * 2] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn bad_inputs_silence_and_block_size_invariance() {
        let rate = 16_000u32;
        let mut mixer = SoftwareMixer::new(rate, 1.0, false);

        // Reject invalid specs without mutating state.
        assert!(!mixer.set_bus_volume_ramp(AudioBus::Sfx, f32::NAN, 0.0));
        assert!(!mixer.set_bus_volume_ramp(AudioBus::Sfx, 0.5, -0.1));
        assert!(!mixer.set_bus_volume_ramp(AudioBus::Sfx, 0.5, f32::INFINITY));
        assert!(!mixer.set_bus_volume_ramp(AudioBus::Sfx, 0.5, 61.0));
        assert_eq!(mixer.bus_volume(AudioBus::Sfx), 1.0);

        assert!(!mixer.set_bus_send(AudioBus::Master, 0.5, 0.0));
        assert!(!mixer.set_bus_send(AudioBus::Sfx, -0.1, 0.0));
        assert!(!mixer.set_bus_send(AudioBus::Sfx, 1.1, 0.0));
        assert!(!mixer.set_bus_send(AudioBus::Sfx, f32::NAN, 0.0));
        assert!(!mixer.set_bus_send(AudioBus::Sfx, 0.5, -1.0));
        assert_eq!(mixer.bus_send(AudioBus::Sfx), 0.0);

        for bad_filter in [
            BusFilterSpec::LowPass {
                cutoff_hz: 10.0,
                q: DEFAULT_FILTER_Q,
                mix: 1.0,
                fade_secs: 0.0,
            },
            BusFilterSpec::LowPass {
                cutoff_hz: f32::NAN,
                q: DEFAULT_FILTER_Q,
                mix: 1.0,
                fade_secs: 0.0,
            },
            BusFilterSpec::HighPass {
                cutoff_hz: 1_000.0,
                q: 0.1,
                mix: 1.0,
                fade_secs: 0.0,
            },
            BusFilterSpec::BandPass {
                cutoff_hz: 1_000.0,
                q: 1.0,
                mix: 1.5,
                fade_secs: 0.0,
            },
            BusFilterSpec::Off { fade_secs: -0.5 },
        ] {
            assert!(!mixer.set_bus_filter(AudioBus::Music, bad_filter));
        }

        for bad_aux in [
            AuxEffectSpec::Delay {
                delay_secs: 0.0,
                feedback: 0.3,
                damping_hz: 5_000.0,
                cross_feed: 0.2,
                return_gain: 1.0,
                fade_secs: 0.0,
            },
            AuxEffectSpec::Delay {
                delay_secs: 0.2,
                feedback: 0.95,
                damping_hz: 5_000.0,
                cross_feed: 0.2,
                return_gain: 1.0,
                fade_secs: 0.0,
            },
            AuxEffectSpec::Room {
                room_size: 3.0,
                feedback: 0.5,
                damping_hz: 5_000.0,
                return_gain: 1.0,
                fade_secs: 0.0,
            },
            AuxEffectSpec::Off {
                fade_secs: f32::INFINITY,
            },
        ] {
            assert!(!mixer.set_aux_effect(bad_aux));
        }

        assert!(
            !MusicTransitionSpec {
                clip: "".into(),
                volume: 0.6,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.5,
                mode: MusicTransitionMode::Crossfade,
                curve: MusicFadeCurve::EqualPower,
                continuity: MusicContinuity::Restart,
            }
            .validate()
        );

        // Silence with active filters and room reverb produces exact zero output.
        assert!(mixer.set_bus_filter(
            AudioBus::Master,
            BusFilterSpec::LowPass {
                cutoff_hz: 800.0,
                q: 2.0,
                mix: 1.0,
                fade_secs: 0.05,
            }
        ));
        assert!(mixer.set_aux_effect(AuxEffectSpec::Room {
            room_size: 1.2,
            feedback: 0.7,
            damping_hz: 4_000.0,
            return_gain: 1.0,
            fade_secs: 0.0,
        }));
        assert!(mixer.set_bus_send(AudioBus::Sfx, 0.8, 0.0));
        let mut silence = vec![99.0f32; 1_024 * 2];
        mixer.render_stereo_f32(&mut silence);
        assert!(silence.iter().all(|&s| s == 0.0));

        // Offline empty event list produces exact silence.
        let offline_silence = mix_events_stereo_pcm(rate, 1.0 / 60.0, 10, &[], &[], None).unwrap();
        assert!(!offline_silence.is_empty());
        assert!(offline_silence.iter().all(|&s| s == 0));

        // Block-size invariance: rendering in 1 large call vs uneven small chunks is bit-identical.
        let setup = || {
            let mut m = SoftwareMixer::new(rate, 0.85, true);
            let clips = vec![
                AudioClipDesc {
                    name: "lead".into(),
                    path: None,
                    frequency_hz: 440.0,
                    duration_secs: 0.5,
                    gain: 0.5,
                    stream: false,
                },
                AudioClipDesc {
                    name: "hit".into(),
                    path: None,
                    frequency_hz: 1_200.0,
                    duration_secs: 0.15,
                    gain: 0.6,
                    stream: false,
                },
            ];
            m.load_clips(&clips, None).unwrap();
            m.trigger(&AudioEvent::aux_effect(
                0,
                AuxEffectSpec::Room {
                    room_size: 1.0,
                    feedback: 0.55,
                    damping_hz: 4_000.0,
                    return_gain: 0.8,
                    fade_secs: 0.02,
                },
            ));
            m.trigger(&AudioEvent::bus_send(0, AudioBus::Sfx, 0.6, 0.02));
            m.trigger(&AudioEvent::bus_filter(
                0,
                AudioBus::Music,
                BusFilterSpec::LowPass {
                    cutoff_hz: 700.0,
                    q: 1.2,
                    mix: 1.0,
                    fade_secs: 0.05,
                },
            ));
            m.trigger(&AudioEvent::bus_volume_ramp(0, AudioBus::Music, 0.5, 0.04));
            m.trigger(&AudioEvent::music_transition(
                0,
                MusicTransitionSpec {
                    clip: "lead".into(),
                    volume: 0.8,
                    looping: true,
                    pitch: 1.0,
                    fade_secs: 0.03,
                    mode: MusicTransitionMode::Crossfade,
                    curve: MusicFadeCurve::EqualPower,
                    continuity: MusicContinuity::Restart,
                },
            ));
            m.trigger(&AudioEvent::one_shot(0, "hit".into(), 0.9, 1.1));
            m
        };

        let total_frames = 2_048usize;
        let mut single_call = vec![0.0f32; total_frames * 2];
        let mut m1 = setup();
        m1.render_stereo_f32(&mut single_call);

        let mut chunked = vec![0.0f32; total_frames * 2];
        let mut m2 = setup();
        let pattern = [1, 7, 13, 63, 128, 129, 255, 19, 44];
        let mut offset = 0usize;
        let mut p = 0;
        while offset < total_frames {
            let n = pattern[p % pattern.len()].min(total_frames - offset);
            m2.render_stereo_f32(&mut chunked[offset * 2..(offset + n) * 2]);
            offset += n;
            p += 1;
        }
        assert_eq!(single_call, chunked);
    }

    #[test]
    fn window_slice_preserves_settled_mixer_controls() {
        let filter = BusFilterSpec::LowPass {
            cutoff_hz: 600.0,
            q: DEFAULT_FILTER_Q,
            mix: 1.0,
            fade_secs: 0.5,
        };
        let aux = AuxEffectSpec::Delay {
            delay_secs: 0.2,
            feedback: 0.4,
            damping_hz: 5_000.0,
            cross_feed: 0.3,
            return_gain: 0.8,
            fade_secs: 0.25,
        };
        let events = vec![
            AudioEvent::bus_volume_ramp(0, AudioBus::Music, 0.4, 0.5),
            AudioEvent::bus_filter(2, AudioBus::Music, filter),
            AudioEvent::bus_send(3, AudioBus::Sfx, 0.5, 0.3),
            AudioEvent::aux_effect(4, aux),
            AudioEvent::one_shot(20, "hit".into(), 1.0, 1.0),
        ];

        // Window with no events returns empty.
        assert!(slice_audio_events_for_window(&events, 50, 80).is_empty());

        // Window [10, 30] carries settled controls at tick 0 with fade_secs=0 and shifts hit to tick 10.
        let sliced = slice_audio_events_for_window(&events, 10, 30);
        assert!(sliced.iter().any(|e| {
            e.tick == 0 && e.bus_change == Some((AudioBus::Music, 0.4)) && e.fade_secs == 0.0
        }));
        assert!(sliced.iter().any(|e| {
            e.tick == 0
                && e.mixer_command
                    == Some(AudioMixerCommand::BusFilter {
                        bus: AudioBus::Music,
                        spec: filter.without_fade(),
                    })
        }));
        assert!(sliced.iter().any(|e| {
            e.tick == 0
                && e.mixer_command
                    == Some(AudioMixerCommand::BusSend {
                        bus: AudioBus::Sfx,
                        level: 0.5,
                        fade_secs: 0.0,
                    })
        }));
        assert!(sliced.iter().any(|e| {
            e.tick == 0
                && e.mixer_command
                    == Some(AudioMixerCommand::AuxEffect {
                        spec: aux.without_fade(),
                    })
        }));
        assert!(sliced.iter().any(|e| e.tick == 10 && e.clip == "hit"));
    }

    #[test]
    fn audio_clip_desc_stream_serde_defaults_false_and_round_trips() {
        let legacy: AudioClipDesc =
            serde_json::from_str(r#"{"name":"hit","path":"hit.wav"}"#).unwrap();
        assert!(!legacy.stream);
        let legacy_json = serde_json::to_string(&legacy).unwrap();
        assert!(!legacy_json.contains("stream"));

        let streamed: AudioClipDesc =
            serde_json::from_str(r#"{"name":"bgm","path":"bgm.wav","stream":true}"#).unwrap();
        assert!(streamed.stream);
        let streamed_json = serde_json::to_string(&streamed).unwrap();
        assert!(streamed_json.contains("\"stream\":true"));
        let round_tripped: AudioClipDesc = serde_json::from_str(&streamed_json).unwrap();
        assert_eq!(round_tripped, streamed);
    }

    #[test]
    fn streaming_underrun_holds_position_decays_to_silence_and_resumes_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "kardyn_stream_underrun_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let rate = 16_000u32;
        let wav_path = dir.join("ramp.wav");
        let total_frames = 12_000usize;
        let raw: Vec<i16> = (0..total_frames)
            .map(|i| {
                let t = i as f32 / rate as f32;
                ((std::f32::consts::TAU * 320.0 * t).sin() * 18_000.0) as i16
            })
            .collect();
        write_wav_mono_i16(&wav_path, rate, &raw).unwrap();

        let clip = AudioClipDesc {
            name: "bgm".into(),
            path: Some("ramp.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.8,
            stream: true,
        };
        let cfg = StreamAudioConfig {
            max_active_streams: 2,
            ring_capacity_samples: 2_048,
            chunk_frames: 512,
            prime_frames: 0,
            resume_watermark_samples: 256,
        };
        let mut mixer = SoftwareMixer::new_streaming(rate, 1.0, false, cfg);
        mixer
            .load_clips(std::slice::from_ref(&clip), Some(&dir))
            .unwrap();

        let mut eager = SoftwareMixer::new(rate, 1.0, false);
        eager.load_clips(&[clip], Some(&dir)).unwrap();

        let mut ev = AudioEvent::one_shot(0, "bgm".into(), 1.0, 1.0);
        ev.is_music = true;
        ev.looping = true;
        ev.pan = -1.0;

        mixer.trigger(&ev);
        eager.trigger(&ev);
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));

        // Render initial buffered frames and verify exact PCM parity.
        let mut first_stream = vec![0.0f32; 512 * 2];
        let mut first_eager = vec![0.0f32; 512 * 2];
        mixer.render_stereo_f32(&mut first_stream);
        eager.render_stereo_f32(&mut first_eager);
        assert_eq!(first_stream, first_eager);

        // Pause the background worker and drain past the ring buffer to trigger deterministic underrun.
        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(true);

        let mut drained = vec![0.0f32; 4_096 * 2];
        mixer.render_stereo_f32(&mut drained);
        assert!(
            drained
                .iter()
                .all(|s| s.is_finite() && (-1.0..=1.0).contains(s))
        );
        let stats_under = mixer.stream_stats();
        assert!(stats_under.underrun_events >= 1);
        assert!(stats_under.underrun_frames > 0);
        assert_eq!(mixer.active_voice_count(), 1);
        assert_eq!(stats_under.active_streams, 1);

        // Additional render during underrun stays silent without dropping the voice.
        let mut silent_block = vec![99.0f32; 256 * 2];
        mixer.render_stereo_f32(&mut silent_block);
        assert!(silent_block.iter().all(|&s| s == 0.0));
        assert_eq!(mixer.active_voice_count(), 1);

        // Record exact held source frame position before resuming.
        let held_frames = mixer.voices[0].rendered_frames as usize;

        // Unpause worker, wait for buffer refill, and verify clean resume from the held frame.
        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(false);
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));

        let mut resumed = vec![0.0f32; 512 * 2];
        mixer.render_stereo_f32(&mut resumed);
        assert!(resumed.iter().any(|&s| s.abs() > 0.1));

        // Advance eager mixer to the exact held frame and check samples after the 64-frame micro-fade.
        let remaining_to_held = held_frames - 512;
        if remaining_to_held > 0 {
            let mut skip = vec![0.0f32; remaining_to_held * 2];
            eager.render_stereo_f32(&mut skip);
        }
        let mut expected_after = vec![0.0f32; 512 * 2];
        eager.render_stereo_f32(&mut expected_after);
        let ramp = stream::STREAM_UNDERRUN_RESUME_RAMP_FRAMES as usize;
        for f in ramp..512 {
            assert!(
                (resumed[f * 2] - expected_after[f * 2]).abs() < 1e-6,
                "post-underrun sample drift at frame {f}: got {} expected {}",
                resumed[f * 2],
                expected_after[f * 2]
            );
        }

        // Stopping a music stream with a fade during an active underrun still finishes and reaps it.
        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(true);
        let mut drain_again = vec![0.0f32; 4_096 * 2];
        mixer.render_stereo_f32(&mut drain_again);
        let mut stop_ev = AudioEvent::one_shot(1, String::new(), 0.0, 1.0);
        stop_ev.is_music = true;
        stop_ev.fade_secs = 0.02; // 320 frames
        mixer.trigger(&stop_ev);
        let mut stop_out = vec![0.0f32; 512 * 2];
        mixer.render_stereo_f32(&mut stop_out);
        assert_eq!(mixer.active_voice_count(), 0);
        assert_eq!(mixer.stream_stats().active_streams, 0);

        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_export_handles_stream_flagged_clips_deterministically() {
        let dir = std::env::temp_dir().join(format!(
            "kardyn_offline_stream_flag_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let rate = 16_000u32;
        let wav_path = dir.join("theme.wav");
        let raw: Vec<i16> = (0..4_000)
            .map(|i| ((i as f32 * 0.15).sin() * 14_000.0) as i16)
            .collect();
        write_wav_mono_i16(&wav_path, rate, &raw).unwrap();

        let eager_clip = AudioClipDesc {
            name: "theme".into(),
            path: Some("theme.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.6,
            stream: false,
        };
        let mut stream_clip = eager_clip.clone();
        stream_clip.stream = true;

        let mut ev = AudioEvent::one_shot(0, "theme".into(), 0.9, 1.0);
        ev.is_music = true;
        ev.looping = true;

        let a = mix_events_stereo_pcm(
            rate,
            1.0 / 50.0,
            20,
            &[eager_clip],
            &[ev.clone()],
            Some(&dir),
        )
        .unwrap();
        let b =
            mix_events_stereo_pcm(rate, 1.0 / 50.0, 20, &[stream_clip], &[ev], Some(&dir)).unwrap();
        assert_eq!(a, b);
        assert!(a.iter().any(|&s| s.abs() > 2_000));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn short_underrun_recovers_without_hard_drop_and_scene_reset_cancels_delayed_and_underrunning_streams()
     {
        let dir = std::env::temp_dir().join(format!(
            "kardyn_stream_short_underrun_reset_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let rate = 16_000u32;
        // Constant +0.5 DC-like waveform makes any discontinuity on short underrun resume obvious.
        let raw_dc: Vec<i16> = vec![16_384; 8_192];
        write_wav_mono_i16(dir.join("dc.wav"), rate, &raw_dc).unwrap();

        let clip = AudioClipDesc {
            name: "dc".into(),
            path: Some("dc.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 1.0,
            stream: true,
        };
        let cfg = StreamAudioConfig {
            max_active_streams: 4,
            ring_capacity_samples: 1_024,
            chunk_frames: 256,
            prime_frames: 0,
            resume_watermark_samples: 64,
        };
        let mut mixer = SoftwareMixer::new_streaming(rate, 1.0, false, cfg);
        mixer
            .load_clips(std::slice::from_ref(&clip), Some(&dir))
            .unwrap();

        let mut ev = AudioEvent::one_shot(0, "dc".into(), 1.0, 1.0);
        ev.is_music = true;
        ev.looping = true;
        ev.pan = -1.0;
        mixer.trigger(&ev);
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));

        // Pause worker and drain until we enter a very short underrun (~6 frames) where
        // last_output_sample is still significantly non-zero (~0.26).
        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(true);

        let mut prev_l = 0.0f32;
        let mut underrun_tail_l = 0.0f32;
        let mut single = [0.0f32; 2];
        let mut underrun_seen = 0usize;
        for _ in 0..2_048 {
            mixer.render_stereo_f32(&mut single);
            if mixer.stream_stats().underrun_events > 0 {
                underrun_seen += 1;
                underrun_tail_l = single[0];
                if underrun_seen >= 6 {
                    break;
                }
            } else {
                prev_l = single[0];
            }
        }
        assert_eq!(underrun_seen, 6);
        assert!(
            prev_l > 0.45 && underrun_tail_l > 0.15,
            "expected non-zero decayed sample after short underrun: prev={prev_l} tail={underrun_tail_l}"
        );

        // Resume worker and verify first resumed sample blends smoothly from underrun_tail_l
        // rather than dropping abruptly toward zero.
        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(false);
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));

        let mut resumed = vec![0.0f32; 128 * 2];
        mixer.render_stereo_f32(&mut resumed);
        let first_step = (resumed[0] - underrun_tail_l).abs();
        assert!(
            first_step < 0.05,
            "expected smooth resume from short underrun tail={underrun_tail_l} to first={}",
            resumed[0]
        );
        // After the 64-frame micro-ramp, output settles back to the exact steady +0.5 signal.
        assert!((resumed[80 * 2] - prev_l).abs() < 1e-5);

        // SceneReset during active underrun + delayed FadeOutIn transition cancels all stream slots.
        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(true);
        mixer.trigger(&AudioEvent::music_transition(
            1,
            MusicTransitionSpec {
                clip: "dc".into(),
                volume: 1.0,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.2,
                mode: MusicTransitionMode::FadeOutIn,
                curve: MusicFadeCurve::Linear,
                continuity: MusicContinuity::Restart,
            },
        ));
        assert_eq!(mixer.stream_stats().active_streams, 2);
        let mut drain = vec![0.0f32; 2_048 * 2];
        mixer.render_stereo_f32(&mut drain);

        mixer.trigger(&AudioEvent::scene_reset(2));
        assert_eq!(mixer.active_voice_count(), 0);
        assert_eq!(mixer.stream_stats().active_streams, 0);

        mixer
            .stream_engine
            .as_ref()
            .unwrap()
            .set_worker_paused_for_test(false);
        mixer.trigger(&ev);
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));
        let mut fresh = vec![0.0f32; 64 * 2];
        mixer.render_stereo_f32(&mut fresh);
        assert!((fresh[10 * 2] - prev_l).abs() < 1e-5);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn swap_prepared_clips_rejects_incompatible_stream_config_without_mutating_mixer() {
        let dir = std::env::temp_dir().join(format!(
            "kardyn_swap_incompatible_stream_cfg_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let rate = 16_000u32;
        let raw: Vec<i16> = (0..4_096)
            .map(|i| ((i as f32 * 0.1).sin() * 14_000.0) as i16)
            .collect();
        write_wav_mono_i16(dir.join("track.wav"), rate, &raw).unwrap();

        let stream_clip = AudioClipDesc {
            name: "stream_track".into(),
            path: Some("track.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.8,
            stream: true,
        };
        let initial_clip = AudioClipDesc {
            name: "initial".into(),
            path: None,
            frequency_hz: 330.0,
            duration_secs: 1.0,
            gain: 0.7,
            stream: false,
        };

        // 1. Fresh 6-slot streaming mixer must reject 1-slot prepared worker + clips before mutating.
        let one_slot_cfg = StreamAudioConfig {
            max_active_streams: 1,
            ..StreamAudioConfig::default()
        };
        let six_slot_cfg = StreamAudioConfig {
            max_active_streams: 6,
            ..StreamAudioConfig::default()
        };
        let mut six_slot_mixer = SoftwareMixer::new_streaming(rate, 1.0, false, six_slot_cfg);
        six_slot_mixer
            .load_clips(std::slice::from_ref(&initial_clip), Some(&dir))
            .unwrap();
        assert!(six_slot_mixer.set_bus_volume(AudioBus::Music, 0.45));
        let mut play_initial = AudioEvent::one_shot(0, "initial".into(), 1.0, 1.0);
        play_initial.is_music = true;
        play_initial.looping = true;
        six_slot_mixer.trigger(&play_initial);
        assert_eq!(six_slot_mixer.active_voice_count(), 1);

        let prepared_one_slot = SoftwareMixer::prepare_clips(
            std::slice::from_ref(&stream_clip),
            Some(&dir),
            Some(one_slot_cfg),
            true,
        )
        .unwrap();
        let err = six_slot_mixer
            .swap_prepared_clips(prepared_one_slot, true)
            .unwrap_err();
        assert!(matches!(err, AudioError::UnsupportedStream { .. }));

        // Previous clips, active voice, bus volume, and absence of pool remain intact.
        assert_eq!(six_slot_mixer.loaded_clip_count(), 1);
        assert_eq!(six_slot_mixer.active_voice_count(), 1);
        assert_eq!(six_slot_mixer.bus_volume(AudioBus::Music), 0.45);
        assert!(!six_slot_mixer.has_active_stream_pool());
        let mut out = [0.0f32; 128 * 2];
        six_slot_mixer.render_stereo_f32(&mut out);
        assert!(out.iter().any(|&s| s.abs() > 0.05));

        // Swapping with a matching 6-slot prepared set succeeds and handles 2 concurrent streams.
        let prepared_six_slot = SoftwareMixer::prepare_clips(
            std::slice::from_ref(&stream_clip),
            Some(&dir),
            Some(six_slot_cfg),
            true,
        )
        .unwrap();
        let mut cleanup = six_slot_mixer
            .swap_prepared_clips(prepared_six_slot, false)
            .unwrap();
        cleanup.finish();
        let mut s1 = AudioEvent::one_shot_on_bus(1, "stream_track".into(), 0.7, 1.0, AudioBus::Sfx);
        s1.looping = true;
        six_slot_mixer.trigger(&s1);
        six_slot_mixer.trigger(&s1);
        assert_eq!(six_slot_mixer.stream_stats().active_streams, 2);

        // 2. Non-streaming mixer must reject streamed prepared clips before mutating anything.
        let mut non_streaming = SoftwareMixer::new(rate, 1.0, false);
        non_streaming
            .load_clips(std::slice::from_ref(&initial_clip), Some(&dir))
            .unwrap();
        non_streaming.trigger(&play_initial);
        assert_eq!(non_streaming.active_voice_count(), 1);

        let prepared_streamed = SoftwareMixer::prepare_clips(
            std::slice::from_ref(&stream_clip),
            Some(&dir),
            Some(one_slot_cfg),
            true,
        )
        .unwrap();
        let err = non_streaming
            .swap_prepared_clips(prepared_streamed, true)
            .unwrap_err();
        assert!(matches!(err, AudioError::UnsupportedStream { .. }));
        assert_eq!(non_streaming.loaded_clip_count(), 1);
        assert_eq!(non_streaming.active_voice_count(), 1);
        let mut out_non_stream = [0.0f32; 128 * 2];
        non_streaming.render_stereo_f32(&mut out_non_stream);
        assert!(out_non_stream.iter().any(|&s| s.abs() > 0.05));

        drop(six_slot_mixer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
