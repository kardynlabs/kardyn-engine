//! Verifies that audio render callbacks and real-time triggers perform zero heap allocations
//! for both in-memory clips and opted-in disk-streamed WAV clips.

use kardyn_audio::{LiveAudioMixer, StreamAudioConfig};
use kardyn_core::audio::{
    AuxEffectSpec, BusFilterSpec, DEFAULT_FILTER_Q, MusicContinuity, MusicFadeCurve,
    MusicTransitionMode, MusicTransitionSpec,
};
use kardyn_core::{AudioBus, AudioClipDesc, AudioEvent, write_wav_mono_i16};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

struct CountingAlloc;

static TEST_SERIAL: Mutex<()> = Mutex::new(());
static GLOBAL_TRACKING: AtomicBool = AtomicBool::new(false);
static GLOBAL_ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static THREAD_TRACKING: Cell<bool> = const { Cell::new(false) };
    static THREAD_ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if GLOBAL_TRACKING.load(Ordering::Relaxed) {
            GLOBAL_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        if THREAD_TRACKING.get() {
            THREAD_ALLOC_COUNT.set(THREAD_ALLOC_COUNT.get() + 1);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if GLOBAL_TRACKING.load(Ordering::Relaxed) {
            GLOBAL_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        if THREAD_TRACKING.get() {
            THREAD_ALLOC_COUNT.set(THREAD_ALLOC_COUNT.get() + 1);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn measure_allocs(f: impl FnOnce()) -> usize {
    GLOBAL_ALLOC_COUNT.store(0, Ordering::SeqCst);
    GLOBAL_TRACKING.store(true, Ordering::SeqCst);
    f();
    GLOBAL_TRACKING.store(false, Ordering::SeqCst);
    GLOBAL_ALLOC_COUNT.load(Ordering::SeqCst)
}

fn measure_current_thread_allocs(f: impl FnOnce()) -> usize {
    THREAD_ALLOC_COUNT.set(0);
    THREAD_TRACKING.set(true);
    f();
    THREAD_TRACKING.set(false);
    THREAD_ALLOC_COUNT.get()
}

#[test]
fn render_callbacks_and_triggers_perform_zero_heap_allocations() {
    let _guard = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let clips = vec![
        AudioClipDesc {
            name: "sfx_hit".into(),
            path: None,
            frequency_hz: 880.0,
            duration_secs: 0.2,
            gain: 0.5,
            stream: false,
        },
        AudioClipDesc {
            name: "theme_a".into(),
            path: None,
            frequency_hz: 220.0,
            duration_secs: 1.0,
            gain: 0.4,
            stream: false,
        },
        AudioClipDesc {
            name: "theme_b".into(),
            path: None,
            frequency_hz: 330.0,
            duration_secs: 1.0,
            gain: 0.4,
            stream: false,
        },
    ];

    let mut mixer = LiveAudioMixer::new(44_100);
    mixer.load_clips(&clips, None).unwrap();

    // Pre-build events outside the zero-allocation window so event String creation is not counted.
    let filter_ev = AudioEvent::bus_filter(
        0,
        AudioBus::Music,
        BusFilterSpec::LowPass {
            cutoff_hz: 750.0,
            q: DEFAULT_FILTER_Q,
            mix: 1.0,
            fade_secs: 0.1,
        },
    );
    let aux_delay_ev = AudioEvent::aux_effect(
        0,
        AuxEffectSpec::Delay {
            delay_secs: 0.2,
            feedback: 0.45,
            damping_hz: 5_000.0,
            cross_feed: 0.5,
            return_gain: 0.8,
            fade_secs: 0.05,
        },
    );
    let aux_room_ev = AudioEvent::aux_effect(
        0,
        AuxEffectSpec::Room {
            room_size: 1.1,
            feedback: 0.6,
            damping_hz: 4_000.0,
            return_gain: 0.8,
            fade_secs: 0.05,
        },
    );
    let send_ev = AudioEvent::bus_send(0, AudioBus::Sfx, 0.6, 0.05);
    let vol_ev = AudioEvent::bus_volume_ramp(0, AudioBus::Music, 0.6, 0.05);
    let sfx_ev = AudioEvent::one_shot_on_bus(0, "sfx_hit".into(), 0.9, 1.0, AudioBus::Sfx);
    let ui_ev = AudioEvent::one_shot_on_bus(0, "sfx_hit".into(), 0.5, 1.5, AudioBus::Ui);
    let music_a = AudioEvent::music_transition(
        0,
        MusicTransitionSpec {
            clip: "theme_a".into(),
            volume: 0.7,
            looping: true,
            pitch: 1.0,
            fade_secs: 0.05,
            mode: MusicTransitionMode::Crossfade,
            curve: MusicFadeCurve::EqualPower,
            continuity: MusicContinuity::Restart,
        },
    );
    let music_b = AudioEvent::music_transition(
        1,
        MusicTransitionSpec {
            clip: "theme_b".into(),
            volume: 0.7,
            looping: true,
            pitch: 1.0,
            fade_secs: 0.1,
            mode: MusicTransitionMode::Crossfade,
            curve: MusicFadeCurve::EqualPower,
            continuity: MusicContinuity::SyncTime,
        },
    );

    let mut stereo_f32 = [0.0f32; 512 * 2];
    let mut stereo_i16 = [0i16; 512 * 2];
    let mut mono_f32 = [0.0f32; 512];
    let mut mono_i16 = [0i16; 512];

    let allocs = measure_allocs(|| {
        mixer.trigger(&filter_ev);
        mixer.trigger(&aux_delay_ev);
        mixer.trigger(&send_ev);
        mixer.trigger(&vol_ev);
        mixer.trigger(&music_a);
        mixer.trigger(&sfx_ev);
        mixer.trigger(&ui_ev);

        mixer.render_stereo_f32(&mut stereo_f32);
        mixer.trigger(&music_b);
        mixer.render_stereo_i16(&mut stereo_i16);

        mixer.trigger(&aux_room_ev);
        mixer.render_mono_f32(&mut mono_f32);
        mixer.render_mono_i16(&mut mono_i16);
    });

    assert_eq!(
        allocs, 0,
        "expected zero heap allocations in live audio triggers and render callbacks, saw {allocs}"
    );
    assert!(stereo_f32.iter().any(|&s| s.abs() > 0.05));
    assert!(stereo_i16.iter().any(|&s| s.abs() > 500));
    assert!(mono_f32.iter().any(|&s| s.abs() > 0.05));
    assert!(mono_i16.iter().any(|&s| s.abs() > 500));
}

#[test]
fn streamed_wav_render_callbacks_and_triggers_perform_zero_heap_allocations() {
    let _guard = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("kardyn_zero_alloc_stream_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let rate = 16_000u32;
    let raw_a: Vec<i16> = (0..12_000)
        .map(|i| ((std::f32::consts::TAU * 220.0 * i as f32 / rate as f32).sin() * 16_000.0) as i16)
        .collect();
    let raw_b: Vec<i16> = (0..12_000)
        .map(|i| ((std::f32::consts::TAU * 330.0 * i as f32 / rate as f32).sin() * 16_000.0) as i16)
        .collect();
    write_wav_mono_i16(dir.join("stream_a.wav"), rate, &raw_a).unwrap();
    write_wav_mono_i16(dir.join("stream_b.wav"), rate, &raw_b).unwrap();

    let clips = vec![
        AudioClipDesc {
            name: "stream_a".into(),
            path: Some("stream_a.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.7,
            stream: true,
        },
        AudioClipDesc {
            name: "stream_b".into(),
            path: Some("stream_b.wav".into()),
            frequency_hz: 440.0,
            duration_secs: 0.1,
            gain: 0.7,
            stream: true,
        },
    ];

    let cfg = StreamAudioConfig {
        max_active_streams: 4,
        ring_capacity_samples: 4_096,
        chunk_frames: 512,
        prime_frames: 2_048,
        resume_watermark_samples: 256,
    };
    let mut mixer = LiveAudioMixer::with_stream_config(rate, cfg);
    mixer.load_clips(&clips, Some(&dir)).unwrap();

    let music_a = AudioEvent::music_transition(
        0,
        MusicTransitionSpec {
            clip: "stream_a".into(),
            volume: 0.8,
            looping: true,
            pitch: 1.0,
            fade_secs: 0.02,
            mode: MusicTransitionMode::Crossfade,
            curve: MusicFadeCurve::EqualPower,
            continuity: MusicContinuity::Restart,
        },
    );
    let music_b = AudioEvent::music_transition(
        1,
        MusicTransitionSpec {
            clip: "stream_b".into(),
            volume: 0.8,
            looping: true,
            pitch: 1.0,
            fade_secs: 0.05,
            mode: MusicTransitionMode::Crossfade,
            curve: MusicFadeCurve::EqualPower,
            continuity: MusicContinuity::SyncTime,
        },
    );
    let mut stop_music = AudioEvent::one_shot(2, String::new(), 0.0, 1.0);
    stop_music.is_music = true;
    stop_music.fade_secs = 0.02;
    let scene_reset = AudioEvent::scene_reset(3);
    let filter_ev = AudioEvent::bus_filter(
        0,
        AudioBus::Music,
        BusFilterSpec::LowPass {
            cutoff_hz: 1_200.0,
            q: DEFAULT_FILTER_Q,
            mix: 1.0,
            fade_secs: 0.02,
        },
    );

    let mut stereo_f32 = [0.0f32; 512 * 2];
    let mut stereo_i16 = [0i16; 512 * 2];
    let mut mono_f32 = [0.0f32; 512];
    let mut mono_i16 = [0i16; 512];

    // 1. Verify strictly zero allocations on the audio callback thread across triggers,
    //    prime-to-ring handoff, ring wraps, crossfades, stop, and SceneReset.
    let cb_allocs = measure_current_thread_allocs(|| {
        mixer.trigger(&filter_ev);
        mixer.trigger(&music_a);
        mixer.render_stereo_f32(&mut stereo_f32);
        mixer.render_stereo_i16(&mut stereo_i16);

        mixer.trigger(&music_b);
        mixer.render_mono_f32(&mut mono_f32);
        mixer.render_mono_i16(&mut mono_i16);

        mixer.trigger(&stop_music);
        mixer.render_stereo_f32(&mut stereo_f32);

        mixer.trigger(&scene_reset);
        mixer.trigger(&music_a);
        mixer.render_stereo_f32(&mut stereo_f32);
    });
    assert_eq!(
        cb_allocs, 0,
        "expected zero heap allocations on render/trigger thread for streamed WAVs, saw {cb_allocs}"
    );
    assert!(stereo_f32.iter().any(|&s| s.abs() > 0.05));
    assert!(stereo_i16.iter().any(|&s| s.abs() > 500));

    // 2. Once a streaming voice's file is open, verify steady-state playback + looping across
    //    multiple ring wraps performs zero heap allocations even process-wide (including worker).
    assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));
    let decoded_before = mixer.stream_stats().total_samples_decoded;
    let mut steady_allocs = 0usize;
    for _ in 0..32 {
        assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));
        steady_allocs += measure_allocs(|| {
            mixer.render_stereo_f32(&mut stereo_f32);
        });
    }
    let decoded_after = mixer.stream_stats().total_samples_decoded;
    assert!(
        decoded_after > decoded_before + 10_000,
        "expected worker to decode across loops during steady-state check: before={decoded_before} after={decoded_after}"
    );
    assert_eq!(
        steady_allocs, 0,
        "expected zero heap allocations during steady-state streaming render, saw {steady_allocs}"
    );

    drop(mixer);
    let _ = std::fs::remove_dir_all(&dir);
}
