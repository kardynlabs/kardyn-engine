//! Verifies that opting in to native disk streaming for a long WAV file does NOT eagerly decode
//! the payload on load, keeps heap memory strictly bounded across multi-wrap playback, and
//! performs zero process-wide heap allocations (audio thread + decoder worker) in steady state.
//!
//! Keep this integration target single-test so `libtest` never runs a sibling test thread while
//! process-wide global allocator counters are active.

use kardyn_audio::LiveAudioMixer;
use kardyn_core::{AudioClipDesc, AudioEvent};
use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

struct MemoryTrackingAlloc;

static TRACKING: AtomicBool = AtomicBool::new(false);
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
static PEAK_BYTES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for MemoryTrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACKING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            let cur = LIVE_BYTES.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK_BYTES.fetch_max(cur, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if TRACKING.load(Ordering::Relaxed) {
            let _ = LIVE_BYTES.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(layout.size()))
            });
        }
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if TRACKING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            if new_size >= layout.size() {
                let delta = new_size - layout.size();
                let cur = LIVE_BYTES.fetch_add(delta, Ordering::Relaxed) + delta;
                PEAK_BYTES.fetch_max(cur, Ordering::Relaxed);
            } else {
                let delta = layout.size() - new_size;
                let _ = LIVE_BYTES.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                    Some(cur.saturating_sub(delta))
                });
            }
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: MemoryTrackingAlloc = MemoryTrackingAlloc;

fn write_large_wav_mono_i16(path: &Path, sample_rate: u32, total_frames: usize) {
    let data_bytes = (total_frames * 2) as u32;
    let file = File::create(path).unwrap();
    let mut w = BufWriter::with_capacity(64 * 1024, file);
    w.write_all(b"RIFF").unwrap();
    w.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
    w.write_all(b"WAVE").unwrap();
    w.write_all(b"fmt ").unwrap();
    w.write_all(&16u32.to_le_bytes()).unwrap();
    w.write_all(&1u16.to_le_bytes()).unwrap();
    w.write_all(&1u16.to_le_bytes()).unwrap();
    w.write_all(&sample_rate.to_le_bytes()).unwrap();
    w.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
    w.write_all(&2u16.to_le_bytes()).unwrap();
    w.write_all(&16u16.to_le_bytes()).unwrap();
    w.write_all(b"data").unwrap();
    w.write_all(&data_bytes.to_le_bytes()).unwrap();

    // Write a deterministic repeating 1024-frame sine period so generation is fast (<100 ms).
    let mut block = [0u8; 1024 * 2];
    for i in 0..1024 {
        let s = ((std::f32::consts::TAU * 8.0 * i as f32 / 1024.0).sin() * 14_000.0) as i16;
        let bytes = s.to_le_bytes();
        block[i * 2] = bytes[0];
        block[i * 2 + 1] = bytes[1];
    }
    let mut written = 0usize;
    while written < total_frames {
        let take = (total_frames - written).min(1024);
        w.write_all(&block[..take * 2]).unwrap();
        written += take;
    }
    w.flush().unwrap();
}

#[test]
fn long_wav_streaming_does_not_eager_decode_and_stays_within_memory_bound() {
    let dir = std::env::temp_dir().join(format!("kardyn_stream_mem_bound_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 16 MB 16-bit mono WAV (8,000,000 frames @ 44.1 kHz ~= 181 seconds).
    // Eager decode into f32 would allocate >= 32 MB (plus 16 MB file read = 48 MB peak).
    let total_frames = 8_000_000usize;
    let wav_path = dir.join("long_bgm.wav");
    write_large_wav_mono_i16(&wav_path, 44_100, total_frames);
    let file_size = std::fs::metadata(&wav_path).unwrap().len();
    assert!(file_size >= 16_000_000);

    let clip = AudioClipDesc {
        name: "long_bgm".into(),
        path: Some("long_bgm.wav".into()),
        frequency_hz: 440.0,
        duration_secs: 0.1,
        gain: 0.7,
        stream: true,
    };
    let mut play_ev = AudioEvent::one_shot(0, "long_bgm".into(), 1.0, 1.0);
    play_ev.is_music = true;
    play_ev.looping = true;

    let mut mixer = LiveAudioMixer::new(44_100);
    let mut block = [0.0f32; 512 * 2];

    LIVE_BYTES.store(0, Ordering::SeqCst);
    PEAK_BYTES.store(0, Ordering::SeqCst);
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    TRACKING.store(true, Ordering::SeqCst);

    mixer.load_clips(&[clip], Some(&dir)).unwrap();
    let peak_after_load = PEAK_BYTES.load(Ordering::SeqCst);
    let stats_after_load = mixer.stream_stats();

    // No eager decode of the 16 MB WAV payload on load.
    assert!(stats_after_load.worker_running);
    assert_eq!(stats_after_load.loaded_stream_clips, 1);
    assert_eq!(stats_after_load.total_bytes_read, 0);
    assert!(
        stats_after_load.resident_buffer_bytes() <= 1024 * 1024,
        "expected bounded resident streaming buffers <= 1 MiB, got {} bytes",
        stats_after_load.resident_buffer_bytes()
    );
    assert!(
        peak_after_load < 2 * 1024 * 1024,
        "expected live load of 16 MB WAV to avoid eager decode (< 2 MiB peak heap), got {} bytes",
        peak_after_load
    );

    // Trigger playback and wait for the initial file open + ring prefill before entering
    // steady-state zero-allocation verification across both callback and worker threads.
    mixer.trigger(&play_ev);
    assert!(mixer.wait_for_stream_prefill(Duration::from_secs(3)));

    // Stream 204,800 frames (>6 full ring-buffer wraps beyond the 2048-frame prime prefix)
    // and assert zero process-wide heap allocations across render + background disk decoding.
    let allocs_before_steady = ALLOC_COUNT.load(Ordering::SeqCst);
    let mut heard_signal = false;
    for _ in 0..400 {
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(3)));
        mixer.render_stereo_f32(&mut block);
        if block.iter().any(|&s| s.abs() > 0.1) {
            heard_signal = true;
        }
    }
    let steady_allocs = ALLOC_COUNT.load(Ordering::SeqCst) - allocs_before_steady;

    TRACKING.store(false, Ordering::SeqCst);
    let peak_total = PEAK_BYTES.load(Ordering::SeqCst);
    let stats_after_play = mixer.stream_stats();

    assert!(heard_signal, "expected non-zero streamed audio signal");
    assert_eq!(
        steady_allocs, 0,
        "expected zero process-wide heap allocations during steady-state streaming (callback + worker), saw {steady_allocs}"
    );
    assert_eq!(stats_after_play.underrun_events, 0);
    assert_eq!(stats_after_play.io_errors, 0);
    assert!(
        stats_after_play.total_samples_decoded >= 180_000,
        "expected background worker to stream from disk, decoded={}",
        stats_after_play.total_samples_decoded
    );
    assert!(
        stats_after_play.total_bytes_read >= 360_000,
        "expected background worker to read payload chunks, bytes={}",
        stats_after_play.total_bytes_read
    );
    assert!(
        peak_total < 2 * 1024 * 1024,
        "expected strictly bounded streaming heap (< 2 MiB vs 16 MB WAV), saw {} bytes",
        peak_total
    );

    drop(mixer);
    let _ = std::fs::remove_dir_all(&dir);
}
