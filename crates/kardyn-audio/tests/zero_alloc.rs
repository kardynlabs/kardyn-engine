//! Verifies that audio render callbacks and real-time triggers perform zero heap allocations.

use kardyn_audio::LiveAudioMixer;
use kardyn_core::audio::{
    AuxEffectSpec, BusFilterSpec, DEFAULT_FILTER_Q, MusicContinuity, MusicFadeCurve,
    MusicTransitionMode, MusicTransitionSpec,
};
use kardyn_core::{AudioBus, AudioClipDesc, AudioEvent};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct CountingAlloc;

static TRACKING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACKING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if TRACKING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn measure_allocs(f: impl FnOnce()) -> usize {
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    TRACKING.store(true, Ordering::SeqCst);
    f();
    TRACKING.store(false, Ordering::SeqCst);
    ALLOC_COUNT.load(Ordering::SeqCst)
}

#[test]
fn render_callbacks_and_triggers_perform_zero_heap_allocations() {
    let clips = vec![
        AudioClipDesc {
            name: "sfx_hit".into(),
            path: None,
            frequency_hz: 880.0,
            duration_secs: 0.2,
            gain: 0.5,
        },
        AudioClipDesc {
            name: "theme_a".into(),
            path: None,
            frequency_hz: 220.0,
            duration_secs: 1.0,
            gain: 0.4,
        },
        AudioClipDesc {
            name: "theme_b".into(),
            path: None,
            frequency_hz: 330.0,
            duration_secs: 1.0,
            gain: 0.4,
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
