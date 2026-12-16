//! Headless-safe deterministic audio clip definitions, event log, and offline WAV mixer.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

/// Audio clip declaration in a scene file (synthesized tone or WAV asset reference).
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
}

/// Mix recorded [`AudioEvent`]s into mono 16-bit PCM samples for deterministic verification or WAV export.
pub fn mix_events_pcm(
    sample_rate: u32,
    fixed_dt: f32,
    total_ticks: u64,
    clips: &[AudioClipDesc],
    events: &[AudioEvent],
) -> Vec<i16> {
    let total_secs = (total_ticks as f64 * fixed_dt as f64).max(0.1) + 0.5;
    let total_samples = (total_secs * sample_rate as f64) as usize;
    let mut mix = vec![0.0f32; total_samples];

    let clip_map: HashMap<&str, &AudioClipDesc> = clips.iter().map(|c| (c.name.as_str(), c)).collect();

    for ev in events {
        let (freq, dur, gain) = match clip_map.get(ev.clip.as_str()) {
            Some(c) => (c.frequency_hz, c.duration_secs, c.gain),
            None => (440.0, 0.12, 0.25),
        };
        let start_sec = ev.tick as f64 * fixed_dt as f64;
        let start_idx = (start_sec * sample_rate as f64) as usize;
        let len_samples = ((dur as f64) * sample_rate as f64) as usize;
        let actual_freq = (freq * ev.pitch.clamp(0.25, 4.0)) as f64;
        let amp = (gain * ev.volume.clamp(0.0, 2.0)).clamp(0.0, 1.0);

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

    mix.into_iter()
        .map(|s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
        .collect()
}

/// Write mono 16-bit PCM samples as a standard RIFF WAV file.
pub fn write_wav_mono_i16(
    path: impl AsRef<Path>,
    sample_rate: u32,
    samples: &[i16],
) -> std::io::Result<()> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut f = std::fs::File::create(path)?;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_bytes).to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&1u16.to_le_bytes())?; // mono
    f.write_all(&sample_rate.to_le_bytes())?;
    f.write_all(&(sample_rate * 2).to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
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
    fn mixes_audio_events_deterministically() {
        let clips = vec![AudioClipDesc {
            name: "jump".into(),
            path: None,
            frequency_hz: 520.0,
            duration_secs: 0.1,
            gain: 0.5,
        }];
        let events = vec![AudioEvent {
            tick: 10,
            clip: "jump".into(),
            volume: 1.0,
            pitch: 1.0,
        }];
        let a = mix_events_pcm(22050, 1.0 / 60.0, 60, &clips, &events);
        let b = mix_events_pcm(22050, 1.0 / 60.0, 60, &clips, &events);
        assert_eq!(a, b);
        assert!(a.iter().any(|&s| s.abs() > 1000));
    }
}
