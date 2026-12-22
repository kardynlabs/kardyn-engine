//! Integration tests for native opt-in disk audio streaming:
//! PCM parity across WAV formats/resampling/DSP/transitions, gapless looping,
//! safe stop/reset/reload/drop cleanup, slot bounds, and invalid input rejection.

use kardyn_audio::{
    AudioBackendKind, LiveAudioMixer, LiveAudioSink, StreamAudioConfig, inspect_wav_header,
};
use kardyn_core::audio::{
    AuxEffectSpec, BusFilterSpec, DEFAULT_FILTER_Q, LIVE_MASTER_HEADROOM, MusicContinuity,
    MusicFadeCurve, MusicTransitionMode, MusicTransitionSpec,
};
use kardyn_core::{
    AudioBus, AudioClipDesc, AudioEvent, mix_events_stereo_pcm, write_wav_mono_i16,
    write_wav_stereo_i16,
};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kardyn_audio_streaming_it_{}_{}",
        tag,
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

fn write_wav_mono_i16_with_junk(path: &Path, sample_rate: u32, samples: &[i16]) {
    let junk = b"LIST-METADATA-ODD"; // 17 bytes -> padded to 18
    let junk_padded = junk.len() + (junk.len() % 2);
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 4 + (8 + 16) + (8 + junk_padded as u32) + (8 + data_bytes);
    let mut f = File::create(path).unwrap();
    f.write_all(b"RIFF").unwrap();
    f.write_all(&riff_size.to_le_bytes()).unwrap();
    f.write_all(b"WAVE").unwrap();
    f.write_all(b"fmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&sample_rate.to_le_bytes()).unwrap();
    f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
    f.write_all(&2u16.to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"JUNK").unwrap();
    f.write_all(&(junk.len() as u32).to_le_bytes()).unwrap();
    f.write_all(junk).unwrap();
    if junk.len() % 2 == 1 {
        f.write_all(&[0u8]).unwrap();
    }
    f.write_all(b"data").unwrap();
    f.write_all(&data_bytes.to_le_bytes()).unwrap();
    for &s in samples {
        f.write_all(&s.to_le_bytes()).unwrap();
    }
}

fn render_chunked_with_prefill(mixer: &mut LiveAudioMixer, out: &mut [f32], chunk_frames: usize) {
    let total_frames = out.len() / 2;
    let mut offset = 0usize;
    while offset < total_frames {
        assert!(
            mixer.wait_for_stream_prefill(Duration::from_secs(3)),
            "stream worker timed out before prefilling ring buffer"
        );
        let n = (total_frames - offset).min(chunk_frames);
        mixer.render_stereo_f32(&mut out[offset * 2..(offset + n) * 2]);
        offset += n;
    }
}

#[test]
fn streamed_wav_matches_in_memory_and_offline_pcm_across_formats_resampling_and_dsp() {
    let dir = temp_dir("pcm_parity");

    // 1. 16-bit mono 22.05 kHz WAV with JUNK chunk (long enough to cross prime + ring wraps).
    let mono16_samples: Vec<i16> = (0..18_000)
        .map(|i| {
            let t = i as f32 / 22_050.0;
            (((std::f32::consts::TAU * 220.0 * t).sin()
                + 0.4 * (std::f32::consts::TAU * 550.0 * t).cos())
                * 10_000.0) as i16
        })
        .collect();
    write_wav_mono_i16_with_junk(&dir.join("explore_mono16.wav"), 22_050, &mono16_samples);

    // 2. 16-bit stereo 16 kHz WAV (tests stereo-to-mono downmix + resampling + SyncTime across rates).
    let mut stereo16_samples = Vec::with_capacity(14_000 * 2);
    for i in 0..14_000 {
        let t = i as f32 / 16_000.0;
        let l = ((std::f32::consts::TAU * 330.0 * t).sin() * 14_000.0) as i16;
        let r = ((std::f32::consts::TAU * 495.0 * t).cos() * 12_000.0) as i16;
        stereo16_samples.push(l);
        stereo16_samples.push(r);
    }
    write_wav_stereo_i16(dir.join("combat_stereo16.wav"), 16_000, &stereo16_samples).unwrap();

    // 3. 8-bit mono and 8-bit stereo WAVs.
    let mono8: Vec<u8> = (0..6_000)
        .map(|i| {
            let v = (std::f32::consts::TAU * 400.0 * i as f32 / 16_000.0).sin() * 0.6;
            ((v * 127.0) + 128.0).clamp(0.0, 255.0) as u8
        })
        .collect();
    write_wav_8bit(&dir.join("amb_mono8.wav"), 16_000, 1, &mono8);

    let mut stereo8 = Vec::with_capacity(6_000 * 2);
    for i in 0..6_000 {
        let vl = (std::f32::consts::TAU * 620.0 * i as f32 / 16_000.0).sin() * 0.5;
        let vr = (std::f32::consts::TAU * 930.0 * i as f32 / 16_000.0).cos() * 0.5;
        stereo8.push(((vl * 127.0) + 128.0).clamp(0.0, 255.0) as u8);
        stereo8.push(((vr * 127.0) + 128.0).clamp(0.0, 255.0) as u8);
    }
    write_wav_8bit(&dir.join("voice_stereo8.wav"), 16_000, 2, &stereo8);

    let make_clips = |stream: bool| {
        vec![
            AudioClipDesc {
                name: "explore".into(),
                path: Some("explore_mono16.wav".into()),
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.65,
                stream,
            },
            AudioClipDesc {
                name: "combat".into(),
                path: Some("combat_stereo16.wav".into()),
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.7,
                stream,
            },
            AudioClipDesc {
                name: "ambience".into(),
                path: Some("amb_mono8.wav".into()),
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.4,
                stream,
            },
            AudioClipDesc {
                name: "callout".into(),
                path: Some("voice_stereo8.wav".into()),
                frequency_hz: 440.0,
                duration_secs: 0.1,
                gain: 0.5,
                stream,
            },
        ]
    };

    let rate = 32_000u32;
    let fixed_dt = 0.05f32; // 1600 frames per tick
    let total_ticks = 24u64; // 1.2s -> 38,400 frames

    let mut amb_ev =
        AudioEvent::one_shot_on_bus(2, "ambience".into(), 0.7, 1.15, AudioBus::Ambience);
    amb_ev.pan = -0.45;
    let mut voice_ev =
        AudioEvent::one_shot_on_bus(12, "callout".into(), 0.85, 0.9, AudioBus::Voice);
    voice_ev.pan = 0.6;

    let events = vec![
        AudioEvent::aux_effect(
            0,
            AuxEffectSpec::Delay {
                delay_secs: 0.06,
                feedback: 0.35,
                damping_hz: 5_000.0,
                cross_feed: 0.4,
                return_gain: 0.6,
                fade_secs: 0.02,
            },
        ),
        AudioEvent::bus_send(0, AudioBus::Ambience, 0.5, 0.02),
        AudioEvent::bus_filter(
            0,
            AudioBus::Music,
            BusFilterSpec::LowPass {
                cutoff_hz: 1_800.0,
                q: DEFAULT_FILTER_Q,
                mix: 1.0,
                fade_secs: 0.04,
            },
        ),
        AudioEvent::music_transition(
            0,
            MusicTransitionSpec {
                clip: "explore".into(),
                volume: 0.8,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.04,
                mode: MusicTransitionMode::Crossfade,
                curve: MusicFadeCurve::EqualPower,
                continuity: MusicContinuity::Restart,
            },
        ),
        amb_ev,
        AudioEvent::music_transition(
            8,
            MusicTransitionSpec {
                clip: "combat".into(),
                volume: 0.8,
                looping: true,
                pitch: 1.25,
                fade_secs: 0.12,
                mode: MusicTransitionMode::Crossfade,
                curve: MusicFadeCurve::EqualPower,
                continuity: MusicContinuity::SyncTime,
            },
        ),
        voice_ev,
        AudioEvent::music_transition(
            16,
            MusicTransitionSpec {
                clip: "explore".into(),
                volume: 0.75,
                looping: true,
                pitch: 1.0,
                fade_secs: 0.16,
                mode: MusicTransitionMode::FadeOutIn,
                curve: MusicFadeCurve::Linear,
                continuity: MusicContinuity::SyncTime,
            },
        ),
    ];

    let stream_cfg = StreamAudioConfig {
        max_active_streams: 6,
        ring_capacity_samples: 4_096,
        chunk_frames: 512,
        prime_frames: 1_024,
        resume_watermark_samples: 512,
    };

    let stream_clips = make_clips(true);
    let eager_clips = make_clips(false);

    let mut streamed = LiveAudioMixer::with_stream_config(rate, stream_cfg);
    streamed.load_clips(&stream_clips, Some(&dir)).unwrap();
    let mut eager = LiveAudioMixer::new(rate);
    eager.load_clips(&eager_clips, Some(&dir)).unwrap();

    let total_frames = ((total_ticks as f64 * fixed_dt as f64) * rate as f64).ceil() as usize;
    let mut stream_out = vec![0.0f32; total_frames * 2];
    let mut eager_out = vec![0.0f32; total_frames * 2];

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
    let mut ev_idx = 0usize;
    while cursor < total_frames {
        while ev_idx < scheduled.len() && scheduled[ev_idx].0 <= cursor {
            streamed.trigger(scheduled[ev_idx].1);
            eager.trigger(scheduled[ev_idx].1);
            ev_idx += 1;
        }
        let next = scheduled
            .get(ev_idx)
            .map(|(f, _)| *f)
            .unwrap_or(total_frames)
            .min(total_frames);
        render_chunked_with_prefill(&mut streamed, &mut stream_out[cursor * 2..next * 2], 512);
        eager.render_stereo_f32(&mut eager_out[cursor * 2..next * 2]);
        cursor = next;
    }

    let stats = streamed.stream_stats();
    assert!(stats.worker_running);
    assert_eq!(stats.underrun_events, 0);
    assert_eq!(stats.io_errors, 0);
    assert!(stats.total_samples_decoded > 20_000);
    assert!(stream_out.iter().any(|&s| s.abs() > 0.1));

    let max_live_diff = stream_out
        .iter()
        .zip(&eager_out)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_live_diff < 1e-6,
        "streamed vs in-memory LiveAudioMixer PCM diverged: max_diff={max_live_diff}"
    );

    // Offline stereo export of stream-flagged clips matches streamed live output up to LIVE_MASTER_HEADROOM.
    let offline = mix_events_stereo_pcm(
        rate,
        fixed_dt,
        total_ticks,
        &stream_clips,
        &events,
        Some(&dir),
    )
    .unwrap();
    let offline_frames = (offline.len() / 2).min(total_frames);
    let mut max_i16_err = 0.0f32;
    for i in 0..offline_frames * 2 {
        let live_i16 = (stream_out[i].clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        let expected = offline[i] as f32 * LIVE_MASTER_HEADROOM;
        let err = (live_i16 as f32 - expected).abs();
        if err > max_i16_err {
            max_i16_err = err;
        }
    }
    assert!(
        max_i16_err <= 2.0,
        "streamed live vs offline PCM parity drift exceeded 2 i16 units: max_err={max_i16_err}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn streamed_wav_loops_gaplessly_and_cleans_up_on_stop_reset_reload_and_drop() {
    let dir = temp_dir("loop_cleanup");
    let rate = 16_000u32;

    // 7,777 frames (non-power-of-two) so ring wraps and loop seams hit arbitrary offsets.
    let loop_frames = 7_777usize;
    let raw_a: Vec<i16> = (0..loop_frames)
        .map(|i| {
            let phase = (i as f32 / loop_frames as f32) * std::f32::consts::TAU * 37.0;
            (phase.sin() * 16_000.0) as i16
        })
        .collect();
    let raw_b: Vec<i16> = (0..5_000)
        .map(|i| ((i as f32 * 0.2).cos() * 14_000.0) as i16)
        .collect();
    let path_a = dir.join("loop_a.wav");
    let path_b = dir.join("loop_b.wav");
    write_wav_mono_i16(&path_a, rate, &raw_a).unwrap();
    write_wav_mono_i16(&path_b, rate, &raw_b).unwrap();

    let clip_a = AudioClipDesc {
        name: "a".into(),
        path: Some("loop_a.wav".into()),
        frequency_hz: 440.0,
        duration_secs: 0.1,
        gain: 0.8,
        stream: true,
    };
    let clip_b = AudioClipDesc {
        name: "b".into(),
        path: Some("loop_b.wav".into()),
        frequency_hz: 440.0,
        duration_secs: 0.1,
        gain: 0.8,
        stream: true,
    };
    let mut eager_a = clip_a.clone();
    eager_a.stream = false;

    let cfg = StreamAudioConfig {
        max_active_streams: 2,
        ring_capacity_samples: 2_048,
        chunk_frames: 512,
        prime_frames: 512,
        resume_watermark_samples: 256,
    };
    let mut mixer = LiveAudioMixer::with_stream_config(rate, cfg);
    mixer
        .load_clips(&[clip_a.clone(), clip_b.clone()], Some(&dir))
        .unwrap();
    let mut eager = LiveAudioMixer::new(rate);
    eager.load_clips(&[eager_a], Some(&dir)).unwrap();

    // Play 3.5 full loops across >13 ring buffer wraps and verify exact seam-free PCM parity.
    let mut start_ev = AudioEvent::one_shot(0, "a".into(), 0.9, 1.0);
    start_ev.is_music = true;
    start_ev.looping = true;
    mixer.trigger(&start_ev);
    eager.trigger(&start_ev);

    let total_frames = loop_frames * 3 + loop_frames / 2;
    let mut stream_pcm = vec![0.0f32; total_frames * 2];
    let mut eager_pcm = vec![0.0f32; total_frames * 2];
    render_chunked_with_prefill(&mut mixer, &mut stream_pcm, 384);
    eager.render_stereo_f32(&mut eager_pcm);
    assert_eq!(mixer.stream_stats().underrun_events, 0);
    let max_err = stream_pcm
        .iter()
        .zip(&eager_pcm)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(max_err < 1e-6, "loop seam parity failed: max_err={max_err}");

    // Stop with fade-out finishes and reaps voice + stream slot cleanly.
    let mut stop_fade = AudioEvent::one_shot(1, String::new(), 0.0, 1.0);
    stop_fade.is_music = true;
    stop_fade.fade_secs = 0.02; // 320 frames
    mixer.trigger(&stop_fade);
    let mut tail = vec![0.0f32; 512 * 2];
    render_chunked_with_prefill(&mut mixer, &mut tail, 128);
    assert_eq!(mixer.active_voice_count(), 0);
    assert_eq!(mixer.stream_stats().active_streams, 0);

    // Slot stealing keeps active streams strictly bounded when triggering past max_active_streams=2.
    for _ in 0..6 {
        let mut sfx = AudioEvent::one_shot_on_bus(2, "a".into(), 0.5, 1.0, AudioBus::Ambience);
        sfx.looping = true;
        mixer.trigger(&sfx);
    }
    assert_eq!(mixer.stream_stats().active_streams, 2);
    assert_eq!(mixer.active_voice_count(), 2);

    // SceneReset clears voices, effects, and active stream slots cleanly.
    mixer.trigger(&AudioEvent::scene_reset(3));
    assert_eq!(mixer.active_voice_count(), 0);
    assert_eq!(mixer.stream_stats().active_streams, 0);

    // Reloading to clip_b closes loop_a.wav file handles cleanly.
    mixer.trigger(&start_ev);
    assert!(mixer.wait_for_stream_prefill(Duration::from_secs(2)));
    mixer
        .load_clips(std::slice::from_ref(&clip_b), Some(&dir))
        .unwrap();
    assert_eq!(mixer.active_voice_count(), 0);
    assert_eq!(mixer.stream_stats().active_streams, 0);
    assert_eq!(mixer.stream_stats().loaded_stream_clips, 1);
    std::fs::remove_file(&path_a).unwrap();

    // Reloading to non-streaming clips shuts down the worker and frees the ring buffer pool.
    let synth_only = [AudioClipDesc {
        name: "beep".into(),
        path: None,
        frequency_hz: 440.0,
        duration_secs: 0.1,
        gain: 0.5,
        stream: false,
    }];
    mixer.load_clips(&synth_only, Some(&dir)).unwrap();
    let after_non_stream = mixer.stream_stats();
    assert!(!after_non_stream.worker_running);
    assert_eq!(after_non_stream.resident_ring_bytes, 0);
    assert_eq!(after_non_stream.resident_prime_bytes, 0);
    assert_eq!(after_non_stream.loaded_stream_clips, 0);

    // Repeated LiveAudioSink start / stream / reload / drop cycles clean up cleanly.
    for _ in 0..4 {
        let sink = LiveAudioSink::start(std::slice::from_ref(&clip_b), Some(&dir), true);
        assert_eq!(sink.backend(), AudioBackendKind::Null);
        assert!(sink.stream_stats().worker_running);
        let mut play_b = AudioEvent::one_shot(0, "b".into(), 0.8, 1.0);
        play_b.is_music = true;
        play_b.looping = true;
        sink.push_events(&[play_b]);
        assert_eq!(sink.stream_stats().active_streams, 1);
        sink.clear_voices();
        assert_eq!(sink.stream_stats().active_streams, 0);
        sink.reset_and_reload_clips(&synth_only, Some(&dir));
        assert!(!sink.stream_stats().worker_running);
        drop(sink);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn non_streaming_default_spawns_no_worker_and_rejects_invalid_stream_inputs() {
    let dir = temp_dir("invalid_and_default");
    let wav_path = dir.join("ok.wav");
    write_wav_mono_i16(&wav_path, 22_050, &[1_000, -1_000, 2_000, -2_000]).unwrap();
    let ogg_path = dir.join("music.ogg");
    std::fs::write(&ogg_path, b"OggS\x00\x02invalid-vorbis").unwrap();

    // Default stream=false path spawns no worker and allocates no stream ring buffers.
    let default_clip = AudioClipDesc {
        name: "ok".into(),
        path: Some("ok.wav".into()),
        frequency_hz: 440.0,
        duration_secs: 0.1,
        gain: 0.6,
        stream: false,
    };
    let mut mixer = LiveAudioMixer::new(44_100);
    mixer.load_clips(&[default_clip], Some(&dir)).unwrap();
    let stats = mixer.stream_stats();
    assert!(!stats.worker_running);
    assert_eq!(stats.resident_buffer_bytes(), 0);
    assert_eq!(mixer.loaded_clip_count(), 1);

    // Invalid stream declarations fail atomically without clobbering previously loaded clips.
    let bad_no_path = AudioClipDesc {
        name: "bad_synth".into(),
        path: None,
        frequency_hz: 440.0,
        duration_secs: 0.1,
        gain: 0.5,
        stream: true,
    };
    assert!(mixer.load_clips(&[bad_no_path], Some(&dir)).is_err());
    assert_eq!(mixer.loaded_clip_count(), 1);

    let bad_ogg = AudioClipDesc {
        name: "bad_ogg".into(),
        path: Some("music.ogg".into()),
        frequency_hz: 440.0,
        duration_secs: 0.1,
        gain: 0.5,
        stream: true,
    };
    assert!(mixer.load_clips(&[bad_ogg], Some(&dir)).is_err());
    assert_eq!(mixer.loaded_clip_count(), 1);
    assert!(!mixer.stream_stats().worker_running);

    let hdr = inspect_wav_header(&wav_path).unwrap();
    assert_eq!(hdr.total_frames, 4);
    assert_eq!(hdr.sample_rate, 22_050);

    let _ = std::fs::remove_dir_all(&dir);
}
