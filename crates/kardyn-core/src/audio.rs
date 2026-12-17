//! Headless-safe deterministic audio clip definitions, WAV decoding, event log, and offline mixer.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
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
}

/// Decoded mono floating-point audio buffer.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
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
            let audio = decode_wav_file(&full)?;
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

/// Write mono 16-bit PCM samples as a standard RIFF WAV file.
pub fn write_wav_mono_i16(
    path: impl AsRef<Path>,
    sample_rate: u32,
    samples: &[i16],
) -> std::io::Result<()> {
    if let Some(parent) = path.as_ref().parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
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
    fn mixes_audio_events_deterministically_and_preserves_long_tail() {
        let clips = vec![AudioClipDesc {
            name: "long_bell".into(),
            path: None,
            frequency_hz: 520.0,
            duration_secs: 1.5,
            gain: 0.5,
        }];
        let events = vec![
            AudioEvent {
                tick: 60,
                clip: "long_bell".into(),
                volume: 1.0,
                pitch: 1.0,
            },
            AudioEvent {
                tick: 60,
                clip: "unknown_clip".into(),
                volume: 1.0,
                pitch: 1.0,
            },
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
        let events = vec![AudioEvent {
            tick: 0,
            clip: "beep".into(),
            volume: 1.0,
            pitch: 1.0,
        }];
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
}
