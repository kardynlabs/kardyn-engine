//! Real-time polyphonic software audio mixer and non-blocking OS audio output sink.
//!
//! [`LiveAudioMixer`] is platform-independent (including `wasm32-unknown-unknown`) and renders
//! PCM sample blocks from pre-loaded WAV assets or declared synthesized clips.
//! [`LiveAudioSink`] streams blocks on a dedicated thread to PipeWire/PulseAudio or ALSA on Linux,
//! CoreAudio on macOS, or WASAPI on Windows, degrading cleanly to a silent no-op sink on
//! headless/CI hosts without an audio output device.

use kardyn_core::audio::MusicFade;
use kardyn_core::{
    AudioBus, AudioBusVolumes, AudioClipDesc, AudioError, AudioEvent, decode_audio_file,
    stereo_pan_gains,
};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use thiserror::Error;

pub const DEFAULT_LIVE_SAMPLE_RATE: u32 = 44_100;
pub const DEFAULT_MAX_VOICES: usize = 64;
#[cfg(target_os = "linux")]
const BLOCK_FRAMES: usize = 512;

#[derive(Debug, Error)]
pub enum LiveAudioError {
    #[error("audio asset error: {0}")]
    Asset(#[from] AudioError),
}

/// Active OS audio output backend chosen by [`LiveAudioSink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioBackendKind {
    PulseSimple,
    Alsa,
    CoreAudio,
    Wasapi,
    Null,
}

#[derive(Debug, Clone)]
struct Voice {
    samples: Arc<Vec<f32>>,
    pos: f64,
    step: f64,
    gain_l: f32,
    gain_r: f32,
    looping: bool,
    is_music: bool,
    fade: MusicFade,
}

/// Pure-Rust real-time polyphonic software mixer with linear resampling and soft limiting.
#[derive(Debug)]
pub struct LiveAudioMixer {
    sample_rate: u32,
    max_voices: usize,
    clips: HashMap<String, Arc<Vec<f32>>>,
    voices: Vec<Voice>,
    master_gain: f32,
    bus_volumes: AudioBusVolumes,
}

impl LiveAudioMixer {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(8_000),
            max_voices: DEFAULT_MAX_VOICES,
            clips: HashMap::new(),
            voices: Vec::new(),
            master_gain: 0.85,
            bus_volumes: AudioBusVolumes::default(),
        }
    }

    pub fn set_bus_volume(&mut self, bus: AudioBus, volume: f32) -> bool {
        self.bus_volumes.set(bus, volume)
    }

    pub fn bus_volume(&self, bus: AudioBus) -> f32 {
        self.bus_volumes.get(bus)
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

    pub fn clear_voices(&mut self) {
        self.voices.clear();
    }

    /// Decode and pre-load all declared scene audio clips at `self.sample_rate`.
    /// Replaces any previously loaded clip table and clears active voices.
    pub fn load_clips(
        &mut self,
        clips: &[AudioClipDesc],
        asset_root: Option<&Path>,
    ) -> Result<(), LiveAudioError> {
        let mut loaded = HashMap::with_capacity(clips.len());
        for clip in clips {
            let pcm = if let Some(rel) = &clip.path {
                let full = match asset_root {
                    Some(root) => root.join(rel),
                    None => Path::new(rel).to_path_buf(),
                };
                let decoded = decode_audio_file(&full)?;
                let mut resampled =
                    resample_linear(&decoded.samples, decoded.sample_rate, self.sample_rate);
                let gain = clip.gain.clamp(0.0, 4.0);
                for s in &mut resampled {
                    *s *= gain;
                }
                resampled
            } else {
                synthesize_tone_f32(
                    self.sample_rate,
                    clip.frequency_hz,
                    clip.duration_secs,
                    clip.gain.clamp(0.0, 4.0),
                )
            };
            loaded.insert(clip.name.clone(), Arc::new(pcm));
        }
        self.clips = loaded;
        self.voices.clear();
        Ok(())
    }

    /// Trigger a declared audio clip (one-shot spatial/centered SFX or looping music channel).
    /// Unknown clip names and non-positive volumes are ignored; `is_music` with an empty clip stops music.
    pub fn trigger(&mut self, event: &AudioEvent) {
        if let Some((bus, volume)) = event.bus_change {
            self.bus_volumes.set(bus, volume);
            return;
        }
        if event.is_music {
            if event.clip.is_empty() {
                self.voices.retain_mut(|v| {
                    if !v.is_music {
                        return true;
                    }
                    v.fade.stop(event.fade_secs, self.sample_rate);
                    !v.fade.finished()
                });
                return;
            }
            self.voices.retain(|v| !v.is_music);
        }
        let Some(samples) = self.clips.get(&event.clip) else {
            return;
        };
        if samples.is_empty() || !event.volume.is_finite() || event.volume <= 0.0 {
            return;
        }
        let gain = event.volume.clamp(0.0, 2.0);
        let (pl, pr) = stereo_pan_gains(event.pan);
        let pitch = if event.pitch.is_finite() && event.pitch > 0.0 {
            event.pitch.clamp(0.125, 8.0) as f64
        } else {
            1.0
        };
        if self.voices.len() >= self.max_voices {
            if let Some(pos) = self.voices.iter().position(|v| !v.is_music) {
                self.voices.remove(pos);
            } else {
                self.voices.remove(0);
            }
        }
        self.voices.push(Voice {
            samples: samples.clone(),
            pos: 0.0,
            step: pitch,
            gain_l: gain * pl,
            gain_r: gain * pr,
            looping: event.looping,
            is_music: event.is_music,
            fade: MusicFade::new(event.fade_secs, self.sample_rate),
        });
    }

    /// Mix active voices into an interleaved stereo `f32` buffer (`[L0, R0, L1, R1, ...]`) in `[-1.0, 1.0]`.
    pub fn render_stereo_f32(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        if self.voices.is_empty() || out.len() < 2 {
            return;
        }
        let frames = out.len() / 2;

        let mut i = 0;
        while i < self.voices.len() {
            let v = &mut self.voices[i];
            let bus_gain = self.bus_volumes.effective_gain(v.is_music);
            let len = v.samples.len();
            let mut finished = false;

            for f in 0..frames {
                if v.looping {
                    v.pos %= len as f64;
                }
                let idx = v.pos as usize;
                if idx >= len {
                    finished = true;
                    break;
                }
                let frac = (v.pos - idx as f64) as f32;
                let s0 = v.samples[idx];
                let s1 = if idx + 1 < len {
                    v.samples[idx + 1]
                } else if v.looping {
                    v.samples[0]
                } else {
                    0.0
                };
                let mut sample = (s0 + (s1 - s0) * frac) * bus_gain;
                if v.is_music {
                    sample *= v.fade.next_gain();
                }
                out[f * 2] += sample * v.gain_l;
                out[f * 2 + 1] += sample * v.gain_r;
                v.pos += v.step;
                if v.fade.finished() {
                    break;
                }
            }

            if v.fade.finished() || (!v.looping && (finished || (v.pos as usize) >= len)) {
                self.voices.swap_remove(i);
            } else {
                i += 1;
            }
        }

        for sample in out.iter_mut() {
            let scaled = *sample * self.master_gain;
            *sample = if scaled.abs() > 0.95 {
                scaled.tanh()
            } else {
                scaled
            };
        }
    }

    /// Mix active voices directly into an interleaved stereo 16-bit signed PCM buffer (`[L0, R0, ...]`).
    pub fn render_stereo_i16(&mut self, out: &mut [i16]) {
        let mut f32_buf = vec![0.0f32; out.len()];
        self.render_stereo_f32(&mut f32_buf);
        for (dst, src) in out.iter_mut().zip(f32_buf) {
            *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        }
    }

    /// Mix active voices into a mono `f32` output buffer in `[-1.0, 1.0]`.
    pub fn render_mono_f32(&mut self, out: &mut [f32]) {
        let mut stereo = vec![0.0f32; out.len() * 2];
        self.render_stereo_f32(&mut stereo);
        for (i, dst) in out.iter_mut().enumerate() {
            let sum = (stereo[i * 2] + stereo[i * 2 + 1]) * 0.707_106_77;
            *dst = if sum.abs() > 0.95 { sum.tanh() } else { sum };
        }
    }

    /// Mix active voices directly into a mono 16-bit signed PCM buffer.
    pub fn render_mono_i16(&mut self, out: &mut [i16]) {
        let mut f32_buf = vec![0.0f32; out.len()];
        self.render_mono_f32(&mut f32_buf);
        for (dst, src) in out.iter_mut().zip(f32_buf) {
            *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        }
    }
}

fn resample_linear(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == 0 || dst_rate == 0 || src_rate == dst_rate {
        return samples.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((samples.len() as f64) / ratio).ceil().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos as usize;
        if idx >= samples.len() {
            break;
        }
        let frac = (src_pos - idx as f64) as f32;
        let s0 = samples[idx];
        let s1 = if idx + 1 < samples.len() {
            samples[idx + 1]
        } else {
            s0
        };
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

fn synthesize_tone_f32(sample_rate: u32, freq_hz: f32, duration_secs: f32, gain: f32) -> Vec<f32> {
    let total = ((duration_secs.max(0.01) * sample_rate as f32).round() as usize).max(1);
    let mut out = Vec::with_capacity(total);
    let attack = (total / 12).max(1);
    for i in 0..total {
        let t = i as f32 / sample_rate as f32;
        let env = if i < attack {
            i as f32 / attack as f32
        } else {
            1.0 - (i - attack) as f32 / (total - attack).max(1) as f32
        };
        let wave = (std::f32::consts::TAU * freq_hz * t).sin();
        out.push(wave * env * gain);
    }
    out
}

/// Real-time background OS audio playback sink for interactive sessions.
pub struct LiveAudioSink {
    mixer: Arc<Mutex<LiveAudioMixer>>,
    backend: AudioBackendKind,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl LiveAudioSink {
    /// Start a live audio sink for the given clips.
    /// If `muted` is true or no OS audio device is available, starts cleanly in silent `Null` mode.
    pub fn start(clips: &[AudioClipDesc], asset_root: Option<&Path>, muted: bool) -> Self {
        let sample_rate = if muted {
            DEFAULT_LIVE_SAMPLE_RATE
        } else {
            preferred_platform_sample_rate()
        };
        let mut mixer = LiveAudioMixer::new(sample_rate);
        if let Err(err) = mixer.load_clips(clips, asset_root) {
            eprintln!("[audio] warning loading clips: {err}");
        }
        let mixer = Arc::new(Mutex::new(mixer));
        let stop_flag = Arc::new(AtomicBool::new(false));

        if muted {
            return Self {
                mixer,
                backend: AudioBackendKind::Null,
                stop_flag,
                worker: None,
            };
        }

        let (backend, worker) = spawn_platform_backend(mixer.clone(), stop_flag.clone());
        Self {
            mixer,
            backend,
            stop_flag,
            worker,
        }
    }

    pub fn backend(&self) -> AudioBackendKind {
        self.backend
    }

    pub fn push_events(&self, events: &[AudioEvent]) {
        if events.is_empty() {
            return;
        }
        if let Ok(mut mixer) = self.mixer.lock() {
            for ev in events {
                mixer.trigger(ev);
            }
        }
    }

    pub fn reload_clips(&self, clips: &[AudioClipDesc], asset_root: Option<&Path>) {
        if let Ok(mut mixer) = self.mixer.lock()
            && let Err(err) = mixer.load_clips(clips, asset_root)
        {
            eprintln!("[audio] warning reloading clips: {err}");
        }
    }

    pub fn clear_voices(&self) {
        if let Ok(mut mixer) = self.mixer.lock() {
            mixer.clear_voices();
        }
    }

    pub fn active_voice_count(&self) -> usize {
        self.mixer
            .lock()
            .map(|m| m.active_voice_count())
            .unwrap_or(0)
    }
}

impl Drop for LiveAudioSink {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn preferred_platform_sample_rate() -> u32 {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host()
        .default_output_device()
        .and_then(|dev| dev.default_output_config().ok())
        .map(|cfg| cfg.sample_rate().max(8_000))
        .unwrap_or(DEFAULT_LIVE_SAMPLE_RATE)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn preferred_platform_sample_rate() -> u32 {
    DEFAULT_LIVE_SAMPLE_RATE
}

/// Mix stereo `f32` frames from `mixer` into an arbitrary interleaved channel buffer (`1`, `2`, or Nch).
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn write_interleaved_from_mixer<T: Copy>(
    mixer: &Arc<Mutex<LiveAudioMixer>>,
    stereo_scratch: &mut Vec<f32>,
    out: &mut [T],
    channels: usize,
    zero: T,
    convert: impl Fn(f32) -> T,
) {
    if channels == 0 || out.is_empty() {
        return;
    }
    let frames = out.len() / channels;
    let needed = frames * 2;
    if stereo_scratch.len() != needed {
        stereo_scratch.resize(needed, 0.0);
    }
    if let Ok(mut m) = mixer.lock() {
        m.render_stereo_f32(stereo_scratch);
    } else {
        stereo_scratch.fill(0.0);
    }
    if channels == 1 {
        for (f, dst) in out.iter_mut().take(frames).enumerate() {
            let sum = (stereo_scratch[f * 2] + stereo_scratch[f * 2 + 1]) * 0.707_106_77;
            let mono = if sum.abs() > 0.95 { sum.tanh() } else { sum };
            *dst = convert(mono.clamp(-1.0, 1.0));
        }
    } else {
        for (f, frame) in out.chunks_exact_mut(channels).enumerate() {
            frame[0] = convert(stereo_scratch[f * 2].clamp(-1.0, 1.0));
            frame[1] = convert(stereo_scratch[f * 2 + 1].clamp(-1.0, 1.0));
            for extra in &mut frame[2..] {
                *extra = zero;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn spawn_platform_backend(
    mixer: Arc<Mutex<LiveAudioMixer>>,
    stop_flag: Arc<AtomicBool>,
) -> (AudioBackendKind, Option<JoinHandle<()>>) {
    use std::sync::mpsc;

    let (tx, rx) = mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("kardyn-audio".to_string())
        .spawn(move || {
            if let Some(pa) = linux_pulse::PulseOutput::try_open(DEFAULT_LIVE_SAMPLE_RATE) {
                let _ = tx.send(AudioBackendKind::PulseSimple);
                let mut pcm = [0i16; BLOCK_FRAMES * 2];
                while !stop_flag.load(Ordering::Relaxed) {
                    if let Ok(mut m) = mixer.lock() {
                        m.render_stereo_i16(&mut pcm);
                    } else {
                        pcm.fill(0);
                    }
                    if !pa.write_i16(&pcm) {
                        break;
                    }
                }
                return;
            }

            if let Some(alsa) = linux_alsa::AlsaOutput::try_open(DEFAULT_LIVE_SAMPLE_RATE) {
                let _ = tx.send(AudioBackendKind::Alsa);
                let mut pcm = [0i16; BLOCK_FRAMES * 2];
                while !stop_flag.load(Ordering::Relaxed) {
                    if let Ok(mut m) = mixer.lock() {
                        m.render_stereo_i16(&mut pcm);
                    } else {
                        pcm.fill(0);
                    }
                    if !alsa.write_stereo_i16(&pcm) {
                        break;
                    }
                }
                return;
            }

            let _ = tx.send(AudioBackendKind::Null);
        });

    match handle {
        Ok(join) => match rx.recv() {
            Ok(AudioBackendKind::Null) | Err(_) => {
                let _ = join.join();
                (AudioBackendKind::Null, None)
            }
            Ok(kind) => (kind, Some(join)),
        },
        Err(_) => (AudioBackendKind::Null, None),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn spawn_platform_backend(
    mixer: Arc<Mutex<LiveAudioMixer>>,
    stop_flag: Arc<AtomicBool>,
) -> (AudioBackendKind, Option<JoinHandle<()>>) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};
    use std::sync::mpsc;

    fn build_typed_stream<T>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        mixer: Arc<Mutex<LiveAudioMixer>>,
    ) -> Result<cpal::Stream, cpal::Error>
    where
        T: SizedSample + FromSample<f32>,
    {
        let channels = config.channels as usize;
        let mut scratch = Vec::<f32>::new();
        let err_fn = |err: cpal::Error| {
            eprintln!("[audio] stream error: {err}");
        };
        device.build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                write_interleaved_from_mixer(
                    &mixer,
                    &mut scratch,
                    data,
                    channels,
                    T::EQUILIBRIUM,
                    T::from_sample,
                );
            },
            err_fn,
            None,
        )
    }

    let (tx, rx) = mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("kardyn-audio".to_string())
        .spawn(move || {
            let host = cpal::default_host();
            let Some(device) = host.default_output_device() else {
                let _ = tx.send(AudioBackendKind::Null);
                return;
            };
            let Ok(supported) = device.default_output_config() else {
                let _ = tx.send(AudioBackendKind::Null);
                return;
            };
            let format = supported.sample_format();
            let config = supported.config();
            let stream_result = match format {
                SampleFormat::F32 => build_typed_stream::<f32>(&device, config, mixer),
                SampleFormat::I16 => build_typed_stream::<i16>(&device, config, mixer),
                SampleFormat::U16 => build_typed_stream::<u16>(&device, config, mixer),
                SampleFormat::I32 => build_typed_stream::<i32>(&device, config, mixer),
                SampleFormat::F64 => build_typed_stream::<f64>(&device, config, mixer),
                _ => {
                    let _ = tx.send(AudioBackendKind::Null);
                    return;
                }
            };
            let Ok(stream) = stream_result else {
                let _ = tx.send(AudioBackendKind::Null);
                return;
            };
            if stream.play().is_err() {
                let _ = tx.send(AudioBackendKind::Null);
                return;
            }
            #[cfg(target_os = "macos")]
            let kind = AudioBackendKind::CoreAudio;
            #[cfg(target_os = "windows")]
            let kind = AudioBackendKind::Wasapi;
            let _ = tx.send(kind);

            while !stop_flag.load(Ordering::Acquire) {
                std::thread::park();
            }
            drop(stream);
        });

    match handle {
        Ok(join) => match rx.recv() {
            Ok(AudioBackendKind::Null) | Err(_) => {
                let _ = join.join();
                (AudioBackendKind::Null, None)
            }
            Ok(kind) => (kind, Some(join)),
        },
        Err(_) => (AudioBackendKind::Null, None),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn spawn_platform_backend(
    _mixer: Arc<Mutex<LiveAudioMixer>>,
    _stop_flag: Arc<AtomicBool>,
) -> (AudioBackendKind, Option<JoinHandle<()>>) {
    (AudioBackendKind::Null, None)
}

#[cfg(target_os = "linux")]
mod linux_pulse {
    use super::BLOCK_FRAMES;
    use libloading::Library;
    use std::ffi::{CString, c_char, c_int, c_void};

    const PA_SAMPLE_S16LE: c_int = 3;
    const PA_STREAM_PLAYBACK: c_int = 1;

    #[repr(C)]
    struct PaSampleSpec {
        format: c_int,
        rate: u32,
        channels: u8,
    }

    #[repr(C)]
    struct PaBufferAttr {
        maxlength: u32,
        tlength: u32,
        prebuf: u32,
        minreq: u32,
        fragsize: u32,
    }

    type PaSimpleNewFn = unsafe extern "C" fn(
        server: *const c_char,
        name: *const c_char,
        dir: c_int,
        dev: *const c_char,
        stream_name: *const c_char,
        ss: *const PaSampleSpec,
        map: *const c_void,
        attr: *const PaBufferAttr,
        error: *mut c_int,
    ) -> *mut c_void;

    type PaSimpleWriteFn = unsafe extern "C" fn(
        s: *mut c_void,
        data: *const c_void,
        bytes: usize,
        error: *mut c_int,
    ) -> c_int;

    type PaSimpleFreeFn = unsafe extern "C" fn(s: *mut c_void);

    pub(super) struct PulseOutput {
        _lib: Library,
        handle: *mut c_void,
        write_fn: PaSimpleWriteFn,
        free_fn: PaSimpleFreeFn,
    }

    impl PulseOutput {
        pub(super) fn try_open(sample_rate: u32) -> Option<Self> {
            unsafe {
                let lib = Library::new("libpulse-simple.so.0").ok()?;
                let new_fn: PaSimpleNewFn = *lib.get(b"pa_simple_new\0").ok()?;
                let write_fn: PaSimpleWriteFn = *lib.get(b"pa_simple_write\0").ok()?;
                let free_fn: PaSimpleFreeFn = *lib.get(b"pa_simple_free\0").ok()?;

                let app = CString::new("kardyn").ok()?;
                let stream = CString::new("gameplay").ok()?;
                let spec = PaSampleSpec {
                    format: PA_SAMPLE_S16LE,
                    rate: sample_rate,
                    channels: 2,
                };
                let target_bytes = (BLOCK_FRAMES * 2 * 2 * 2) as u32;
                let attr = PaBufferAttr {
                    maxlength: u32::MAX,
                    tlength: target_bytes,
                    prebuf: u32::MAX,
                    minreq: u32::MAX,
                    fragsize: u32::MAX,
                };
                let mut err: c_int = 0;
                let handle = new_fn(
                    std::ptr::null(),
                    app.as_ptr(),
                    PA_STREAM_PLAYBACK,
                    std::ptr::null(),
                    stream.as_ptr(),
                    &spec,
                    std::ptr::null(),
                    &attr,
                    &mut err,
                );
                if handle.is_null() {
                    return None;
                }
                Some(Self {
                    _lib: lib,
                    handle,
                    write_fn,
                    free_fn,
                })
            }
        }

        pub(super) fn write_i16(&self, pcm: &[i16]) -> bool {
            let mut err: c_int = 0;
            let bytes = std::mem::size_of_val(pcm);
            let rc = unsafe { (self.write_fn)(self.handle, pcm.as_ptr().cast(), bytes, &mut err) };
            rc >= 0
        }
    }

    impl Drop for PulseOutput {
        fn drop(&mut self) {
            unsafe {
                (self.free_fn)(self.handle);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_alsa {
    use libloading::Library;
    use std::ffi::{CString, c_char, c_int, c_long, c_uint, c_ulong, c_void};

    const SND_PCM_STREAM_PLAYBACK: c_int = 0;
    const SND_PCM_FORMAT_S16_LE: c_int = 2;
    const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;

    type SndPcmOpenFn = unsafe extern "C" fn(
        pcmp: *mut *mut c_void,
        name: *const c_char,
        stream: c_int,
        mode: c_int,
    ) -> c_int;

    type SndPcmSetParamsFn = unsafe extern "C" fn(
        pcm: *mut c_void,
        format: c_int,
        access: c_int,
        channels: c_uint,
        rate: c_uint,
        soft_resample: c_int,
        latency: c_uint,
    ) -> c_int;

    type SndPcmWriteiFn =
        unsafe extern "C" fn(pcm: *mut c_void, buffer: *const c_void, size: c_ulong) -> c_long;

    type SndPcmRecoverFn =
        unsafe extern "C" fn(pcm: *mut c_void, err: c_int, silent: c_int) -> c_int;

    type SndPcmCloseFn = unsafe extern "C" fn(pcm: *mut c_void) -> c_int;

    pub(super) struct AlsaOutput {
        _lib: Library,
        handle: *mut c_void,
        writei_fn: SndPcmWriteiFn,
        recover_fn: SndPcmRecoverFn,
        close_fn: SndPcmCloseFn,
    }

    impl AlsaOutput {
        pub(super) fn try_open(sample_rate: u32) -> Option<Self> {
            unsafe {
                let lib = Library::new("libasound.so.2").ok()?;
                let open_fn: SndPcmOpenFn = *lib.get(b"snd_pcm_open\0").ok()?;
                let set_params_fn: SndPcmSetParamsFn = *lib.get(b"snd_pcm_set_params\0").ok()?;
                let writei_fn: SndPcmWriteiFn = *lib.get(b"snd_pcm_writei\0").ok()?;
                let recover_fn: SndPcmRecoverFn = *lib.get(b"snd_pcm_recover\0").ok()?;
                let close_fn: SndPcmCloseFn = *lib.get(b"snd_pcm_close\0").ok()?;

                let dev = CString::new("default").ok()?;
                let mut handle: *mut c_void = std::ptr::null_mut();
                if open_fn(&mut handle, dev.as_ptr(), SND_PCM_STREAM_PLAYBACK, 0) < 0
                    || handle.is_null()
                {
                    return None;
                }
                if set_params_fn(
                    handle,
                    SND_PCM_FORMAT_S16_LE,
                    SND_PCM_ACCESS_RW_INTERLEAVED,
                    2,
                    sample_rate,
                    1,
                    40_000,
                ) < 0
                {
                    close_fn(handle);
                    return None;
                }
                Some(Self {
                    _lib: lib,
                    handle,
                    writei_fn,
                    recover_fn,
                    close_fn,
                })
            }
        }

        pub(super) fn write_stereo_i16(&self, pcm: &[i16]) -> bool {
            let total_frames = pcm.len() / 2;
            let mut offset_frames = 0usize;
            while offset_frames < total_frames {
                let slice = &pcm[offset_frames * 2..];
                let remaining = total_frames - offset_frames;
                let frames = unsafe {
                    (self.writei_fn)(self.handle, slice.as_ptr().cast(), remaining as c_ulong)
                };
                if frames < 0 {
                    let rec = unsafe { (self.recover_fn)(self.handle, frames as c_int, 1) };
                    if rec < 0 {
                        return false;
                    }
                } else {
                    offset_frames += frames as usize;
                }
            }
            true
        }
    }

    impl Drop for AlsaOutput {
        fn drop(&mut self) {
            unsafe {
                (self.close_fn)(self.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::write_wav_mono_i16;

    #[test]
    fn music_envelope_counts_output_frames_across_loops_blocks_and_stops() {
        let mut mixer = LiveAudioMixer::new(8000);
        mixer.clips.insert("test".into(), Arc::new(vec![0.5; 3]));
        let mut music = AudioEvent::one_shot(0, "test".into(), 1., 2.);
        music.pan = -1.;
        music.is_music = true;
        music.looping = true;
        music.fade_secs = 0.001;
        mixer.trigger(&music);
        let render = |m: &mut LiveAudioMixer, count: usize| {
            let mut output = vec![0.; 2 * count];
            m.render_stereo_f32(&mut output);
            output
                .into_iter()
                .step_by(2)
                .map(|v| v / 0.425)
                .collect::<Vec<_>>()
        };
        let mut samples = render(&mut mixer, 3);
        samples.extend(render(&mut mixer, 6));
        for (i, value) in samples.iter().enumerate() {
            assert!((value - i as f32 / 8.).abs() < 1e-6);
        }
        let mut stop = music.clone();
        stop.clip.clear();
        mixer.trigger(&stop);
        assert_eq!(render(&mut mixer, 1), [1.]);
        let tail = render(&mut mixer, 7);
        assert_eq!(tail[3], 0.5);
        assert_eq!(mixer.active_voice_count(), 0);
        assert_eq!(render(&mut mixer, 1), [0.]);
        mixer.trigger(&music);
        render(&mut mixer, 4);
        mixer.trigger(&stop);
        assert_eq!(render(&mut mixer, 1), [0.5]);
        music.fade_secs = 0.;
        mixer.trigger(&music);
        assert_eq!(render(&mut mixer, 1), [1.]);
        mixer.set_bus_volume(AudioBus::Music, 0.5);
        assert_eq!(render(&mut mixer, 1), [0.5]);
        let mut sfx = music.clone();
        sfx.is_music = false;
        mixer.trigger(&sfx);
        stop.fade_secs = 0.;
        mixer.trigger(&stop);
        assert_eq!(mixer.active_voice_count(), 1);
        assert_eq!(render(&mut mixer, 1), [1.]);
    }

    #[test]
    fn mixer_plays_polyphonic_tones_resamples_wav_and_limits_voices() {
        let dir = std::env::temp_dir().join("kardyn_live_audio_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wav_path = dir.join("chime.wav");
        let raw: Vec<i16> = (0..1102)
            .map(|i| ((i as f32 * 0.25).sin() * 14_000.0) as i16)
            .collect();
        write_wav_mono_i16(&wav_path, 22_050, &raw).unwrap();

        let clips = vec![
            AudioClipDesc {
                name: "beep".into(),
                path: None,
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.6,
            },
            AudioClipDesc {
                name: "chime".into(),
                path: Some("chime.wav".into()),
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.8,
            },
        ];

        let mut mixer = LiveAudioMixer::new(44_100);
        mixer.load_clips(&clips, Some(&dir)).unwrap();
        assert_eq!(mixer.loaded_clip_count(), 2);

        // Unknown clip must be ignored safely.
        mixer.trigger(&AudioEvent::one_shot(0, "missing".into(), 1.0, 1.0));
        assert_eq!(mixer.active_voice_count(), 0);

        // Trigger WAV + tone simultaneously and verify bounded non-zero output.
        mixer.trigger(&AudioEvent::one_shot(1, "chime".into(), 1.0, 1.0));
        mixer.trigger(&AudioEvent::one_shot(1, "beep".into(), 1.0, 1.5));
        assert_eq!(mixer.active_voice_count(), 2);

        let mut block = [0.0f32; 512];
        mixer.render_mono_f32(&mut block);
        assert!(block.iter().any(|&s| s.abs() > 0.05));
        assert!(
            block
                .iter()
                .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s))
        );

        // Polyphony cap steals oldest voices instead of growing unboundedly.
        for _ in 0..(DEFAULT_MAX_VOICES + 20) {
            mixer.trigger(&AudioEvent::one_shot(2, "beep".into(), 1.0, 1.0));
        }
        assert_eq!(mixer.active_voice_count(), DEFAULT_MAX_VOICES);

        // Soft limiter keeps extreme polyphonic mix strictly inside [-1.0, 1.0].
        mixer.render_mono_f32(&mut block);
        assert!(
            block
                .iter()
                .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s))
        );

        // Rendering long enough finishes and reaps all voices.
        for _ in 0..20 {
            mixer.render_mono_f32(&mut block);
        }
        assert_eq!(mixer.active_voice_count(), 0);

        // Stereo panning puts energy solely into the right channel when pan = +1.0.
        let mut panned = AudioEvent::one_shot(3, "beep".into(), 1.0, 1.0);
        panned.pan = 1.0;
        mixer.trigger(&panned);
        let mut stereo = [0.0f32; 1024];
        mixer.render_stereo_f32(&mut stereo);
        let l_peak = stereo
            .iter()
            .step_by(2)
            .map(|s| s.abs())
            .fold(0.0f32, f32::max);
        let r_peak = stereo
            .iter()
            .skip(1)
            .step_by(2)
            .map(|s| s.abs())
            .fold(0.0f32, f32::max);
        assert!(
            r_peak > 0.1 && l_peak < 1e-4,
            "expected hard-right pan: L={l_peak} R={r_peak}"
        );

        // Looping music stays active across many blocks until explicitly stopped.
        mixer.clear_voices();
        let mut music = AudioEvent::one_shot(4, "beep".into(), 0.6, 1.0);
        music.looping = true;
        music.is_music = true;
        mixer.trigger(&music);
        for _ in 0..25 {
            mixer.render_stereo_f32(&mut stereo);
        }
        assert_eq!(mixer.active_voice_count(), 1);
        let mut stop_music = AudioEvent::one_shot(5, String::new(), 0.0, 1.0);
        stop_music.is_music = true;
        mixer.trigger(&stop_music);
        assert_eq!(mixer.active_voice_count(), 0);

        // Muted sink starts and drops cleanly without blocking.
        let sink = LiveAudioSink::start(&clips, Some(&dir), true);
        assert_eq!(sink.backend(), AudioBackendKind::Null);
        sink.push_events(&[AudioEvent::one_shot(1, "beep".into(), 0.8, 1.0)]);
        drop(sink);

        // Live unmuted sink either opens an OS backend or falls back to Null, and shuts down cleanly.
        let live_sink = LiveAudioSink::start(&clips, Some(&dir), false);
        let _backend = live_sink.backend();
        live_sink.clear_voices();
        drop(live_sink);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn interleaved_channel_adapter_handles_mono_stereo_and_surround() {
        let clips = vec![AudioClipDesc {
            name: "beep".into(),
            path: None,
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.7,
        }];
        let mut mixer = LiveAudioMixer::new(48_000);
        mixer.load_clips(&clips, None).unwrap();
        let mut right_only = AudioEvent::one_shot(0, "beep".into(), 1.0, 1.0);
        right_only.pan = 1.0;
        mixer.trigger(&right_only);

        let mixer = Arc::new(Mutex::new(mixer));
        let mut scratch = Vec::new();

        // 4-channel surround: ch0 (L) silent, ch1 (R) active, ch2/ch3 zero-filled.
        let mut quad = [99.0f32; 4 * 512];
        write_interleaved_from_mixer(&mixer, &mut scratch, &mut quad, 4, 0.0, |s| s);
        let (quad_frames, _) = quad.as_chunks::<4>();
        let ch0_peak = quad_frames
            .iter()
            .map(|f| f[0].abs())
            .fold(0.0f32, f32::max);
        let ch1_peak = quad_frames
            .iter()
            .map(|f| f[1].abs())
            .fold(0.0f32, f32::max);
        assert!(
            ch0_peak < 1e-4 && ch1_peak > 0.1,
            "expected hard-right quad: ch0={ch0_peak} ch1={ch1_peak}"
        );
        assert!(quad_frames.iter().all(|f| f[2] == 0.0 && f[3] == 0.0));

        // Mono downmix preserves right-panned energy.
        let mut mono = [0.0f32; 512];
        write_interleaved_from_mixer(&mixer, &mut scratch, &mut mono, 1, 0.0, |s| s);
        assert!(mono.iter().any(|&s| s.abs() > 0.05));

        // Bus volume control attenuates active voices immediately.
        let mut live = LiveAudioMixer::new(44_100);
        live.load_clips(&clips, None).unwrap();
        let mut music = AudioEvent::one_shot(0, "beep".into(), 1.0, 1.0);
        music.is_music = true;
        music.looping = true;
        live.trigger(&music);
        let mut loud = [0.0f32; 1024];
        live.render_stereo_f32(&mut loud);
        live.trigger(&AudioEvent::bus_volume(1, AudioBus::Music, 0.0));
        let mut silent = [0.0f32; 1024];
        live.render_stereo_f32(&mut silent);
        assert!(loud.iter().any(|&s| s.abs() > 0.1));
        assert!(silent.iter().all(|&s| s.abs() < 1e-6));
    }
}
