//! Headless-safe deterministic audio clip definitions, WAV/OGG decoding, bus volumes, event log, and offline mixer.

use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::Path;
use thiserror::Error;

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
}

/// Logical mixer bus for runtime volume scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioBus {
    Master,
    Sfx,
    Music,
}

impl AudioBus {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "master" => Some(Self::Master),
            "sfx" | "effects" => Some(Self::Sfx),
            "music" | "bgm" => Some(Self::Music),
            _ => None,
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
        }
    }
}

impl AudioBusVolumes {
    pub fn get(&self, bus: AudioBus) -> f32 {
        match bus {
            AudioBus::Master => self.master,
            AudioBus::Sfx => self.sfx,
            AudioBus::Music => self.music,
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
}

/// Audio clip declaration in a scene file (synthesized tone or PCM WAV asset).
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
}

fn zero_fade(seconds: &f32) -> bool {
    *seconds == 0.0
}

/// Gain at the next output frame, independent of clip pitch, cursor and loop count.
#[derive(Clone, Copy, Debug)]
pub struct MusicFade {
    from: f32,
    frames: u64,
    elapsed: u64,
    stopping: bool,
}

impl MusicFade {
    fn frames(seconds: f32, rate: u32) -> u64 {
        if seconds.is_finite() && seconds > 0.0 {
            (seconds * rate as f32).round().max(1.0) as u64
        } else {
            0
        }
    }

    pub fn new(seconds: f32, rate: u32) -> Self {
        Self {
            from: 0.0,
            frames: Self::frames(seconds, rate),
            elapsed: 0,
            stopping: false,
        }
    }

    pub fn stop(&mut self, seconds: f32, rate: u32) {
        self.from = self.gain();
        self.frames = Self::frames(seconds, rate);
        self.elapsed = 0;
        self.stopping = true;
    }

    pub fn finished(&self) -> bool {
        self.stopping && self.elapsed >= self.frames
    }

    fn gain(&self) -> f32 {
        if self.elapsed >= self.frames {
            return if self.stopping { 0.0 } else { 1.0 };
        }
        let t = (self.elapsed as f64 / self.frames as f64) as f32;
        if self.stopping {
            self.from * (1.0 - t)
        } else {
            t
        }
    }

    pub fn next_gain(&mut self) -> f32 {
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
        }
    }

    /// Construct a deterministic bus-volume control event.
    pub fn bus_volume(tick: u64, bus: AudioBus, volume: f32) -> Self {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 2.0)
        } else {
            1.0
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
            fade_secs: 0.0,
            bus_change: Some((bus, clamped)),
        }
    }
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

    let mut mono = Vec::new();
    match bits_per_sample {
        16 => {
            let frame_bytes = (channels as usize) * 2;
            if data.len() % frame_bytes != 0 {
                return Err(err("data chunk length is not aligned to 16-bit PCM frames"));
            }
            for frame in data.chunks_exact(frame_bytes) {
                let mut sum = 0.0f32;
                for ch in 0..channels as usize {
                    let s = i16::from_le_bytes([frame[ch * 2], frame[ch * 2 + 1]]);
                    sum += s as f32 / i16::MAX as f32;
                }
                mono.push(sum / channels as f32);
            }
        }
        8 => {
            let frame_bytes = channels as usize;
            if data.len() % frame_bytes != 0 {
                return Err(err("data chunk length is not aligned to 8-bit PCM frames"));
            }
            for frame in data.chunks_exact(frame_bytes) {
                let mut sum = 0.0f32;
                for &b in frame {
                    sum += (b as f32 - 128.0) / 128.0;
                }
                mono.push(sum / channels as f32);
            }
        }
        _ => return Err(err("only 8-bit and 16-bit PCM WAV files are supported")),
    }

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

/// Mix recorded [`AudioEvent`]s into interleaved stereo 16-bit PCM samples (`[L0, R0, L1, R1, ...]`).
///
/// Applies equal-power panning from [`AudioEvent::pan`] and renders looping music channel events
/// (`is_music == true`) until replaced, stopped (`clip == ""`), or the simulation duration ends.
pub fn mix_events_stereo_pcm(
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

    let sim_duration_secs = (total_ticks as f64 * fixed_dt as f64).max(0.1);
    let mut max_end_secs = sim_duration_secs;
    for ev in events {
        if ev.is_music {
            continue;
        }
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

    let total_frames = ((max_end_secs * sample_rate as f64).ceil() as usize).max(1);
    let mut mix_l = vec![0.0f32; total_frames];
    let mut mix_r = vec![0.0f32; total_frames];

    // Track bus volume timeline so master/sfx/music changes apply deterministically.
    let mut bus_timeline: Vec<(usize, AudioBus, f32)> = events
        .iter()
        .filter_map(|e| {
            let (bus, vol) = e.bus_change?;
            let frame = ((e.tick as f64 * fixed_dt as f64) * sample_rate as f64) as usize;
            Some((frame, bus, vol))
        })
        .collect();
    bus_timeline.sort_by_key(|(frame, _, _)| *frame);

    let bus_volumes_at = |frame_idx: usize| -> AudioBusVolumes {
        let mut vols = AudioBusVolumes::default();
        for &(f, bus, v) in &bus_timeline {
            if f > frame_idx {
                break;
            }
            vols.set(bus, v);
        }
        vols
    };

    // Collect music channel timeline so each track plays until replaced/stopped or sim end.
    let music_events: Vec<&AudioEvent> = events
        .iter()
        .filter(|e| e.is_music && e.bus_change.is_none())
        .collect();

    let mix_one = |mix_l: &mut [f32],
                   mix_r: &mut [f32],
                   ev: &AudioEvent,
                   clip: &AudioClipDesc,
                   start_idx: usize,
                   end_idx: usize,
                   mut stops: &[&AudioEvent]| {
        let looping = ev.is_music && ev.looping;
        let pitch = ev.pitch.clamp(0.25, 4.0) as f64;
        let base_amp = (clip.gain * ev.volume.clamp(0.0, 2.0)).clamp(0.0, 2.0);
        let (gl, gr) = stereo_pan_gains(ev.pan);
        let max_idx = end_idx.min(mix_l.len());
        if start_idx >= max_idx || base_amp <= 0.0 {
            return;
        }
        let mut current_bus = bus_volumes_at(start_idx);
        let mut next_bus_cursor = bus_timeline.partition_point(|&(f, _, _)| f <= start_idx);
        let mut fade = MusicFade::new(ev.fade_secs, sample_rate);
        let mut frame_gain = |frame_idx: usize| -> Option<f32> {
            while let Some(stop) = stops.first() {
                let stop_frame = (stop.tick as f64 * fixed_dt as f64 * sample_rate as f64) as usize;
                if stop_frame > frame_idx {
                    break;
                }
                fade.stop(stop.fade_secs, sample_rate);
                stops = &stops[1..];
            }
            if fade.finished() {
                return None;
            }
            while next_bus_cursor < bus_timeline.len()
                && bus_timeline[next_bus_cursor].0 <= frame_idx
            {
                let (_, b, v) = bus_timeline[next_bus_cursor];
                current_bus.set(b, v);
                next_bus_cursor += 1;
            }
            let gain = (base_amp * current_bus.effective_gain(ev.is_music)).clamp(0.0, 1.0);
            Some(if ev.is_music {
                gain * fade.next_gain()
            } else {
                gain
            })
        };
        if let Some(wav) = decoded_assets.get(clip.name.as_str()) {
            if wav.samples.is_empty() {
                return;
            }
            let ratio = (wav.sample_rate as f64 / sample_rate as f64) * pitch;
            let src_len = wav.samples.len() as f64;
            let one_len = (src_len / ratio).ceil() as usize;
            let render_len = if looping {
                max_idx - start_idx
            } else {
                one_len.min(max_idx - start_idx)
            };
            for i in 0..render_len {
                let idx = start_idx + i;
                let Some(amp) = frame_gain(idx) else { break };
                let mut src_pos = i as f64 * ratio;
                if looping {
                    src_pos %= src_len;
                }
                let s0 = src_pos.floor() as usize;
                let frac = (src_pos - s0 as f64) as f32;
                let a = wav.samples.get(s0).copied().unwrap_or(0.0);
                let next_idx = if looping {
                    (s0 + 1) % wav.samples.len()
                } else {
                    s0 + 1
                };
                let b = wav.samples.get(next_idx).copied().unwrap_or(a);
                let sample = (a + (b - a) * frac) * amp;
                mix_l[idx] += sample * gl;
                mix_r[idx] += sample * gr;
            }
        } else {
            let one_len = ((clip.duration_secs.max(0.01) as f64) * sample_rate as f64) as usize;
            let actual_freq = clip.frequency_hz as f64 * pitch;
            let render_len = if looping {
                max_idx - start_idx
            } else {
                one_len.min(max_idx - start_idx)
            };
            for i in 0..render_len {
                let idx = start_idx + i;
                let Some(amp) = frame_gain(idx) else { break };
                let phase_i = if looping { i % one_len.max(1) } else { i };
                let t = phase_i as f64 / sample_rate as f64;
                let env = if looping {
                    1.0
                } else {
                    1.0 - (phase_i as f32 / one_len.max(1) as f32)
                };
                let sample = (std::f64::consts::TAU * actual_freq * t).sin() as f32 * amp * env;
                mix_l[idx] += sample * gl;
                mix_r[idx] += sample * gr;
            }
        }
    };

    for ev in events
        .iter()
        .filter(|e| !e.is_music && e.bus_change.is_none())
    {
        let Some(clip) = clip_map.get(ev.clip.as_str()) else {
            continue;
        };
        let start_idx = ((ev.tick as f64 * fixed_dt as f64) * sample_rate as f64) as usize;
        mix_one(
            &mut mix_l,
            &mut mix_r,
            ev,
            clip,
            start_idx,
            total_frames,
            &[],
        );
    }

    let sim_end_frame =
        ((sim_duration_secs * sample_rate as f64).ceil() as usize).min(total_frames);
    for (i, ev) in music_events.iter().enumerate() {
        if ev.clip.is_empty() {
            continue;
        }
        let Some(clip) = clip_map.get(ev.clip.as_str()) else {
            continue;
        };
        let start_idx = ((ev.tick as f64 * fixed_dt as f64) * sample_rate as f64) as usize;
        let rest = &music_events[i + 1..];
        let stops = rest.iter().take_while(|e| e.clip.is_empty()).count();
        let end_idx = rest
            .get(stops)
            .map(|next| (next.tick as f64 * fixed_dt as f64 * sample_rate as f64) as usize)
            .unwrap_or(sim_end_frame)
            .min(sim_end_frame);
        mix_one(
            &mut mix_l,
            &mut mix_r,
            ev,
            clip,
            start_idx,
            end_idx,
            &rest[..stops],
        );
    }

    let mut interleaved = Vec::with_capacity(total_frames * 2);
    for (l, r) in mix_l.into_iter().zip(mix_r) {
        interleaved.push((l.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
        interleaved.push((r.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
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
}
