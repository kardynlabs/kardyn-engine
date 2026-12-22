//! Real-time polyphonic software audio mixer and non-blocking OS audio output sink.
//!
//! [`LiveAudioMixer`] is platform-independent (including `wasm32-unknown-unknown`) and renders
//! PCM sample blocks from pre-loaded WAV assets or declared synthesized clips.
//! [`LiveAudioSink`] streams blocks on a dedicated thread to PipeWire/PulseAudio or ALSA on Linux,
//! CoreAudio on macOS, or WASAPI on Windows, degrading cleanly to a silent no-op sink on
//! headless/CI hosts without an audio output device.

pub use kardyn_core::audio::{
    StreamAudioConfig, StreamAudioStats, WavStreamHeader, inspect_wav_header,
};

use kardyn_core::audio::{
    AuxEffectSpec, BusFilterSpec, ClipSwapCleanup, LIVE_MASTER_HEADROOM, PreparedAudioClips,
    SoftwareMixer,
};
use kardyn_core::{AudioBus, AudioClipDesc, AudioError, AudioEvent};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use thiserror::Error;

pub const DEFAULT_LIVE_SAMPLE_RATE: u32 = 44_100;
pub const DEFAULT_MAX_VOICES: usize = kardyn_core::audio::DEFAULT_MAX_VOICES;
#[cfg(target_os = "linux")]
const BLOCK_FRAMES: usize = 512;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const CALLBACK_CHUNK_FRAMES: usize = 128;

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

/// Pure-Rust real-time polyphonic software mixer with per-bus filtering, aux effect sends,
/// dynamic music transitions, linear resampling, and soft limiting.
///
/// Delegates DSP and voice mixing directly to [`SoftwareMixer`] for deterministic parity
/// with offline rendering and zero heap allocation on audio render callbacks.
#[derive(Debug)]
pub struct LiveAudioMixer {
    inner: SoftwareMixer,
}

impl LiveAudioMixer {
    pub fn new(sample_rate: u32) -> Self {
        Self::with_stream_config(sample_rate, StreamAudioConfig::default())
    }

    /// Create a live mixer with custom bounded disk-streaming settings.
    pub fn with_stream_config(sample_rate: u32, stream_config: StreamAudioConfig) -> Self {
        Self {
            inner: SoftwareMixer::new_streaming(
                sample_rate,
                LIVE_MASTER_HEADROOM,
                true,
                stream_config,
            ),
        }
    }

    pub fn set_bus_volume(&mut self, bus: AudioBus, volume: f32) -> bool {
        self.inner.set_bus_volume(bus, volume)
    }

    pub fn set_bus_volume_ramp(&mut self, bus: AudioBus, volume: f32, fade_secs: f32) -> bool {
        self.inner.set_bus_volume_ramp(bus, volume, fade_secs)
    }

    pub fn bus_volume(&self, bus: AudioBus) -> f32 {
        self.inner.bus_volume(bus)
    }

    pub fn set_bus_filter(&mut self, bus: AudioBus, spec: BusFilterSpec) -> bool {
        self.inner.set_bus_filter(bus, spec)
    }

    pub fn set_bus_send(&mut self, bus: AudioBus, level: f32, fade_secs: f32) -> bool {
        self.inner.set_bus_send(bus, level, fade_secs)
    }

    pub fn bus_send(&self, bus: AudioBus) -> f32 {
        self.inner.bus_send(bus)
    }

    pub fn set_aux_effect(&mut self, spec: AuxEffectSpec) -> bool {
        self.inner.set_aux_effect(spec)
    }

    pub fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    pub fn active_voice_count(&self) -> usize {
        self.inner.active_voice_count()
    }

    pub fn loaded_clip_count(&self) -> usize {
        self.inner.loaded_clip_count()
    }

    pub fn stream_stats(&self) -> StreamAudioStats {
        self.inner.stream_stats()
    }

    pub fn stream_config(&self) -> Option<StreamAudioConfig> {
        self.inner.stream_config()
    }

    pub fn has_active_stream_pool(&self) -> bool {
        self.inner.has_active_stream_pool()
    }

    /// Prepare scene clips off-lock (file I/O, decoding, header inspection, and initial worker
    /// pool allocation) for installation via [`LiveAudioMixer::swap_prepared_clips`].
    pub fn prepare_clips(
        clips: &[AudioClipDesc],
        asset_root: Option<&Path>,
        stream_config: Option<StreamAudioConfig>,
        preallocate_worker: bool,
    ) -> Result<PreparedAudioClips, LiveAudioError> {
        Ok(SoftwareMixer::prepare_clips(
            clips,
            asset_root,
            stream_config,
            preallocate_worker,
        )?)
    }

    /// Install a prepared clip table quickly under a mixer lock, returning deferred cleanup
    /// work to finish after releasing the lock.
    pub fn swap_prepared_clips(
        &mut self,
        prepared: PreparedAudioClips,
        reset_effects: bool,
    ) -> Result<ClipSwapCleanup, LiveAudioError> {
        Ok(self.inner.swap_prepared_clips(prepared, reset_effects)?)
    }

    /// Wait off the audio callback thread until active disk-streamed voices have filled their
    /// bounded ring buffers or reached EOF/error.
    pub fn wait_for_stream_prefill(&self, timeout: Duration) -> bool {
        self.inner.wait_for_stream_prefill(timeout)
    }

    pub fn clear_voices(&mut self) {
        self.inner.clear_voices();
    }

    pub fn reset_effects(&mut self) {
        self.inner.reset_effects();
    }

    pub fn reset_all(&mut self) {
        self.inner.reset_all();
    }

    /// Insert a raw mono PCM buffer at the mixer's native sample rate directly into the clip table.
    pub fn insert_pcm_clip(&mut self, name: impl Into<String>, samples: Arc<Vec<f32>>) {
        let rate = self.inner.sample_rate();
        self.inner.insert_pcm_clip(name, samples, rate);
    }

    /// Decode and pre-load all declared scene audio clips.
    /// Replaces any previously loaded clip table and clears active voices.
    pub fn load_clips(
        &mut self,
        clips: &[AudioClipDesc],
        asset_root: Option<&Path>,
    ) -> Result<(), LiveAudioError> {
        self.inner.load_clips(clips, asset_root)?;
        Ok(())
    }

    /// Trigger a declared audio clip, bus ramp, per-bus filter, aux send, or music transition.
    pub fn trigger(&mut self, event: &AudioEvent) {
        self.inner.trigger(event);
    }

    /// Mix active voices into an interleaved stereo `f32` buffer (`[L0, R0, L1, R1, ...]`) in `[-1.0, 1.0]`.
    /// Performs zero heap allocations.
    pub fn render_stereo_f32(&mut self, out: &mut [f32]) {
        self.inner.render_stereo_f32(out);
    }

    /// Mix active voices directly into an interleaved stereo 16-bit signed PCM buffer (`[L0, R0, ...]`).
    /// Performs zero heap allocations.
    pub fn render_stereo_i16(&mut self, out: &mut [i16]) {
        self.inner.render_stereo_i16(out);
    }

    /// Mix active voices into a mono `f32` output buffer in `[-1.0, 1.0]`.
    /// Performs zero heap allocations.
    pub fn render_mono_f32(&mut self, out: &mut [f32]) {
        self.inner.render_mono_f32(out);
    }

    /// Mix active voices directly into a mono 16-bit signed PCM buffer.
    /// Performs zero heap allocations.
    pub fn render_mono_i16(&mut self, out: &mut [i16]) {
        self.inner.render_mono_i16(out);
    }
}

/// Real-time background OS audio playback sink for interactive sessions.
pub struct LiveAudioSink {
    mixer: Arc<Mutex<LiveAudioMixer>>,
    reload_lock: Mutex<()>,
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
        let reload_lock = Mutex::new(());
        let stop_flag = Arc::new(AtomicBool::new(false));

        if muted {
            return Self {
                mixer,
                reload_lock,
                backend: AudioBackendKind::Null,
                stop_flag,
                worker: None,
            };
        }

        let (backend, worker) = spawn_platform_backend(mixer.clone(), stop_flag.clone());
        Self {
            mixer,
            reload_lock,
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

    fn reload_clips_inner(
        &self,
        clips: &[AudioClipDesc],
        asset_root: Option<&Path>,
        reset_effects: bool,
        before_prepare: impl FnOnce(),
    ) {
        let _reload_guard = self.reload_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (stream_config, needs_worker) = match self.mixer.lock() {
            Ok(mut mixer) => {
                if reset_effects {
                    // Stop outgoing voices, cancel active stream slots, and reset bus/aux state
                    // before off-lock preparation so the old scene is silent throughout loads and
                    // on failed loads.
                    mixer.reset_all();
                }
                (mixer.stream_config(), !mixer.has_active_stream_pool())
            }
            Err(_) => return,
        };

        before_prepare();

        // Perform all file I/O, PCM/OGG decoding, WAV header inspection, and initial worker
        // startup outside the mixer lock so active audio callbacks are not stalled.
        let prepared =
            LiveAudioMixer::prepare_clips(clips, asset_root, stream_config, needs_worker);

        let mut cleanup = None;
        if let Ok(mut mixer) = self.mixer.lock() {
            match prepared {
                Ok(prepared) => match mixer.swap_prepared_clips(prepared, reset_effects) {
                    Ok(c) => cleanup = Some(c),
                    Err(err) => {
                        if reset_effects {
                            mixer.reset_all();
                        }
                        eprintln!("[audio] warning reloading clips: {err}");
                    }
                },
                Err(err) => {
                    if reset_effects {
                        mixer.reset_all();
                    }
                    eprintln!("[audio] warning reloading clips: {err}");
                }
            }
        }

        // Drop old clip buffers, join retired workers, and await file handle closes off-lock.
        if let Some(mut c) = cleanup {
            c.finish();
        }
    }

    pub fn reload_clips(&self, clips: &[AudioClipDesc], asset_root: Option<&Path>) {
        self.reload_clips_inner(clips, asset_root, false, || {});
    }

    pub fn reset_and_reload_clips(&self, clips: &[AudioClipDesc], asset_root: Option<&Path>) {
        self.reload_clips_inner(clips, asset_root, true, || {});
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

    pub fn stream_stats(&self) -> StreamAudioStats {
        self.mixer
            .lock()
            .map(|m| m.stream_stats())
            .unwrap_or_default()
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

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn try_lock_mixer_realtime(
    mixer: &Mutex<LiveAudioMixer>,
) -> Option<std::sync::MutexGuard<'_, LiveAudioMixer>> {
    const MAX_TRY_LOCK_SPINS: usize = 256;
    for _ in 0..MAX_TRY_LOCK_SPINS {
        match mixer.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::WouldBlock) => std::hint::spin_loop(),
            Err(std::sync::TryLockError::Poisoned(_)) => return None,
        }
    }
    None
}

/// Mix stereo `f32` frames from `mixer` into an arbitrary interleaved channel buffer (`1`, `2`, or Nch).
/// Uses fixed stack chunks and a bounded non-blocking lock attempt so real-time audio callbacks
/// perform zero heap allocations and never block indefinitely on mutex contention.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn write_interleaved_from_mixer<T: Copy>(
    mixer: &Arc<Mutex<LiveAudioMixer>>,
    out: &mut [T],
    channels: usize,
    zero: T,
    convert: impl Fn(f32) -> T,
) {
    if channels == 0 || out.is_empty() {
        return;
    }
    let Some(mut guard) = try_lock_mixer_realtime(mixer) else {
        out.fill(zero);
        return;
    };
    let total_frames = out.len() / channels;
    let mut chunk_buf = [0.0f32; CALLBACK_CHUNK_FRAMES * 2];
    let mut frame_offset = 0usize;
    while frame_offset < total_frames {
        let frames = (total_frames - frame_offset).min(CALLBACK_CHUNK_FRAMES);
        let slice = &mut chunk_buf[..frames * 2];
        guard.render_stereo_f32(slice);
        let dst_start = frame_offset * channels;
        let dst_end = dst_start + frames * channels;
        if channels == 1 {
            for (f, dst) in out[dst_start..dst_end].iter_mut().enumerate() {
                let sum = (slice[f * 2] + slice[f * 2 + 1]) * 0.707_106_77;
                let mono = if sum.abs() > 0.95 { sum.tanh() } else { sum };
                *dst = convert(mono.clamp(-1.0, 1.0));
            }
        } else {
            for (f, frame) in out[dst_start..dst_end]
                .chunks_exact_mut(channels)
                .enumerate()
            {
                frame[0] = convert(slice[f * 2].clamp(-1.0, 1.0));
                frame[1] = convert(slice[f * 2 + 1].clamp(-1.0, 1.0));
                for extra in &mut frame[2..] {
                    *extra = zero;
                }
            }
        }
        frame_offset += frames;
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
                while !stop_flag.load(Ordering::Acquire) {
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
                while !stop_flag.load(Ordering::Acquire) {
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
        let err_fn = |err: cpal::Error| {
            eprintln!("[audio] stream error: {err}");
        };
        device.build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                write_interleaved_from_mixer(
                    &mixer,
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
        mixer.insert_pcm_clip("test", Arc::new(vec![0.5; 3]));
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
                stream: false,
            },
            AudioClipDesc {
                name: "chime".into(),
                path: Some("chime.wav".into()),
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.8,
                stream: false,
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
            stream: false,
        }];
        let mut mixer = LiveAudioMixer::new(48_000);
        mixer.load_clips(&clips, None).unwrap();
        let mut right_only = AudioEvent::one_shot(0, "beep".into(), 1.0, 1.0);
        right_only.pan = 1.0;
        mixer.trigger(&right_only);

        let mixer = Arc::new(Mutex::new(mixer));

        // 4-channel surround: ch0 (L) silent, ch1 (R) active, ch2/ch3 zero-filled.
        let mut quad = [99.0f32; 4 * 512];
        write_interleaved_from_mixer(&mixer, &mut quad, 4, 0.0, |s| s);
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
        write_interleaved_from_mixer(&mixer, &mut mono, 1, 0.0, |s| s);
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

    #[test]
    fn live_and_offline_mixer_parity_with_filters_sends_and_transitions() {
        use kardyn_core::audio::{
            AuxEffectSpec, BusFilterSpec, DEFAULT_FILTER_Q, LIVE_MASTER_HEADROOM, MusicContinuity,
            MusicFadeCurve, MusicTransitionMode, MusicTransitionSpec,
        };
        use kardyn_core::mix_events_stereo_pcm;

        let dir = std::env::temp_dir().join("kardyn_live_offline_parity_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wav_path = dir.join("pulse.wav");
        let wav_pcm: Vec<i16> = (0..1600)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                ((std::f32::consts::TAU * 600.0 * t).sin() * 14_000.0) as i16
            })
            .collect();
        write_wav_mono_i16(&wav_path, 16_000, &wav_pcm).unwrap();

        let clips = vec![
            AudioClipDesc {
                name: "pulse".into(),
                path: Some("pulse.wav".into()),
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.5,
                stream: false,
            },
            AudioClipDesc {
                name: "calm".into(),
                path: None,
                frequency_hz: 220.0,
                duration_secs: 1.0,
                gain: 0.35,
                stream: false,
            },
            AudioClipDesc {
                name: "combat".into(),
                path: None,
                frequency_hz: 330.0,
                duration_secs: 1.0,
                gain: 0.35,
                stream: false,
            },
            AudioClipDesc {
                name: "ui_click".into(),
                path: None,
                frequency_hz: 1_400.0,
                duration_secs: 0.05,
                gain: 0.35,
                stream: false,
            },
        ];

        let fixed_dt = 1.0 / 50.0; // 20 ms per tick -> 320 frames at 16 kHz
        let total_ticks = 30u64; // 0.6s -> 9600 frames
        let rate = 16_000u32;

        let mut panned_sfx = AudioEvent::one_shot(2, "pulse".into(), 0.9, 1.0);
        panned_sfx.pan = -0.6;
        let events = vec![
            AudioEvent::aux_effect(
                0,
                AuxEffectSpec::Delay {
                    delay_secs: 0.08,
                    feedback: 0.4,
                    damping_hz: 5_000.0,
                    cross_feed: 0.5,
                    return_gain: 0.7,
                    fade_secs: 0.02,
                },
            ),
            AudioEvent::bus_send(0, AudioBus::Sfx, 0.65, 0.02),
            AudioEvent::bus_filter(
                0,
                AudioBus::Music,
                BusFilterSpec::LowPass {
                    cutoff_hz: 900.0,
                    q: DEFAULT_FILTER_Q,
                    mix: 1.0,
                    fade_secs: 0.05,
                },
            ),
            AudioEvent::music_transition(
                0,
                MusicTransitionSpec {
                    clip: "calm".into(),
                    volume: 0.8,
                    looping: true,
                    pitch: 1.0,
                    fade_secs: 0.04,
                    mode: MusicTransitionMode::Crossfade,
                    curve: MusicFadeCurve::EqualPower,
                    continuity: MusicContinuity::Restart,
                },
            ),
            panned_sfx,
            AudioEvent::bus_volume_ramp(8, AudioBus::Music, 0.55, 0.08),
            AudioEvent::music_transition(
                10,
                MusicTransitionSpec {
                    clip: "combat".into(),
                    volume: 0.8,
                    looping: true,
                    pitch: 1.0,
                    fade_secs: 0.12,
                    mode: MusicTransitionMode::Crossfade,
                    curve: MusicFadeCurve::EqualPower,
                    continuity: MusicContinuity::SyncTime,
                },
            ),
            AudioEvent::one_shot_on_bus(16, "ui_click".into(), 0.7, 1.0, AudioBus::Ui),
        ];

        let offline =
            mix_events_stereo_pcm(rate, fixed_dt, total_ticks, &clips, &events, Some(&dir))
                .unwrap();

        let mut live = LiveAudioMixer::new(rate);
        live.load_clips(&clips, Some(&dir)).unwrap();
        let total_frames = offline.len() / 2;
        let mut live_pcm = vec![0i16; offline.len()];
        let mut scheduled: Vec<(usize, &AudioEvent)> = events
            .iter()
            .map(|e| {
                (
                    ((e.tick as f64 * fixed_dt as f64) * rate as f64) as usize,
                    e,
                )
            })
            .collect();
        scheduled.sort_by_key(|(f, _)| *f);

        let mut cursor = 0usize;
        let mut idx = 0usize;
        while cursor < total_frames {
            while idx < scheduled.len() && scheduled[idx].0 <= cursor {
                live.trigger(scheduled[idx].1);
                idx += 1;
            }
            let next = scheduled
                .get(idx)
                .map(|(f, _)| *f)
                .unwrap_or(total_frames)
                .min(total_frames);
            live.render_stereo_i16(&mut live_pcm[cursor * 2..next * 2]);
            cursor = next;
        }

        let peak_offline = offline.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        let peak_live = live_pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(peak_offline > 5_000 && peak_live > 4_000);

        // Live applies LIVE_MASTER_HEADROOM (0.85) without clipping below 0.95; every sample matches.
        let mut max_err = 0.0f32;
        for (&off_s, &live_s) in offline.iter().zip(&live_pcm) {
            let expected = off_s as f32 * LIVE_MASTER_HEADROOM;
            let err = (live_s as f32 - expected).abs();
            if err > max_err {
                max_err = err;
            }
        }
        assert!(
            max_err <= 2.0,
            "live/offline PCM parity drift exceeded 2 i16 units: max_err={max_err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn interleaved_callback_does_not_block_when_mixer_lock_is_held() {
        let mixer = Arc::new(Mutex::new(LiveAudioMixer::new(44_100)));
        // Holding the non-reentrant mutex on this thread proves deterministically that the
        // callback fallback never blocks on `mixer.lock()` and outputs clean silence.
        let _held_guard = mixer.lock().unwrap();

        let mut out = [99.0f32; 256 * 2];
        write_interleaved_from_mixer(&mixer, &mut out, 2, 0.0, |s| s);
        assert!(out.iter().all(|&s| s == 0.0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn live_audio_sink_reload_prepares_clips_off_mixer_lock_and_closes_old_handles() {
        use std::sync::mpsc;

        let dir =
            std::env::temp_dir().join(format!("kardyn_sink_offlock_reload_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path_a = dir.join("scene_a.wav");
        let path_b = dir.join("scene_b.wav");
        let raw_a: Vec<i16> = (0..8_192)
            .map(|i| ((i as f32 * 0.10).sin() * 14_000.0) as i16)
            .collect();
        let raw_b: Vec<i16> = (0..8_192)
            .map(|i| ((i as f32 * 0.19).cos() * 14_000.0) as i16)
            .collect();
        write_wav_mono_i16(&path_a, 44_100, &raw_a).unwrap();
        write_wav_mono_i16(&path_b, 44_100, &raw_b).unwrap();

        let stream_a = vec![AudioClipDesc {
            name: "a".into(),
            path: Some("scene_a.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.7,
            stream: true,
        }];
        let eager_b = vec![AudioClipDesc {
            name: "b".into(),
            path: Some("scene_b.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.7,
            stream: false,
        }];
        let stream_b = vec![AudioClipDesc {
            name: "b".into(),
            path: Some("scene_b.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.7,
            stream: true,
        }];

        let sink = Arc::new(LiveAudioSink::start(&stream_a, Some(&dir), true));
        let mut play_a = AudioEvent::one_shot(0, "a".into(), 0.8, 1.0);
        play_a.is_music = true;
        play_a.looping = true;
        sink.push_events(&[play_a]);

        // Pause non-reset reload inside off-lock preparation and prove the mixer mutex is free
        // and continues rendering audio deterministically without timing assertions.
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sink_bg = sink.clone();
        let eager_b_bg = eager_b.clone();
        let dir_bg = dir.clone();
        let handle = std::thread::spawn(move || {
            sink_bg.reload_clips_inner(&eager_b_bg, Some(&dir_bg), false, move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });

        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        {
            let mut guard = sink
                .mixer
                .try_lock()
                .expect("expected mixer mutex to be unlocked during off-lock clip preparation");
            let mut buf = [0.0f32; 128 * 2];
            guard.render_stereo_f32(&mut buf);
            assert!(buf.iter().any(|&s| s.abs() > 0.05));
        }

        release_tx.send(()).unwrap();
        handle.join().unwrap();

        // Reloading away from stream_a must have closed scene_a.wav before returning.
        std::fs::remove_file(&path_a).unwrap();

        // Switching back to a streaming clip set initializes the worker cleanly off-lock.
        sink.reset_and_reload_clips(&stream_b, Some(&dir));
        assert!(sink.stream_stats().worker_running);
        let mut play_b = AudioEvent::one_shot(1, "b".into(), 0.8, 1.0);
        play_b.is_music = true;
        play_b.looping = true;
        sink.push_events(&[play_b]);
        let mut out_b = [0.0f32; 128 * 2];
        write_interleaved_from_mixer(&sink.mixer, &mut out_b, 2, 0.0, |s| s);
        assert!(out_b.iter().any(|&s| s.abs() > 0.05));

        drop(sink);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn reset_and_reload_silences_outgoing_scene_before_offlock_prepare_and_on_failure() {
        use std::sync::mpsc;

        let dir = std::env::temp_dir().join(format!(
            "kardyn_sink_reset_silence_prepare_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wav_a = dir.join("scene_a.wav");
        let wav_b = dir.join("scene_b.wav");
        let raw_a: Vec<i16> = (0..8_192)
            .map(|i| ((i as f32 * 0.12).sin() * 16_000.0) as i16)
            .collect();
        let raw_b: Vec<i16> = (0..8_192)
            .map(|i| ((i as f32 * 0.21).cos() * 16_000.0) as i16)
            .collect();
        write_wav_mono_i16(&wav_a, 44_100, &raw_a).unwrap();
        write_wav_mono_i16(&wav_b, 44_100, &raw_b).unwrap();

        let clips_a = vec![AudioClipDesc {
            name: "a".into(),
            path: Some("scene_a.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.8,
            stream: true,
        }];
        let clips_b = vec![AudioClipDesc {
            name: "b".into(),
            path: Some("scene_b.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.8,
            stream: true,
        }];
        let missing_clips = vec![AudioClipDesc {
            name: "missing".into(),
            path: Some("does_not_exist.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.8,
            stream: true,
        }];

        let start_scene_a = |sink: &LiveAudioSink| {
            let mut play = AudioEvent::one_shot(0, "a".into(), 1.0, 1.0);
            play.is_music = true;
            play.looping = true;
            sink.push_events(&[
                AudioEvent::bus_volume(0, AudioBus::Music, 0.5),
                AudioEvent::aux_effect(
                    0,
                    AuxEffectSpec::Delay {
                        delay_secs: 0.05,
                        feedback: 0.4,
                        damping_hz: 5_000.0,
                        cross_feed: 0.5,
                        return_gain: 0.8,
                        fade_secs: 0.0,
                    },
                ),
                AudioEvent::bus_send(0, AudioBus::Music, 0.7, 0.0),
                play,
            ]);
            let mut active = [0.0f32; 256 * 2];
            write_interleaved_from_mixer(&sink.mixer, &mut active, 2, 0.0, |s| s);
            assert!(active.iter().any(|&s| s.abs() > 0.05));
            assert_eq!(sink.active_voice_count(), 1);
            assert_eq!(sink.stream_stats().active_streams, 1);
        };

        // 1. reset_and_reload_clips silences outgoing voices & effects BEFORE off-lock prepare.
        let sink = Arc::new(LiveAudioSink::start(&clips_a, Some(&dir), true));
        start_scene_a(&sink);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sink_bg = sink.clone();
        let clips_b_bg = clips_b.clone();
        let dir_bg = dir.clone();
        let handle = std::thread::spawn(move || {
            sink_bg.reload_clips_inner(&clips_b_bg, Some(&dir_bg), true, move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });

        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut during_reset = [99.0f32; 256 * 2];
        write_interleaved_from_mixer(&sink.mixer, &mut during_reset, 2, 0.0, |s| s);
        assert!(
            during_reset.iter().all(|&s| s == 0.0),
            "expected outgoing scene to be strictly silent during reset_and_reload preparation"
        );
        assert_eq!(sink.active_voice_count(), 0);
        assert_eq!(sink.stream_stats().active_streams, 0);
        assert_eq!(sink.mixer.lock().unwrap().bus_volume(AudioBus::Music), 1.0);
        assert_eq!(sink.mixer.lock().unwrap().bus_send(AudioBus::Music), 0.0);

        release_tx.send(()).unwrap();
        handle.join().unwrap();

        // 2. Failed reset_and_reload_clips also keeps outgoing scene silent during prepare and after error.
        sink.reload_clips(&clips_a, Some(&dir));
        start_scene_a(&sink);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sink_bg = sink.clone();
        let missing_bg = missing_clips.clone();
        let dir_bg = dir.clone();
        let handle = std::thread::spawn(move || {
            sink_bg.reload_clips_inner(&missing_bg, Some(&dir_bg), true, move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });

        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut during_failed_reset = [99.0f32; 256 * 2];
        write_interleaved_from_mixer(&sink.mixer, &mut during_failed_reset, 2, 0.0, |s| s);
        assert!(during_failed_reset.iter().all(|&s| s == 0.0));
        assert_eq!(sink.active_voice_count(), 0);

        release_tx.send(()).unwrap();
        handle.join().unwrap();

        let mut after_failed_reset = [99.0f32; 256 * 2];
        write_interleaved_from_mixer(&sink.mixer, &mut after_failed_reset, 2, 0.0, |s| s);
        assert!(after_failed_reset.iter().all(|&s| s == 0.0));
        assert_eq!(sink.active_voice_count(), 0);

        // 3. Non-reset hot reload keeps outgoing scene playing during prepare and if reload fails.
        sink.reload_clips(&clips_a, Some(&dir));
        start_scene_a(&sink);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sink_bg = sink.clone();
        let missing_bg = missing_clips;
        let dir_bg = dir.clone();
        let handle = std::thread::spawn(move || {
            sink_bg.reload_clips_inner(&missing_bg, Some(&dir_bg), false, move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });

        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut during_hot_reload = [0.0f32; 256 * 2];
        write_interleaved_from_mixer(&sink.mixer, &mut during_hot_reload, 2, 0.0, |s| s);
        assert!(
            during_hot_reload.iter().any(|&s| s.abs() > 0.05),
            "expected non-reset hot reload to keep outgoing scene playing during prepare"
        );
        assert_eq!(sink.active_voice_count(), 1);

        release_tx.send(()).unwrap();
        handle.join().unwrap();

        let mut after_failed_hot = [0.0f32; 256 * 2];
        write_interleaved_from_mixer(&sink.mixer, &mut after_failed_hot, 2, 0.0, |s| s);
        assert!(
            after_failed_hot.iter().any(|&s| s.abs() > 0.05),
            "expected failed non-reset hot reload to keep previous scene playing"
        );
        assert_eq!(sink.active_voice_count(), 1);

        drop(sink);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
