//! Bounded native disk audio streaming for uncompressed PCM RIFF WAV clips.
//!
//! Streaming clips load only WAV header metadata and a small fixed priming prefix during scene
//! load instead of decoding the full file into memory. A single background worker thread decodes
//! fixed chunks into a bounded pool of pre-allocated lock-free SPSC ring buffers. The audio render
//! path performs no file I/O, no blocking, and no heap allocation.

use crate::audio::AudioError;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

#[cfg(not(target_arch = "wasm32"))]
use std::thread::JoinHandle;

pub const DEFAULT_MAX_ACTIVE_STREAMS: usize = 6;
pub const MAX_CONFIGURED_ACTIVE_STREAMS: usize = 16;
pub const DEFAULT_STREAM_RING_SAMPLES: usize = 32_768;
pub const MIN_STREAM_RING_SAMPLES: usize = 1_024;
pub const MAX_STREAM_RING_SAMPLES: usize = 262_144;
pub const DEFAULT_STREAM_CHUNK_FRAMES: usize = 2_048;
pub const MIN_STREAM_CHUNK_FRAMES: usize = 256;
pub const MAX_STREAM_CHUNK_FRAMES: usize = 16_384;
pub const DEFAULT_STREAM_PRIME_FRAMES: usize = 2_048;
pub const MAX_STREAM_PRIME_FRAMES: usize = 8_192;
pub const DEFAULT_STREAM_RESUME_WATERMARK: usize = 2_048;
pub const MIN_STREAM_RESUME_WATERMARK: usize = 64;

const MAX_WAV_HEADER_CHUNKS: usize = 4_096;
const PRIME_READ_STACK_BYTES: usize = 8_192;
#[cfg(not(target_arch = "wasm32"))]
const WORKER_PARK_TIMEOUT: Duration = Duration::from_millis(4);
#[cfg(not(target_arch = "wasm32"))]
const CANCEL_ACK_TIMEOUT: Duration = Duration::from_millis(250);

pub(crate) const STREAM_UNDERRUN_DECAY: f32 = 0.90;
pub(crate) const STREAM_UNDERRUN_RESUME_RAMP_FRAMES: u16 = 64;

/// Bounded buffer and worker configuration for live disk audio streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamAudioConfig {
    /// Maximum simultaneous streaming voices supported in the pre-allocated slot pool.
    pub max_active_streams: usize,
    /// Power-of-two ring buffer size in mono `f32` samples per active stream slot.
    pub ring_capacity_samples: usize,
    /// Source frames decoded per worker disk read chunk.
    pub chunk_frames: usize,
    /// Initial frames preloaded per streamed clip to avoid startup latency from frame 0.
    pub prime_frames: usize,
    /// Minimum buffered samples required before resuming playback after an underrun.
    pub resume_watermark_samples: usize,
}

impl Default for StreamAudioConfig {
    fn default() -> Self {
        Self {
            max_active_streams: DEFAULT_MAX_ACTIVE_STREAMS,
            ring_capacity_samples: DEFAULT_STREAM_RING_SAMPLES,
            chunk_frames: DEFAULT_STREAM_CHUNK_FRAMES,
            prime_frames: DEFAULT_STREAM_PRIME_FRAMES,
            resume_watermark_samples: DEFAULT_STREAM_RESUME_WATERMARK,
        }
    }
}

impl StreamAudioConfig {
    /// Clamp all fields to safe, deadlock-free bounded ranges.
    pub fn sanitized(self) -> Self {
        let max_active_streams = self
            .max_active_streams
            .clamp(1, MAX_CONFIGURED_ACTIVE_STREAMS);
        let clamped_ring = self
            .ring_capacity_samples
            .clamp(MIN_STREAM_RING_SAMPLES, MAX_STREAM_RING_SAMPLES);
        let ring_capacity_samples = clamped_ring
            .checked_next_power_of_two()
            .unwrap_or(MAX_STREAM_RING_SAMPLES)
            .min(MAX_STREAM_RING_SAMPLES);
        let max_chunk = (ring_capacity_samples / 4).min(MAX_STREAM_CHUNK_FRAMES);
        let chunk_frames = self
            .chunk_frames
            .clamp(MIN_STREAM_CHUNK_FRAMES.min(max_chunk), max_chunk);
        let prime_frames = self.prime_frames.min(MAX_STREAM_PRIME_FRAMES);
        let max_watermark = (ring_capacity_samples / 4).max(MIN_STREAM_RESUME_WATERMARK);
        let resume_watermark_samples = self
            .resume_watermark_samples
            .clamp(MIN_STREAM_RESUME_WATERMARK, max_watermark);
        Self {
            max_active_streams,
            ring_capacity_samples,
            chunk_frames,
            prime_frames,
            resume_watermark_samples,
        }
    }

    /// Resident bytes required for the slot pool ring buffers.
    pub fn pool_ring_bytes(self) -> usize {
        let s = self.sanitized();
        s.max_active_streams * s.ring_capacity_samples * std::mem::size_of::<f32>()
    }
}

/// Snapshot of runtime disk audio streaming state and diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamAudioStats {
    pub loaded_stream_clips: usize,
    pub max_active_streams: usize,
    pub active_streams: usize,
    pub ring_capacity_samples: usize,
    pub resident_ring_bytes: usize,
    pub resident_prime_bytes: usize,
    pub total_samples_decoded: u64,
    pub total_bytes_read: u64,
    pub underrun_events: u64,
    pub underrun_frames: u64,
    pub io_errors: u64,
    pub worker_running: bool,
}

impl StreamAudioStats {
    /// Total resident audio buffer bytes held for streaming (ring pool plus clip prime prefixes).
    pub fn resident_buffer_bytes(&self) -> usize {
        self.resident_ring_bytes + self.resident_prime_bytes
    }
}

/// Parsed metadata for an uncompressed PCM RIFF WAV file without reading its audio payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavStreamHeader {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub data_offset: u64,
    pub data_len: u64,
    pub total_frames: u64,
}

impl WavStreamHeader {
    #[inline]
    pub fn frame_bytes(&self) -> u64 {
        u64::from(self.channels) * u64::from(self.bits_per_sample / 8)
    }
}

/// Inspect a WAV file header on disk without reading the PCM data payload.
///
/// Validates the same uncompressed 8-bit/16-bit mono/stereo PCM constraints as
/// [`crate::audio::decode_wav_bytes`].
pub fn inspect_wav_header(path: impl AsRef<Path>) -> Result<WavStreamHeader, AudioError> {
    let path = path.as_ref();
    let label = path.display().to_string();
    let mut file = File::open(path).map_err(|source| AudioError::Io {
        path: label.clone(),
        source,
    })?;
    inspect_wav_header_from_file(&mut file, &label)
}

fn inspect_wav_header_from_file(
    file: &mut File,
    label: &str,
) -> Result<WavStreamHeader, AudioError> {
    let io_err = |source: std::io::Error| AudioError::Io {
        path: label.to_string(),
        source,
    };
    let wav_err = |msg: &str| AudioError::InvalidWav {
        path: label.to_string(),
        message: msg.to_string(),
    };

    let file_len = file.metadata().map_err(io_err)?.len();
    file.seek(SeekFrom::Start(0)).map_err(io_err)?;

    let mut magic = [0u8; 4];
    if file_len >= 4 {
        file.read_exact(&mut magic).map_err(io_err)?;
        if &magic == b"OggS" {
            return Err(AudioError::UnsupportedStream {
                path: label.to_string(),
                message: "disk streaming supports uncompressed 8-bit/16-bit PCM WAV files only (leave stream = false for OGG Vorbis)".to_string(),
            });
        }
    }

    if file_len < 44 {
        return Err(wav_err("missing RIFF/WAVE header"));
    }

    let mut rest_hdr = [0u8; 8];
    file.read_exact(&mut rest_hdr).map_err(io_err)?;
    if &magic != b"RIFF" || &rest_hdr[4..8] != b"WAVE" {
        return Err(wav_err("missing RIFF/WAVE header"));
    }

    let riff_size = u32::from_le_bytes(rest_hdr[0..4].try_into().unwrap()) as u64;
    let riff_end = 8u64.saturating_add(riff_size);
    if riff_end > file_len {
        return Err(wav_err("truncated RIFF payload"));
    }

    let mut pos = 12u64;
    let mut chunk_count = 0usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_chunk: Option<(u64, u64)> = None;

    while pos + 8 <= riff_end {
        chunk_count += 1;
        if chunk_count > MAX_WAV_HEADER_CHUNKS {
            return Err(wav_err("too many WAV chunks"));
        }

        file.seek(SeekFrom::Start(pos)).map_err(io_err)?;
        let mut chunk_hdr = [0u8; 8];
        file.read_exact(&mut chunk_hdr).map_err(io_err)?;
        let tag = &chunk_hdr[0..4];
        let size = u32::from_le_bytes(chunk_hdr[4..8].try_into().unwrap()) as u64;
        let payload_start = pos + 8;
        let payload_end = payload_start
            .checked_add(size)
            .ok_or_else(|| wav_err("chunk size overflow"))?;
        if payload_end > riff_end {
            return Err(wav_err("truncated WAV chunk payload"));
        }

        if tag == b"fmt " {
            if size < 16 {
                return Err(wav_err("fmt chunk too short"));
            }
            let mut fmt_buf = [0u8; 16];
            file.read_exact(&mut fmt_buf).map_err(io_err)?;
            audio_format = u16::from_le_bytes(fmt_buf[0..2].try_into().unwrap());
            channels = u16::from_le_bytes(fmt_buf[2..4].try_into().unwrap());
            sample_rate = u32::from_le_bytes(fmt_buf[4..8].try_into().unwrap());
            bits_per_sample = u16::from_le_bytes(fmt_buf[14..16].try_into().unwrap());
        } else if tag == b"data" {
            data_chunk = Some((payload_start, size));
        }

        let padded = size.checked_add(size % 2).unwrap_or(size);
        pos = payload_start.saturating_add(padded);
    }

    if audio_format != 1 {
        return Err(wav_err(
            "only uncompressed PCM (format=1) WAV files are supported",
        ));
    }
    if channels == 0 || channels > 2 || sample_rate == 0 {
        return Err(wav_err("invalid channel count or sample rate"));
    }
    let (data_offset, data_len) = data_chunk.ok_or_else(|| wav_err("missing data chunk"))?;

    let frame_bytes = match bits_per_sample {
        16 => {
            let fb = u64::from(channels) * 2;
            if data_len % fb != 0 {
                return Err(wav_err(
                    "data chunk length is not aligned to 16-bit PCM frames",
                ));
            }
            fb
        }
        8 => {
            let fb = u64::from(channels);
            if data_len % fb != 0 {
                return Err(wav_err(
                    "data chunk length is not aligned to 8-bit PCM frames",
                ));
            }
            fb
        }
        _ => return Err(wav_err("only 8-bit and 16-bit PCM WAV files are supported")),
    };

    Ok(WavStreamHeader {
        sample_rate,
        channels,
        bits_per_sample,
        data_offset,
        data_len,
        total_frames: data_len / frame_bytes,
    })
}

/// Convert raw interleaved 8-bit/16-bit PCM WAV bytes into mono `f32` samples scaled by `gain`.
/// Matches the exact sample math of [`crate::audio::decode_wav_bytes`] plus clip gain scaling.
pub(crate) fn decode_pcm_frames_to_mono(
    raw: &[u8],
    channels: u16,
    bits_per_sample: u16,
    gain: f32,
    out: &mut [f32],
) -> usize {
    const INV_I16_MAX: f32 = i16::MAX as f32;
    match (channels, bits_per_sample) {
        (1, 16) => {
            let mut count = 0usize;
            for (frame, dst) in raw.as_chunks::<2>().0.iter().zip(out.iter_mut()) {
                let s = i16::from_le_bytes(*frame);
                *dst = (s as f32 / INV_I16_MAX) * gain;
                count += 1;
            }
            count
        }
        (2, 16) => {
            let mut count = 0usize;
            for (frame, dst) in raw.as_chunks::<4>().0.iter().zip(out.iter_mut()) {
                let s0 = i16::from_le_bytes([frame[0], frame[1]]) as f32 / INV_I16_MAX;
                let s1 = i16::from_le_bytes([frame[2], frame[3]]) as f32 / INV_I16_MAX;
                *dst = ((s0 + s1) / 2.0) * gain;
                count += 1;
            }
            count
        }
        (1, 8) => {
            let mut count = 0usize;
            for (&b, dst) in raw.iter().zip(out.iter_mut()) {
                *dst = ((b as f32 - 128.0) / 128.0) * gain;
                count += 1;
            }
            count
        }
        (2, 8) => {
            let mut count = 0usize;
            for (frame, dst) in raw.as_chunks::<2>().0.iter().zip(out.iter_mut()) {
                let s0 = (frame[0] as f32 - 128.0) / 128.0;
                let s1 = (frame[1] as f32 - 128.0) / 128.0;
                *dst = ((s0 + s1) / 2.0) * gain;
                count += 1;
            }
            count
        }
        _ => 0,
    }
}

/// Loaded metadata and small priming prefix for one opted-in streaming WAV clip.
#[derive(Debug)]
pub(crate) struct StreamClipMeta {
    pub path: PathBuf,
    pub header: WavStreamHeader,
    #[cfg(not(target_arch = "wasm32"))]
    pub gain: f32,
    pub prime: Box<[f32]>,
}

/// Validate a WAV header and preload only a small bounded priming prefix from disk.
pub(crate) fn load_wav_stream_clip(
    path: &Path,
    gain: f32,
    prime_frames: usize,
) -> Result<StreamClipMeta, AudioError> {
    let label = path.display().to_string();
    let io_err = |source: std::io::Error| AudioError::Io {
        path: label.clone(),
        source,
    };

    let mut file = File::open(path).map_err(io_err)?;
    let header = inspect_wav_header_from_file(&mut file, &label)?;
    let gain = gain.clamp(0.0, 4.0);

    let prime_count = (prime_frames as u64).min(header.total_frames) as usize;
    let mut prime = vec![0.0f32; prime_count];
    if prime_count > 0 {
        file.seek(SeekFrom::Start(header.data_offset))
            .map_err(io_err)?;
        let frame_bytes = header.frame_bytes() as usize;
        let max_stack_frames = (PRIME_READ_STACK_BYTES / frame_bytes).max(1);
        let mut raw_buf = [0u8; PRIME_READ_STACK_BYTES];
        let mut decoded_so_far = 0usize;
        while decoded_so_far < prime_count {
            let take = (prime_count - decoded_so_far).min(max_stack_frames);
            let byte_len = take * frame_bytes;
            file.read_exact(&mut raw_buf[..byte_len]).map_err(io_err)?;
            let n = decode_pcm_frames_to_mono(
                &raw_buf[..byte_len],
                header.channels,
                header.bits_per_sample,
                gain,
                &mut prime[decoded_so_far..decoded_so_far + take],
            );
            decoded_so_far += n;
        }
    }

    Ok(StreamClipMeta {
        path: path.to_path_buf(),
        header,
        #[cfg(not(target_arch = "wasm32"))]
        gain,
        prime: prime.into_boxed_slice(),
    })
}

/// Per-voice `Copy` streaming cursor stored inside `MixerVoice` (zero heap ownership).
#[derive(Debug, Clone, Copy)]
pub(crate) struct StreamVoiceState {
    pub slot_index: usize,
    pub generation: u64,
    pub clip_index: usize,
    pub start_frac: f64,
    pub prime_len: u64,
    pub total_frames: u64,
    pub buffering: bool,
    pub last_output_sample: f32,
    pub resume_from_sample: f32,
    pub resume_ramp_pos: u16,
    pub resume_ramp_len: u16,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum StreamSample {
    Ready(f32, f32),
    Underrun { entered: bool },
    Finished,
}

#[derive(Debug, Clone, Copy)]
struct SlotCommand {
    generation: u64,
    active: bool,
    epoch: u64,
    clip_idx: usize,
    start_frame: u64,
    looping: bool,
}

#[repr(align(64))]
#[derive(Debug)]
struct CachePadded<T>(T);

/// One pre-allocated lock-free SPSC stream slot shared between the mixer and the single worker.
#[derive(Debug)]
pub(crate) struct StreamSlot {
    cmd_seq: AtomicU64,
    cmd_gen: AtomicU64,
    cmd_active: AtomicBool,
    cmd_epoch: AtomicU64,
    cmd_clip_idx: AtomicUsize,
    cmd_start_frame: AtomicU64,
    cmd_looping: AtomicBool,

    cancelled_gen: AtomicU64,

    buf: Box<[AtomicU32]>,
    mask: usize,
    capacity: usize,

    read_pos: CachePadded<AtomicU64>,
    write_pos: CachePadded<AtomicU64>,
    worker_gen: AtomicU64,
    eof: AtomicBool,
    io_error: AtomicBool,
}

impl StreamSlot {
    #[cfg(not(target_arch = "wasm32"))]
    fn new(capacity: usize) -> Self {
        debug_assert!(capacity.is_power_of_two() && capacity >= MIN_STREAM_RING_SAMPLES);
        let mut buf = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            buf.push(AtomicU32::new(0));
        }
        Self {
            cmd_seq: AtomicU64::new(0),
            cmd_gen: AtomicU64::new(0),
            cmd_active: AtomicBool::new(false),
            cmd_epoch: AtomicU64::new(0),
            cmd_clip_idx: AtomicUsize::new(0),
            cmd_start_frame: AtomicU64::new(0),
            cmd_looping: AtomicBool::new(false),
            cancelled_gen: AtomicU64::new(0),
            buf: buf.into_boxed_slice(),
            mask: capacity - 1,
            capacity,
            read_pos: CachePadded(AtomicU64::new(0)),
            write_pos: CachePadded(AtomicU64::new(0)),
            worker_gen: AtomicU64::new(0),
            eof: AtomicBool::new(false),
            io_error: AtomicBool::new(false),
        }
    }

    #[inline]
    fn write_command(&self, cmd: SlotCommand) {
        let seq = self.cmd_seq.load(Ordering::Relaxed);
        self.cmd_seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        // Prevent payload stores from reordering ahead of the odd sequence marker on weakly ordered CPUs.
        std::sync::atomic::fence(Ordering::Release);
        self.cmd_gen.store(cmd.generation, Ordering::Relaxed);
        self.cmd_active.store(cmd.active, Ordering::Relaxed);
        self.cmd_epoch.store(cmd.epoch, Ordering::Relaxed);
        self.cmd_clip_idx.store(cmd.clip_idx, Ordering::Relaxed);
        self.cmd_start_frame
            .store(cmd.start_frame, Ordering::Relaxed);
        self.cmd_looping.store(cmd.looping, Ordering::Relaxed);
        self.cmd_seq.store(seq.wrapping_add(2), Ordering::Release);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn read_command(&self) -> SlotCommand {
        loop {
            let s1 = self.cmd_seq.load(Ordering::Acquire);
            if s1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let cmd = SlotCommand {
                generation: self.cmd_gen.load(Ordering::Relaxed),
                active: self.cmd_active.load(Ordering::Relaxed),
                epoch: self.cmd_epoch.load(Ordering::Relaxed),
                clip_idx: self.cmd_clip_idx.load(Ordering::Relaxed),
                start_frame: self.cmd_start_frame.load(Ordering::Relaxed),
                looping: self.cmd_looping.load(Ordering::Relaxed),
            };
            std::sync::atomic::fence(Ordering::Acquire);
            let s2 = self.cmd_seq.load(Ordering::Relaxed);
            if s1 == s2 {
                return cmd;
            }
            std::hint::spin_loop();
        }
    }

    #[inline]
    pub(crate) fn is_worker_ready(&self, generation: u64) -> bool {
        self.worker_gen.load(Ordering::Acquire) == generation
    }

    #[inline]
    pub(crate) fn write_pos_acquire(&self) -> u64 {
        self.write_pos.0.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn read_pos_relaxed(&self) -> u64 {
        self.read_pos.0.load(Ordering::Relaxed)
    }

    #[inline]
    pub(crate) fn peek(&self, offset: u64) -> f32 {
        let bits = self.buf[(offset as usize) & self.mask].load(Ordering::Relaxed);
        f32::from_bits(bits)
    }

    #[inline]
    pub(crate) fn commit_read_pos(&self, read_pos: u64) {
        self.read_pos.0.store(read_pos, Ordering::Release);
    }

    #[inline]
    pub(crate) fn available_for_consumer(&self) -> usize {
        let w = self.write_pos.0.load(Ordering::Acquire);
        let r = self.read_pos.0.load(Ordering::Relaxed);
        w.saturating_sub(r) as usize
    }

    #[inline]
    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn write_samples(&self, start_w: u64, samples: &[f32]) {
        for (i, &sample) in samples.iter().enumerate() {
            let idx = ((start_w + i as u64) as usize) & self.mask;
            self.buf[idx].store(sample.to_bits(), Ordering::Relaxed);
        }
        self.write_pos
            .0
            .store(start_w + samples.len() as u64, Ordering::Release);
    }
}

/// Read `(s0, s1)` for source indices `(idx0, idx1)` without blocking, I/O, or allocation.
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn sample_stream_pair(
    prime: &[f32],
    prime_len: u64,
    total_frames: u64,
    looping: bool,
    slot: &StreamSlot,
    generation: u64,
    idx0: u64,
    idx1: u64,
    buffering: &mut bool,
    resume_watermark: usize,
    new_read_pos: &mut Option<u64>,
) -> StreamSample {
    if idx1 < prime_len {
        return StreamSample::Ready(prime[idx0 as usize], prime[idx1 as usize]);
    }

    if idx0 < prime_len {
        let s0 = prime[idx0 as usize];
        if prime_len >= total_frames {
            let s1 = if looping { prime[0] } else { s0 };
            return StreamSample::Ready(s0, s1);
        }
        if slot.worker_gen.load(Ordering::Acquire) != generation {
            let entered = !*buffering;
            *buffering = true;
            return StreamSample::Underrun { entered };
        }
        let w = slot.write_pos.0.load(Ordering::Acquire);
        let eof = slot.eof.load(Ordering::Acquire);
        let err = slot.io_error.load(Ordering::Acquire);
        if w > 0 {
            if *buffering {
                if !eof && !err && (w as usize) < resume_watermark.max(2) {
                    return StreamSample::Underrun { entered: false };
                }
                *buffering = false;
            }
            return StreamSample::Ready(s0, slot.peek(0));
        }
        if eof || err {
            return StreamSample::Ready(s0, s0);
        }
        let entered = !*buffering;
        *buffering = true;
        return StreamSample::Underrun { entered };
    }

    if !looping && prime_len >= total_frames {
        return StreamSample::Finished;
    }

    let off0 = idx0 - prime_len;
    let off1 = off0 + 1;

    if slot.worker_gen.load(Ordering::Acquire) != generation {
        let entered = !*buffering;
        *buffering = true;
        return StreamSample::Underrun { entered };
    }

    let w = slot.write_pos.0.load(Ordering::Acquire);
    let eof = slot.eof.load(Ordering::Acquire);
    let err = slot.io_error.load(Ordering::Acquire);

    let clamped_r = off0.min(w);
    *new_read_pos = Some(clamped_r);

    if *buffering {
        let avail = w.saturating_sub(off0) as usize;
        if !eof && !err && avail < resume_watermark.max(2) {
            return StreamSample::Underrun { entered: false };
        }
        *buffering = false;
    }

    if off1 < w {
        StreamSample::Ready(slot.peek(off0), slot.peek(off1))
    } else if off0 < w {
        if eof || err {
            let s0 = slot.peek(off0);
            StreamSample::Ready(s0, s0)
        } else {
            let entered = !*buffering;
            *buffering = true;
            StreamSample::Underrun { entered }
        }
    } else if eof || err {
        StreamSample::Finished
    } else {
        let entered = !*buffering;
        *buffering = true;
        StreamSample::Underrun { entered }
    }
}

#[derive(Debug)]
struct StreamShared {
    #[cfg(not(target_arch = "wasm32"))]
    config: StreamAudioConfig,
    slots: Box<[StreamSlot]>,
    #[cfg(not(target_arch = "wasm32"))]
    clip_table_epoch: AtomicU64,
    #[cfg(not(target_arch = "wasm32"))]
    clip_table: Mutex<(u64, Arc<[StreamClipMeta]>)>,
    #[cfg(not(target_arch = "wasm32"))]
    shutdown: AtomicBool,
    #[cfg(not(target_arch = "wasm32"))]
    wake_pending: AtomicBool,
    #[cfg(not(target_arch = "wasm32"))]
    worker_parked: AtomicBool,
    total_samples_decoded: AtomicU64,
    total_bytes_read: AtomicU64,
    underrun_events: AtomicU64,
    underrun_frames: AtomicU64,
    io_errors: AtomicU64,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pause_worker: AtomicBool,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pause_before_slot_scan: AtomicBool,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    reached_slot_scan: AtomicBool,
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn wake_shared(shared: &StreamShared, thread: &std::thread::Thread) {
    shared.wake_pending.store(true, Ordering::SeqCst);
    if shared.worker_parked.swap(false, Ordering::SeqCst) {
        thread.unpark();
    }
}

/// Pre-allocated worker pool built off the audio mutex so initial scene streaming startup
/// never allocates ring buffers or spawns OS threads while holding a callback lock.
#[derive(Debug)]
pub(crate) struct PreparedStreamWorker {
    #[cfg(not(target_arch = "wasm32"))]
    config: StreamAudioConfig,
    #[cfg(not(target_arch = "wasm32"))]
    shared: Arc<StreamShared>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<JoinHandle<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    epoch: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PreparedStreamWorker {
    fn drop(&mut self) {
        if let Some(handle) = self.worker.take() {
            #[cfg(test)]
            {
                self.shared.pause_worker.store(false, Ordering::Release);
                self.shared
                    .pause_before_slot_scan
                    .store(false, Ordering::Release);
            }
            self.shared.shutdown.store(true, Ordering::Release);
            self.shared.wake_pending.store(true, Ordering::SeqCst);
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

#[derive(Debug)]
enum StreamReplaceCleanupInner {
    #[cfg(not(target_arch = "wasm32"))]
    Shutdown {
        shared: Arc<StreamShared>,
        worker: Option<JoinHandle<()>>,
        _old_local_clips: Arc<[StreamClipMeta]>,
    },
    #[cfg(not(target_arch = "wasm32"))]
    WaitCancelAck {
        shared: Arc<StreamShared>,
        worker_thread: std::thread::Thread,
        cancel_gen: u64,
        slot_count: usize,
        _old_local_clips: Arc<[StreamClipMeta]>,
        _old_table_clips: Option<Arc<[StreamClipMeta]>>,
        unused_worker: Option<PreparedStreamWorker>,
    },
}

/// Deferred off-lock cleanup produced by [`StreamEngine::begin_replace_clips`].
#[derive(Debug)]
pub(crate) struct StreamReplaceCleanup(Option<StreamReplaceCleanupInner>);

impl StreamReplaceCleanup {
    pub(crate) fn none() -> Self {
        Self(None)
    }

    pub(crate) fn finish(&mut self) {
        let Some(inner) = self.0.take() else {
            return;
        };
        #[cfg(target_arch = "wasm32")]
        let _ = inner;
        #[cfg(not(target_arch = "wasm32"))]
        match inner {
            StreamReplaceCleanupInner::Shutdown {
                shared,
                mut worker,
                _old_local_clips,
            } => {
                #[cfg(test)]
                {
                    shared.pause_worker.store(false, Ordering::Release);
                    shared
                        .pause_before_slot_scan
                        .store(false, Ordering::Release);
                }
                shared.shutdown.store(true, Ordering::Release);
                shared.wake_pending.store(true, Ordering::SeqCst);
                if let Some(handle) = worker.take() {
                    handle.thread().unpark();
                    let _ = handle.join();
                }
                drop(_old_local_clips);
            }
            StreamReplaceCleanupInner::WaitCancelAck {
                shared,
                worker_thread,
                cancel_gen,
                slot_count,
                _old_local_clips,
                _old_table_clips,
                unused_worker,
            } => {
                let deadline = Instant::now() + CANCEL_ACK_TIMEOUT;
                loop {
                    let all_acked = shared
                        .slots
                        .iter()
                        .take(slot_count)
                        .all(|slot| slot.worker_gen.load(Ordering::Acquire) >= cancel_gen);
                    if all_acked || Instant::now() >= deadline {
                        break;
                    }
                    wake_shared(&shared, &worker_thread);
                    std::thread::sleep(Duration::from_millis(1));
                }
                drop(unused_worker);
                drop(_old_table_clips);
                drop(_old_local_clips);
            }
        }
    }
}

impl Drop for StreamReplaceCleanup {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Bounded streaming slot pool and dedicated background decoder thread.
#[derive(Debug)]
pub(crate) struct StreamEngine {
    config: StreamAudioConfig,
    shared: Option<Arc<StreamShared>>,
    local_clips: Arc<[StreamClipMeta]>,
    epoch: u64,
    next_gen: u64,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<JoinHandle<()>>,
}

impl StreamEngine {
    pub(crate) fn new(config: StreamAudioConfig) -> Self {
        Self {
            config: config.sanitized(),
            shared: None,
            local_clips: Arc::from(Vec::<StreamClipMeta>::new()),
            epoch: 0,
            next_gen: 1,
            #[cfg(not(target_arch = "wasm32"))]
            worker: None,
        }
    }

    pub(crate) fn config(&self) -> StreamAudioConfig {
        self.config
    }

    pub(crate) fn resume_watermark(&self) -> usize {
        self.config.resume_watermark_samples
    }

    pub(crate) fn refill_wake_watermark(&self) -> usize {
        self.config
            .ring_capacity_samples
            .saturating_sub(self.config.chunk_frames)
    }

    pub(crate) fn max_active_streams(&self) -> usize {
        self.config.max_active_streams
    }

    #[inline]
    pub(crate) fn clip_prime(&self, clip_index: usize) -> &[f32] {
        self.local_clips
            .get(clip_index)
            .map(|c| c.prime.as_ref())
            .unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn slot(&self, slot_index: usize) -> &StreamSlot {
        &self
            .shared
            .as_ref()
            .expect("stream slot requested without active stream pool")
            .slots[slot_index]
    }

    #[inline]
    pub(crate) fn has_active_pool(&self) -> bool {
        self.shared.is_some()
    }

    #[inline]
    pub(crate) fn record_underrun_event(&self) {
        if let Some(shared) = &self.shared {
            shared.underrun_events.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[inline]
    pub(crate) fn record_underrun_frame(&self) {
        if let Some(shared) = &self.shared {
            shared.underrun_frames.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Spawn a fresh streaming slot pool and background worker off the mixer lock.
    pub(crate) fn prepare_worker(
        config: StreamAudioConfig,
        clips: &Arc<[StreamClipMeta]>,
    ) -> Result<PreparedStreamWorker, AudioError> {
        #[cfg(target_arch = "wasm32")]
        {
            let first_path = clips
                .first()
                .map(|c| c.path.display().to_string())
                .unwrap_or_default();
            let _ = config;
            Err(AudioError::UnsupportedStream {
                path: first_path,
                message: "disk audio streaming is only supported on native targets".to_string(),
            })
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let config = config.sanitized();
            let epoch = 1u64;
            let mut slots = Vec::with_capacity(config.max_active_streams);
            for _ in 0..config.max_active_streams {
                slots.push(StreamSlot::new(config.ring_capacity_samples));
            }
            let shared = Arc::new(StreamShared {
                config,
                slots: slots.into_boxed_slice(),
                clip_table_epoch: AtomicU64::new(epoch),
                clip_table: Mutex::new((epoch, clips.clone())),
                shutdown: AtomicBool::new(false),
                wake_pending: AtomicBool::new(false),
                worker_parked: AtomicBool::new(false),
                total_samples_decoded: AtomicU64::new(0),
                total_bytes_read: AtomicU64::new(0),
                underrun_events: AtomicU64::new(0),
                underrun_frames: AtomicU64::new(0),
                io_errors: AtomicU64::new(0),
                #[cfg(test)]
                pause_worker: AtomicBool::new(false),
                #[cfg(test)]
                pause_before_slot_scan: AtomicBool::new(false),
                #[cfg(test)]
                reached_slot_scan: AtomicBool::new(false),
            });
            let worker_shared = shared.clone();
            let handle = std::thread::Builder::new()
                .name("kardyn-audio-stream".to_string())
                .spawn(move || stream_worker_main(worker_shared))
                .map_err(|source| AudioError::Io {
                    path: "kardyn-audio-stream".to_string(),
                    source,
                })?;
            Ok(PreparedStreamWorker {
                config,
                shared,
                worker: Some(handle),
                epoch,
            })
        }
    }

    /// Replace the loaded streaming clip table without sleeping, joining threads, or
    /// dropping old clip buffers while holding an outer mixer lock.
    ///
    /// Call [`StreamReplaceCleanup::finish`] (or drop the returned token) after releasing any
    /// real-time audio lock so old file handles close and retired workers join cleanly.
    pub(crate) fn begin_replace_clips(
        &mut self,
        clips: Arc<[StreamClipMeta]>,
        prepared_worker: Option<PreparedStreamWorker>,
    ) -> Result<StreamReplaceCleanup, AudioError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(worker) = &prepared_worker
            && worker.config != self.config
        {
            return Err(AudioError::UnsupportedStream {
                path: clips
                    .first()
                    .map(|c| c.path.display().to_string())
                    .unwrap_or_else(|| "kardyn-audio-stream".to_string()),
                message: "prepared stream worker config does not match target mixer config"
                    .to_string(),
            });
        }

        if clips.is_empty() {
            let old_local_clips = std::mem::replace(
                &mut self.local_clips,
                Arc::from(Vec::<StreamClipMeta>::new()),
            );
            #[cfg(not(target_arch = "wasm32"))]
            {
                let old_shared = self.shared.take();
                let old_worker = self.worker.take();
                if let Some(shared) = old_shared {
                    #[cfg(test)]
                    {
                        shared.pause_worker.store(false, Ordering::Release);
                        shared
                            .pause_before_slot_scan
                            .store(false, Ordering::Release);
                    }
                    shared.shutdown.store(true, Ordering::Release);
                    shared.wake_pending.store(true, Ordering::SeqCst);
                    if let Some(handle) = &old_worker {
                        handle.thread().unpark();
                    }
                    return Ok(StreamReplaceCleanup(Some(
                        StreamReplaceCleanupInner::Shutdown {
                            shared,
                            worker: old_worker,
                            _old_local_clips: old_local_clips,
                        },
                    )));
                }
            }
            let _ = (old_local_clips, prepared_worker);
            return Ok(StreamReplaceCleanup::none());
        }

        #[cfg(target_arch = "wasm32")]
        {
            let _ = prepared_worker;
            let first_path = clips[0].path.display().to_string();
            return Err(AudioError::UnsupportedStream {
                path: first_path,
                message: "disk audio streaming is only supported on native targets".to_string(),
            });
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.shared.is_none() {
                let mut prepared = match prepared_worker {
                    Some(worker) => worker,
                    None => Self::prepare_worker(self.config, &clips)?,
                };
                self.epoch = prepared.epoch;
                self.next_gen = 1;
                self.shared = Some(prepared.shared.clone());
                self.worker = prepared.worker.take();
                self.local_clips = clips;
                return Ok(StreamReplaceCleanup::none());
            }

            self.epoch = self.epoch.wrapping_add(1).max(1);
            let cancel_gen = self.alloc_gen();
            let slot_count = self.config.max_active_streams;
            let old_local_clips = std::mem::replace(&mut self.local_clips, clips.clone());
            let mut old_table_clips = None;
            if let Some(shared) = &self.shared {
                for slot in shared.slots.iter() {
                    slot.cancelled_gen.fetch_max(cancel_gen, Ordering::Release);
                    slot.write_command(SlotCommand {
                        generation: cancel_gen,
                        active: false,
                        epoch: self.epoch,
                        clip_idx: 0,
                        start_frame: 0,
                        looping: false,
                    });
                }
                if let Ok(mut guard) = shared.clip_table.lock() {
                    old_table_clips = Some(std::mem::replace(&mut *guard, (self.epoch, clips)).1);
                }
                shared.clip_table_epoch.store(self.epoch, Ordering::Release);
            }
            self.wake_worker();

            if let (Some(shared), Some(handle)) = (&self.shared, &self.worker) {
                return Ok(StreamReplaceCleanup(Some(
                    StreamReplaceCleanupInner::WaitCancelAck {
                        shared: shared.clone(),
                        worker_thread: handle.thread().clone(),
                        cancel_gen,
                        slot_count,
                        _old_local_clips: old_local_clips,
                        _old_table_clips: old_table_clips,
                        unused_worker: prepared_worker,
                    },
                )));
            }

            Ok(StreamReplaceCleanup::none())
        }
    }

    /// Replace the loaded streaming clip table synchronously.
    ///
    /// If `clips` is empty, shuts down any active worker and releases the ring pool so
    /// non-streaming scenes incur zero thread and memory overhead.
    #[cfg(test)]
    pub(crate) fn replace_clips(&mut self, clips: Vec<StreamClipMeta>) -> Result<(), AudioError> {
        let mut cleanup = self.begin_replace_clips(Arc::from(clips), None)?;
        cleanup.finish();
        Ok(())
    }

    fn alloc_gen(&mut self) -> u64 {
        let generation = self.next_gen;
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        generation
    }

    /// Assign a streaming clip to a pre-allocated slot (zero allocation, non-blocking).
    pub(crate) fn start_slot(
        &mut self,
        slot_index: usize,
        clip_index: usize,
        start_frame: u64,
        looping: bool,
    ) -> u64 {
        let generation = self.alloc_gen();
        let epoch = self.epoch;
        if let Some(shared) = &self.shared {
            let slot = &shared.slots[slot_index];
            slot.write_command(SlotCommand {
                generation,
                active: true,
                epoch,
                clip_idx: clip_index,
                start_frame,
                looping,
            });
        }
        self.wake_worker();
        generation
    }

    /// Cancel a slot from `trigger` / `clear_voices` (zero allocation, non-blocking).
    pub(crate) fn cancel_slot(&mut self, slot_index: usize) {
        let generation = self.alloc_gen();
        let epoch = self.epoch;
        if let Some(shared) = &self.shared {
            let slot = &shared.slots[slot_index];
            slot.cancelled_gen.fetch_max(generation, Ordering::Release);
            slot.write_command(SlotCommand {
                generation,
                active: false,
                epoch,
                clip_idx: 0,
                start_frame: 0,
                looping: false,
            });
        }
        self.wake_worker();
    }

    /// Cancel all active slots (zero allocation, non-blocking).
    pub(crate) fn cancel_all_slots(&mut self) {
        let count = self.shared.as_ref().map(|s| s.slots.len()).unwrap_or(0);
        if count == 0 {
            return;
        }
        let epoch = self.epoch;
        for slot_index in 0..count {
            let generation = self.alloc_gen();
            if let Some(shared) = &self.shared {
                let slot = &shared.slots[slot_index];
                slot.cancelled_gen.fetch_max(generation, Ordering::Release);
                slot.write_command(SlotCommand {
                    generation,
                    active: false,
                    epoch,
                    clip_idx: 0,
                    start_frame: 0,
                    looping: false,
                });
            }
        }
        self.wake_worker();
    }

    /// Fast cancel invoked from the render path when a voice finishes (1 atomic store, zero alloc).
    #[inline]
    pub(crate) fn cancel_slot_fast(&self, slot_index: usize, generation: u64) {
        if let Some(shared) = &self.shared {
            shared.slots[slot_index]
                .cancelled_gen
                .fetch_max(generation, Ordering::Release);
            self.wake_worker();
        }
    }

    #[inline]
    pub(crate) fn wake_worker(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(shared), Some(handle)) = (&self.shared, &self.worker) {
            wake_shared(shared, handle.thread());
        }
    }

    /// Block off the audio thread until all provided active `(slot_index, generation)` streams
    /// have filled their ring buffers or reached EOF/error.
    pub(crate) fn wait_for_prefill(
        &self,
        active_slots: &[(usize, u64)],
        timeout: Duration,
    ) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (active_slots, timeout);
            true
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if active_slots.is_empty() {
                return true;
            }
            let Some(shared) = &self.shared else {
                return true;
            };
            let target_fill = self
                .config
                .ring_capacity_samples
                .saturating_sub(self.config.chunk_frames);
            let deadline = Instant::now() + timeout;
            self.wake_worker();
            loop {
                let all_ready = active_slots.iter().all(|&(slot_idx, generation)| {
                    let slot = &shared.slots[slot_idx];
                    if slot.worker_gen.load(Ordering::Acquire) != generation {
                        return false;
                    }
                    if slot.eof.load(Ordering::Acquire) || slot.io_error.load(Ordering::Acquire) {
                        return true;
                    }
                    let w = slot.write_pos.0.load(Ordering::Acquire);
                    let r = slot.read_pos.0.load(Ordering::Acquire);
                    w.saturating_sub(r) as usize >= target_fill
                });
                if all_ready {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                self.wake_worker();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    pub(crate) fn stats(&self, active_streams: usize) -> StreamAudioStats {
        let resident_prime_bytes: usize = self
            .local_clips
            .iter()
            .map(|c| c.prime.len() * std::mem::size_of::<f32>())
            .sum();
        let Some(shared) = &self.shared else {
            return StreamAudioStats {
                loaded_stream_clips: self.local_clips.len(),
                max_active_streams: self.config.max_active_streams,
                active_streams,
                ring_capacity_samples: self.config.ring_capacity_samples,
                resident_ring_bytes: 0,
                resident_prime_bytes,
                total_samples_decoded: 0,
                total_bytes_read: 0,
                underrun_events: 0,
                underrun_frames: 0,
                io_errors: 0,
                worker_running: false,
            };
        };
        #[cfg(not(target_arch = "wasm32"))]
        let worker_running = self.worker.is_some();
        #[cfg(target_arch = "wasm32")]
        let worker_running = false;
        StreamAudioStats {
            loaded_stream_clips: self.local_clips.len(),
            max_active_streams: self.config.max_active_streams,
            active_streams,
            ring_capacity_samples: self.config.ring_capacity_samples,
            resident_ring_bytes: shared.slots.len()
                * self.config.ring_capacity_samples
                * std::mem::size_of::<f32>(),
            resident_prime_bytes,
            total_samples_decoded: shared.total_samples_decoded.load(Ordering::Relaxed),
            total_bytes_read: shared.total_bytes_read.load(Ordering::Relaxed),
            underrun_events: shared.underrun_events.load(Ordering::Relaxed),
            underrun_frames: shared.underrun_frames.load(Ordering::Relaxed),
            io_errors: shared.io_errors.load(Ordering::Relaxed),
            worker_running,
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn set_worker_paused_for_test(&self, paused: bool) {
        if let Some(shared) = &self.shared {
            shared.pause_worker.store(paused, Ordering::Release);
            if !paused {
                self.wake_worker();
            }
        }
    }

    fn shutdown_worker(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(shared) = &self.shared {
                #[cfg(test)]
                {
                    shared.pause_worker.store(false, Ordering::Release);
                    shared
                        .pause_before_slot_scan
                        .store(false, Ordering::Release);
                }
                shared.shutdown.store(true, Ordering::Release);
                shared.wake_pending.store(true, Ordering::SeqCst);
            }
            if let Some(handle) = self.worker.take() {
                handle.thread().unpark();
                let _ = handle.join();
            }
        }
        self.shared = None;
    }
}

impl Drop for StreamEngine {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct WorkerSlotState {
    generation: u64,
    active: bool,
    file: Option<File>,
    header: WavStreamHeader,
    gain: f32,
    looping: bool,
    frame_cursor: u64,
    eof: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for WorkerSlotState {
    fn default() -> Self {
        Self {
            generation: 0,
            active: false,
            file: None,
            header: WavStreamHeader {
                sample_rate: 44_100,
                channels: 1,
                bits_per_sample: 16,
                data_offset: 0,
                data_len: 0,
                total_frames: 0,
            },
            gain: 1.0,
            looping: false,
            frame_cursor: 0,
            eof: false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodeStepResult {
    Idle,
    Decoded,
    Preempted,
}

#[cfg(not(target_arch = "wasm32"))]
fn decode_chunk_into_slot(
    shared: &StreamShared,
    slot: &StreamSlot,
    local: &mut WorkerSlotState,
    max_frames: usize,
    raw_scratch: &mut [u8],
    f32_scratch: &mut [f32],
) -> DecodeStepResult {
    if !local.active || local.eof || max_frames == 0 {
        return DecodeStepResult::Idle;
    }
    let Some(file) = local.file.as_mut() else {
        local.active = false;
        return DecodeStepResult::Idle;
    };

    let frame_bytes = local.header.frame_bytes() as usize;
    let total_frames = local.header.total_frames;
    if frame_bytes == 0 || total_frames == 0 {
        local.eof = true;
        local.active = false;
        local.file = None;
        slot.eof.store(true, Ordering::Release);
        return DecodeStepResult::Decoded;
    }

    let mut produced = 0usize;
    let mut bytes_read_total = 0u64;
    let mut hit_eof = false;
    let mut hit_err = false;

    while produced < max_frames {
        if slot.cmd_gen.load(Ordering::Acquire) != local.generation
            || slot.cancelled_gen.load(Ordering::Acquire) >= local.generation
        {
            local.active = false;
            local.file = None;
            return DecodeStepResult::Preempted;
        }
        let remaining_in_file = total_frames.saturating_sub(local.frame_cursor);
        if remaining_in_file == 0 {
            if local.looping {
                local.frame_cursor = 0;
                if file
                    .seek(SeekFrom::Start(local.header.data_offset))
                    .is_err()
                {
                    hit_err = true;
                    break;
                }
                continue;
            } else {
                hit_eof = true;
                break;
            }
        }

        let max_by_raw = raw_scratch.len() / frame_bytes;
        let take = (max_frames - produced)
            .min(remaining_in_file.min(usize::MAX as u64) as usize)
            .min(max_by_raw);
        let byte_len = take * frame_bytes;
        if file.read_exact(&mut raw_scratch[..byte_len]).is_err() {
            hit_err = true;
            break;
        }
        bytes_read_total += byte_len as u64;
        let decoded = decode_pcm_frames_to_mono(
            &raw_scratch[..byte_len],
            local.header.channels,
            local.header.bits_per_sample,
            local.gain,
            &mut f32_scratch[produced..produced + take],
        );
        produced += decoded;
        local.frame_cursor += decoded as u64;

        if local.frame_cursor >= total_frames {
            if local.looping {
                local.frame_cursor = 0;
                if file
                    .seek(SeekFrom::Start(local.header.data_offset))
                    .is_err()
                {
                    hit_err = true;
                    break;
                }
            } else {
                hit_eof = true;
                break;
            }
        }
    }

    // Re-check generation before touching the ring buffer so superseded commands are discarded
    // and their file handles close immediately.
    if slot.cmd_gen.load(Ordering::Acquire) != local.generation
        || slot.cancelled_gen.load(Ordering::Acquire) >= local.generation
    {
        local.active = false;
        local.file = None;
        return DecodeStepResult::Preempted;
    }

    if produced > 0 {
        let w = slot.write_pos.0.load(Ordering::Relaxed);
        slot.write_samples(w, &f32_scratch[..produced]);
        shared
            .total_samples_decoded
            .fetch_add(produced as u64, Ordering::Relaxed);
        shared
            .total_bytes_read
            .fetch_add(bytes_read_total, Ordering::Relaxed);
    }

    if hit_err {
        local.active = false;
        local.file = None;
        shared.io_errors.fetch_add(1, Ordering::Relaxed);
        slot.io_error.store(true, Ordering::Release);
        return DecodeStepResult::Decoded;
    }

    if hit_eof {
        local.eof = true;
        local.active = false;
        local.file = None;
        slot.eof.store(true, Ordering::Release);
    }

    if produced > 0 || hit_eof {
        DecodeStepResult::Decoded
    } else {
        DecodeStepResult::Idle
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn refresh_worker_clip_table(
    shared: &StreamShared,
    local_epoch: &mut u64,
    local_clips: &mut Arc<[StreamClipMeta]>,
) {
    let next = shared
        .clip_table
        .lock()
        .ok()
        .map(|guard| (guard.0, guard.1.clone()));
    if let Some((epoch, clips)) = next {
        *local_epoch = epoch;
        *local_clips = clips;
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn stream_worker_main(shared: Arc<StreamShared>) {
    let slot_count = shared.slots.len();
    let chunk_frames = shared.config.chunk_frames;
    let mut states: Vec<WorkerSlotState> = (0..slot_count)
        .map(|_| WorkerSlotState::default())
        .collect();
    // Pre-allocate reusable decode buffers once on the worker thread (max 2 ch * 2 bytes = 4 B/frame).
    let mut raw_scratch = vec![0u8; chunk_frames * 4];
    let mut f32_scratch = vec![0.0f32; chunk_frames];

    let mut local_epoch = 0u64;
    let mut local_clips: Arc<[StreamClipMeta]> = Arc::from(Vec::<StreamClipMeta>::new());

    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }

        #[cfg(test)]
        if shared.pause_worker.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }

        let current_epoch = shared.clip_table_epoch.load(Ordering::Acquire);
        if current_epoch != local_epoch {
            refresh_worker_clip_table(&shared, &mut local_epoch, &mut local_clips);
        }

        #[cfg(test)]
        if shared.pause_before_slot_scan.load(Ordering::Acquire) {
            shared.reached_slot_scan.store(true, Ordering::Release);
            while shared.pause_before_slot_scan.load(Ordering::Acquire)
                && !shared.shutdown.load(Ordering::Acquire)
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            if shared.shutdown.load(Ordering::Acquire) {
                break;
            }
        }

        let mut did_work = false;

        for idx in 0..slot_count {
            if shared.shutdown.load(Ordering::Acquire) {
                break;
            }
            let slot = &shared.slots[idx];
            let local = &mut states[idx];
            let cmd = slot.read_command();

            if cmd.generation != local.generation {
                did_work = true;
                local.file = None;
                local.active = false;
                local.eof = false;
                local.generation = cmd.generation;

                // Consumer does not access ring pointers while worker_gen != cmd.generation.
                slot.read_pos.0.store(0, Ordering::Relaxed);
                slot.write_pos.0.store(0, Ordering::Relaxed);
                slot.eof.store(false, Ordering::Relaxed);
                slot.io_error.store(false, Ordering::Relaxed);

                if !cmd.active || slot.cancelled_gen.load(Ordering::Acquire) >= cmd.generation {
                    slot.worker_gen.store(cmd.generation, Ordering::Release);
                    continue;
                }

                // Refresh clip table on demand if replace_clips advanced the epoch mid-scan.
                if cmd.epoch > local_epoch {
                    refresh_worker_clip_table(&shared, &mut local_epoch, &mut local_clips);
                }

                if cmd.epoch != local_epoch {
                    // Superseded command from an older scene epoch: finish cleanly without an I/O error.
                    local.eof = true;
                    slot.eof.store(true, Ordering::Relaxed);
                    slot.worker_gen.store(cmd.generation, Ordering::Release);
                    continue;
                }

                let Some(meta) = local_clips.get(cmd.clip_idx) else {
                    slot.io_error.store(true, Ordering::Relaxed);
                    slot.worker_gen.store(cmd.generation, Ordering::Release);
                    continue;
                };

                let total_frames = meta.header.total_frames;
                if total_frames == 0 || (!cmd.looping && cmd.start_frame >= total_frames) {
                    local.eof = true;
                    slot.eof.store(true, Ordering::Relaxed);
                    slot.worker_gen.store(cmd.generation, Ordering::Release);
                    continue;
                }

                let start_frame = if cmd.looping {
                    cmd.start_frame % total_frames
                } else {
                    cmd.start_frame
                };

                match File::open(&meta.path) {
                    Ok(mut file) => {
                        let byte_offset =
                            meta.header.data_offset + start_frame * meta.header.frame_bytes();
                        if file.seek(SeekFrom::Start(byte_offset)).is_err() {
                            shared.io_errors.fetch_add(1, Ordering::Relaxed);
                            slot.io_error.store(true, Ordering::Relaxed);
                            slot.worker_gen.store(cmd.generation, Ordering::Release);
                            continue;
                        }
                        local.file = Some(file);
                        local.header = meta.header;
                        local.gain = meta.gain;
                        local.looping = cmd.looping;
                        local.frame_cursor = start_frame;
                        local.active = true;
                        local.eof = false;

                        // Decode the first chunk before publishing worker_gen so data is immediately readable.
                        let first_frames = chunk_frames.min(slot.capacity);
                        decode_chunk_into_slot(
                            &shared,
                            slot,
                            local,
                            first_frames,
                            &mut raw_scratch,
                            &mut f32_scratch,
                        );
                        if slot.cancelled_gen.load(Ordering::Acquire) >= cmd.generation {
                            local.active = false;
                            local.file = None;
                        }
                        slot.worker_gen.store(cmd.generation, Ordering::Release);
                    }
                    Err(_) => {
                        shared.io_errors.fetch_add(1, Ordering::Relaxed);
                        slot.io_error.store(true, Ordering::Relaxed);
                        slot.worker_gen.store(cmd.generation, Ordering::Release);
                    }
                }
                continue;
            }

            if !local.active || local.eof {
                continue;
            }

            if slot.cancelled_gen.load(Ordering::Acquire) >= local.generation {
                local.active = false;
                local.file = None;
                continue;
            }

            let r = slot.read_pos.0.load(Ordering::Acquire);
            let w = slot.write_pos.0.load(Ordering::Relaxed);
            let free = slot.capacity.saturating_sub(w.saturating_sub(r) as usize);
            if free >= chunk_frames {
                let to_decode = free.min(chunk_frames);
                match decode_chunk_into_slot(
                    &shared,
                    slot,
                    local,
                    to_decode,
                    &mut raw_scratch,
                    &mut f32_scratch,
                ) {
                    DecodeStepResult::Decoded | DecodeStepResult::Preempted => {
                        did_work = true;
                    }
                    DecodeStepResult::Idle => {}
                }
            }
        }

        if !did_work {
            let any_active = states.iter().any(|s| s.active && !s.eof);
            shared.worker_parked.store(true, Ordering::SeqCst);
            if shared.wake_pending.swap(false, Ordering::SeqCst)
                || shared.shutdown.load(Ordering::Acquire)
            {
                shared.worker_parked.store(false, Ordering::Relaxed);
                continue;
            }
            if any_active {
                std::thread::park_timeout(WORKER_PARK_TIMEOUT);
            } else {
                std::thread::park();
            }
            shared.worker_parked.store(false, Ordering::Relaxed);
        }
    }

    // Explicitly close all file handles before thread exit.
    for state in &mut states {
        state.file = None;
        state.active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{decode_wav_file, write_wav_mono_i16, write_wav_stereo_i16};
    use std::io::Write;

    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kardyn_audio_stream_{}_{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_wav_8bit(path: &Path, sample_rate: u32, channels: u16, samples: &[u8]) {
        let block_align = channels;
        let data_bytes = samples.len() as u32;
        let mut f = File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&channels.to_le_bytes()).unwrap();
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&(sample_rate * u32::from(block_align)).to_le_bytes())
            .unwrap();
        f.write_all(&block_align.to_le_bytes()).unwrap();
        f.write_all(&8u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        f.write_all(samples).unwrap();
    }

    #[test]
    fn scene_reset_cancels_the_looping_decoder_command() {
        use crate::audio::{AudioClipDesc, AudioEvent, SoftwareMixer};

        let dir = make_temp_dir("reset");
        write_wav_mono_i16(dir.join("loop.wav"), 16000, &[123; 4096]).unwrap();
        let clip = AudioClipDesc {
            name: "loop".into(),
            path: Some("loop.wav".into()),
            frequency_hz: 440.,
            duration_secs: 0.1,
            gain: 1.,
            stream: true,
        };
        let mut mixer = SoftwareMixer::new_streaming(16000, 1., false, Default::default());
        mixer.load_clips(&[clip], Some(&dir)).unwrap();
        let mut event = AudioEvent::one_shot(0, "loop".into(), 1., 1.);
        event.is_music = true;
        event.looping = true;
        mixer.trigger(&event);
        let slot = mixer.voices[0].stream_state.unwrap().slot_index;
        let command =
            |m: &SoftwareMixer| m.stream_engine.as_ref().unwrap().slot(slot).read_command();
        assert!(command(&mixer).active);
        mixer.trigger(&AudioEvent::scene_reset(1));
        assert_eq!(mixer.active_voice_count(), 0);
        assert!(!command(&mixer).active);
        drop(mixer);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn header_inspector_handles_junk_chunks_and_rejects_bad_or_ogg_files() {
        let dir = make_temp_dir("header_inspect");

        // 16-bit stereo WAV with odd-length JUNK chunk before data.
        let wav_path = dir.join("with_junk.wav");
        let pcm: Vec<i16> = vec![1000, -1000, 2000, -2000, 3000, -3000, 4000, -4000];
        let data_bytes = (pcm.len() * 2) as u32;
        let junk = b"abc"; // 3 bytes -> padded to 4
        let riff_size = 4 + (8 + 16) + (8 + 4) + (8 + data_bytes);
        {
            let mut f = File::create(&wav_path).unwrap();
            f.write_all(b"RIFF").unwrap();
            f.write_all(&riff_size.to_le_bytes()).unwrap();
            f.write_all(b"WAVE").unwrap();
            f.write_all(b"fmt ").unwrap();
            f.write_all(&16u32.to_le_bytes()).unwrap();
            f.write_all(&1u16.to_le_bytes()).unwrap();
            f.write_all(&2u16.to_le_bytes()).unwrap();
            f.write_all(&48_000u32.to_le_bytes()).unwrap();
            f.write_all(&(48_000u32 * 4).to_le_bytes()).unwrap();
            f.write_all(&4u16.to_le_bytes()).unwrap();
            f.write_all(&16u16.to_le_bytes()).unwrap();
            f.write_all(b"JUNK").unwrap();
            f.write_all(&3u32.to_le_bytes()).unwrap();
            f.write_all(junk).unwrap();
            f.write_all(&[0u8]).unwrap(); // word alignment pad
            f.write_all(b"data").unwrap();
            f.write_all(&data_bytes.to_le_bytes()).unwrap();
            for s in &pcm {
                f.write_all(&s.to_le_bytes()).unwrap();
            }
        }

        let hdr = inspect_wav_header(&wav_path).unwrap();
        assert_eq!(hdr.sample_rate, 48_000);
        assert_eq!(hdr.channels, 2);
        assert_eq!(hdr.bits_per_sample, 16);
        assert_eq!(hdr.total_frames, 4);
        assert_eq!(hdr.data_len, 16);

        // OGG file must produce UnsupportedStream.
        let ogg_path = dir.join("track.ogg");
        std::fs::write(&ogg_path, b"OggS\x00\x02not-wav").unwrap();
        assert!(matches!(
            inspect_wav_header(&ogg_path),
            Err(AudioError::UnsupportedStream { .. })
        ));

        // 8-bit stereo WAV matches decode_wav_file bit-for-bit.
        let wav8_path = dir.join("stereo8.wav");
        let raw8: Vec<u8> = (0..128).map(|i| (i * 2) as u8).collect();
        write_wav_8bit(&wav8_path, 22_050, 2, &raw8);
        let eager = decode_wav_file(&wav8_path).unwrap();
        let meta = load_wav_stream_clip(&wav8_path, 0.75, 16).unwrap();
        assert_eq!(meta.header.total_frames, 64);
        assert_eq!(meta.prime.len(), 16);
        for (i, &s) in meta.prime.iter().enumerate() {
            assert_eq!(s, eager.samples[i] * 0.75);
        }

        // IEEE float WAV (format=3) rejected cleanly.
        let float_wav = dir.join("float.wav");
        let mut bytes = std::fs::read(&wav_path).unwrap();
        bytes[20..22].copy_from_slice(&3u16.to_le_bytes());
        std::fs::write(&float_wav, &bytes).unwrap();
        assert!(matches!(
            inspect_wav_header(&float_wav),
            Err(AudioError::InvalidWav { .. })
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_streams_16bit_mono_and_stereo_with_exact_pcm_and_looping() {
        let dir = make_temp_dir("worker_pcm");
        let wav_path = dir.join("stereo.wav");
        let frames = 6_000usize;
        let mut interleaved = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let l = ((i as f32 * 0.07).sin() * 20_000.0) as i16;
            let r = ((i as f32 * 0.13).cos() * 18_000.0) as i16;
            interleaved.push(l);
            interleaved.push(r);
        }
        write_wav_stereo_i16(&wav_path, 16_000, &interleaved).unwrap();
        let eager = decode_wav_file(&wav_path).unwrap();

        let cfg = StreamAudioConfig {
            max_active_streams: 2,
            ring_capacity_samples: 2_048,
            chunk_frames: 512,
            prime_frames: 0,
            resume_watermark_samples: 256,
        };
        let meta = load_wav_stream_clip(&wav_path, 0.5, cfg.prime_frames).unwrap();
        let mut engine = StreamEngine::new(cfg);
        engine.replace_clips(vec![meta]).unwrap();
        let generation = engine.start_slot(0, 0, 0, true);

        // Read 2.5 full loops across multiple ring buffer wraps and verify exact bit-level parity.
        let total_to_read = frames * 2 + frames / 2;
        let mut buffering = false;
        for idx in 0..total_to_read as u64 {
            assert!(engine.wait_for_prefill(&[(0, generation)], Duration::from_secs(2)));
            let slot = engine.slot(0);
            let mut new_rp = None;
            let res = sample_stream_pair(
                &[],
                0,
                frames as u64,
                true,
                slot,
                generation,
                idx,
                idx + 1,
                &mut buffering,
                engine.resume_watermark(),
                &mut new_rp,
            );
            if let Some(rp) = new_rp {
                slot.commit_read_pos(rp);
                if slot.available_for_consumer() <= engine.refill_wake_watermark() {
                    engine.wake_worker();
                }
            }
            let StreamSample::Ready(s0, s1) = res else {
                panic!("expected Ready sample at idx {idx}, got {res:?}");
            };
            let exp0 = eager.samples[(idx as usize) % frames] * 0.5;
            let exp1 = eager.samples[((idx as usize) + 1) % frames] * 0.5;
            assert_eq!(s0, exp0, "mismatch at s0 idx {idx}");
            assert_eq!(s1, exp1, "mismatch at s1 idx {idx}");
        }

        // Replacing with empty clips shuts down worker cleanly.
        engine.replace_clips(Vec::new()).unwrap();
        assert!(!engine.stats(0).worker_running);
        assert_eq!(engine.stats(0).resident_ring_bytes, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mid_stream_missing_file_reports_io_error_cleanly() {
        let dir = make_temp_dir("io_err");
        let wav_path = dir.join("vanish.wav");
        let samples: Vec<i16> = vec![12_000; 4_096];
        write_wav_mono_i16(&wav_path, 16_000, &samples).unwrap();

        let cfg = StreamAudioConfig {
            max_active_streams: 2,
            ring_capacity_samples: 2_048,
            chunk_frames: 512,
            prime_frames: 0,
            resume_watermark_samples: 256,
        };
        let meta = load_wav_stream_clip(&wav_path, 1.0, cfg.prime_frames).unwrap();
        // Delete file before playback starts so worker open fails cleanly.
        std::fs::remove_file(&wav_path).unwrap();

        let mut engine = StreamEngine::new(cfg);
        engine.replace_clips(vec![meta]).unwrap();
        let generation = engine.start_slot(0, 0, 0, true);
        assert!(engine.wait_for_prefill(&[(0, generation)], Duration::from_secs(2)));

        let slot = engine.slot(0);
        let mut buffering = false;
        let mut new_rp = None;
        let sample = sample_stream_pair(
            &[],
            0,
            4_096,
            true,
            slot,
            generation,
            0,
            1,
            &mut buffering,
            engine.resume_watermark(),
            &mut new_rp,
        );
        assert!(matches!(sample, StreamSample::Finished));
        assert_eq!(engine.stats(1).io_errors, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn epoch_refresh_mid_slot_scan_avoids_false_io_error() {
        let dir = make_temp_dir("epoch_mid_scan");
        let path_a = dir.join("scene_a.wav");
        let path_b = dir.join("scene_b.wav");
        let raw_a: Vec<i16> = (0..4_096).map(|i| ((i % 64) as i16) * 200).collect();
        let raw_b: Vec<i16> = (0..4_096)
            .map(|i| (((i as f32 * 0.11).sin()) * 16_000.0) as i16)
            .collect();
        write_wav_mono_i16(&path_a, 16_000, &raw_a).unwrap();
        write_wav_mono_i16(&path_b, 16_000, &raw_b).unwrap();
        let eager_b = decode_wav_file(&path_b).unwrap();

        let cfg = StreamAudioConfig {
            max_active_streams: 2,
            ring_capacity_samples: 2_048,
            chunk_frames: 512,
            prime_frames: 0,
            resume_watermark_samples: 256,
        };
        let meta_a = load_wav_stream_clip(&path_a, 1.0, cfg.prime_frames).unwrap();
        let meta_b = load_wav_stream_clip(&path_b, 1.0, cfg.prime_frames).unwrap();

        let mut engine = StreamEngine::new(cfg);
        engine.replace_clips(vec![meta_a]).unwrap();

        // Pause the worker right after it has checked clip_table_epoch (local_epoch == 1)
        // and right before it enters the slot scan loop.
        let shared = engine.shared.as_ref().unwrap().clone();
        shared.reached_slot_scan.store(false, Ordering::Release);
        shared.pause_before_slot_scan.store(true, Ordering::Release);
        engine.wake_worker();
        let wait_deadline = Instant::now() + Duration::from_secs(2);
        while !shared.reached_slot_scan.load(Ordering::Acquire) {
            assert!(
                Instant::now() < wait_deadline,
                "worker did not reach mid-scan barrier in time"
            );
            engine.wake_worker();
            std::thread::sleep(Duration::from_millis(1));
        }

        // Advance clip_table to epoch 2 and schedule slot 0 on scene_b while worker still holds
        // local_epoch == 1 inside the scan loop.
        let mut cleanup = engine
            .begin_replace_clips(Arc::from(vec![meta_b]), None)
            .unwrap();
        let gen_b = engine.start_slot(0, 0, 0, true);

        // Release the worker into the slot scan and wait for prefill.
        shared
            .pause_before_slot_scan
            .store(false, Ordering::Release);
        engine.wake_worker();
        cleanup.finish();

        assert!(engine.wait_for_prefill(&[(0, gen_b)], Duration::from_secs(2)));
        assert_eq!(engine.stats(1).io_errors, 0);

        let slot = engine.slot(0);
        let mut buffering = false;
        let mut new_rp = None;
        for idx in 0..512u64 {
            let sample = sample_stream_pair(
                &[],
                0,
                4_096,
                true,
                slot,
                gen_b,
                idx,
                idx + 1,
                &mut buffering,
                engine.resume_watermark(),
                &mut new_rp,
            );
            let StreamSample::Ready(s0, s1) = sample else {
                panic!("expected Ready sample from scene_b at idx {idx}, got {sample:?}");
            };
            assert_eq!(s0, eager_b.samples[idx as usize]);
            assert_eq!(s1, eager_b.samples[idx as usize + 1]);
        }

        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn idle_worker_parks_cleanly_and_wakes_on_start_or_shutdown() {
        let dir = make_temp_dir("idle_park");
        let wav_path = dir.join("idle.wav");
        let raw: Vec<i16> = (0..4_096)
            .map(|i| ((i as f32 * 0.08).sin() * 12_000.0) as i16)
            .collect();
        write_wav_mono_i16(&wav_path, 16_000, &raw).unwrap();

        let cfg = StreamAudioConfig {
            max_active_streams: 2,
            ring_capacity_samples: 2_048,
            chunk_frames: 512,
            prime_frames: 0,
            resume_watermark_samples: 256,
        };
        let meta = load_wav_stream_clip(&wav_path, 1.0, cfg.prime_frames).unwrap();
        let mut engine = StreamEngine::new(cfg);
        engine.replace_clips(vec![meta]).unwrap();

        // Let the worker settle into its parked idle state with no active streams.
        let shared = engine.shared.as_ref().unwrap().clone();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !shared.worker_parked.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "idle worker did not park promptly"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(20));
        assert!(shared.worker_parked.load(Ordering::Acquire));

        // Starting a stream wakes the parked worker immediately and fills the ring.
        let generation = engine.start_slot(0, 0, 0, true);
        assert!(engine.wait_for_prefill(&[(0, generation)], Duration::from_secs(2)));
        assert!(engine.stats(1).total_samples_decoded >= 1_536);

        // Cancelling returns the worker to parked idle and shutdown joins cleanly.
        engine.cancel_all_slots();
        let idle_deadline = Instant::now() + Duration::from_secs(2);
        while !shared.worker_parked.load(Ordering::Acquire) {
            assert!(
                Instant::now() < idle_deadline,
                "cancelled worker did not return to idle park"
            );
            std::thread::sleep(Duration::from_millis(1));
        }

        engine.replace_clips(Vec::new()).unwrap();
        assert!(!engine.stats(0).worker_running);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn rapid_command_churn_slot_stealing_and_scene_reset_stay_clean() {
        use crate::audio::{AudioBus, AudioClipDesc, AudioEvent, SoftwareMixer};

        let dir = make_temp_dir("churn");
        let path_a = dir.join("churn_a.wav");
        let path_b = dir.join("churn_b.wav");
        let raw_a: Vec<i16> = (0..6_000)
            .map(|i| ((i as f32 * 0.09).sin() * 14_000.0) as i16)
            .collect();
        let raw_b: Vec<i16> = (0..6_000)
            .map(|i| ((i as f32 * 0.13).cos() * 14_000.0) as i16)
            .collect();
        write_wav_mono_i16(&path_a, 16_000, &raw_a).unwrap();
        write_wav_mono_i16(&path_b, 16_000, &raw_b).unwrap();

        let clip_a = AudioClipDesc {
            name: "a".into(),
            path: Some("churn_a.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.8,
            stream: true,
        };
        let clip_b = AudioClipDesc {
            name: "b".into(),
            path: Some("churn_b.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.8,
            stream: true,
        };

        let cfg = StreamAudioConfig {
            max_active_streams: 2,
            ring_capacity_samples: 2_048,
            chunk_frames: 512,
            prime_frames: 256,
            resume_watermark_samples: 256,
        };
        let mut mixer = SoftwareMixer::new_streaming(16_000, 1.0, false, cfg);
        mixer
            .load_clips(&[clip_a.clone(), clip_b.clone()], Some(&dir))
            .unwrap();

        let mut block = [0.0f32; 256 * 2];
        for round in 0..24 {
            for k in 0..5 {
                let name = if (round + k) % 2 == 0 { "a" } else { "b" };
                let mut ev = AudioEvent::one_shot_on_bus(
                    round as u64,
                    name.into(),
                    0.7,
                    1.0,
                    AudioBus::Ambience,
                );
                ev.looping = k % 2 == 0;
                mixer.trigger(&ev);
            }
            assert!(mixer.stream_stats().active_streams <= 2);
            mixer.render_stereo_f32(&mut block);
            assert!(block.iter().all(|s| s.is_finite()));

            if round % 4 == 0 {
                mixer.trigger(&AudioEvent::scene_reset(round as u64));
                assert_eq!(mixer.active_voice_count(), 0);
                assert_eq!(mixer.stream_stats().active_streams, 0);
            }
            if round % 6 == 3 {
                mixer
                    .load_clips(&[clip_b.clone(), clip_a.clone()], Some(&dir))
                    .unwrap();
                assert_eq!(mixer.stream_stats().active_streams, 0);
            }
        }

        // Reload to clip_b only and verify churn_a.wav can be deleted immediately with zero errors.
        mixer.load_clips(&[clip_b], Some(&dir)).unwrap();
        std::fs::remove_file(&path_a).unwrap();
        assert_eq!(mixer.stream_stats().io_errors, 0);

        let mut play_b = AudioEvent::one_shot(0, "b".into(), 0.9, 1.0);
        play_b.is_music = true;
        play_b.looping = true;
        mixer.trigger(&play_b);
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));
        mixer.render_stereo_f32(&mut block);
        assert!(block.iter().any(|&s| s.abs() > 0.1));
        assert_eq!(mixer.stream_stats().io_errors, 0);

        drop(mixer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
