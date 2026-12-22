//! End-to-end tests for native audio bus routing, per-bus filtering, aux sends,
//! dynamic music transitions, bad-input rejection, and live/offline PCM parity.

use kardyn_audio::LiveAudioMixer;
use kardyn_core::audio::LIVE_MASTER_HEADROOM;
use kardyn_core::{AudioEvent, Scene, mix_events_stereo_pcm};
use kardyn_runtime::{Simulation, SimulationConfig};
use tempfile::TempDir;

#[test]
fn scripted_audio_mixing_validates_inputs_and_matches_live_offline_pcm() {
    let dir = TempDir::new().unwrap();
    let script = r#"
import type { WorldApi } from "../../sdk/kardyn";

export function onInit(w: WorldApi) {
  // Default getter states.
  w.assert(w.getAudioBusVolume("ambience") === 1, "default ambience volume");
  w.assert(w.getAudioBusVolume("voice") === 1, "default voice volume");
  w.assert(w.getAudioBusVolume("ui") === 1, "default ui volume");
  w.assert(w.getAudioBusSend("sfx") === 0, "default sfx send");
  w.assert(w.getAudioBusFilter("music").mode === "off", "default music filter");
  w.assert(w.getAudioAuxEffect().mode === "off", "default aux effect");

  // Configure valid bus filter, bus send, aux delay, and volume ramp.
  w.assert(
    w.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 700, q: 0.8, mix: 1, fadeSeconds: 0.04 }),
    "set music lowPass"
  );
  w.assert(w.getAudioBusFilter("music").mode === "lowPass", "read music filter");

  w.assert(
    w.setAudioAuxEffect({
      mode: "delay",
      delaySeconds: 0.06,
      feedback: 0.4,
      dampingHz: 5000,
      crossFeed: 0.5,
      returnGain: 0.8,
      fadeSeconds: 0.02,
    }),
    "set aux delay"
  );
  w.assert(w.getAudioAuxEffect().mode === "delay", "read aux delay");

  w.assert(w.setAudioBusSend("sfx", 0.7, 0.02), "set sfx send");
  w.assert(Math.abs(w.getAudioBusSend("sfx") - 0.7) < 1e-4, "read sfx send");

  w.assert(w.setAudioBusVolume("music", 0.75, 0.05), "ramp music bus");
  w.assert(Math.abs(w.getAudioBusVolume("music") - 0.75) < 1e-4, "read ramped music volume");

  // Bad inputs must return false and preserve existing mixer state.
  w.assert(!w.setAudioBusVolume("music", NaN), "reject NaN volume");
  w.assert(!w.setAudioBusVolume("music", 0.5, -0.1), "reject negative fade");
  w.assert(!w.setAudioBusVolume("music", 0.5, NaN), "reject NaN fade");
  w.assert(!w.setAudioBusVolume("music", 0.5, null as any), "reject null fade");
  w.assert(!w.setAudioBusVolume("bogus" as any, 0.5), "reject invalid bus");
  w.assert(Math.abs(w.getAudioBusVolume("music") - 0.75) < 1e-4, "preserve music volume");

  w.assert(!w.setAudioBusSend("master" as any, 0.5), "reject master send");
  w.assert(!w.setAudioBusSend("sfx", 1.5), "reject send > 1");
  w.assert(!w.setAudioBusSend("sfx", -0.1), "reject send < 0");
  w.assert(!w.setAudioBusSend("sfx", 0.4, NaN), "reject NaN send fade");
  w.assert(Math.abs(w.getAudioBusSend("sfx") - 0.7) < 1e-4, "preserve sfx send");

  w.assert(!w.setAudioBusFilter("music", undefined as any), "reject undefined filter");
  w.assert(!w.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 5 } as any), "reject cutoff < 20");
  w.assert(!w.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: NaN }), "reject NaN cutoff");
  w.assert(!w.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 500, q: NaN }), "reject NaN q");
  w.assert(!w.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 500, extra: 1 } as any), "reject unknown filter field");
  w.assert(w.getAudioBusFilter("music").mode === "lowPass", "preserve music filter");

  w.assert(!w.setAudioAuxEffect({ mode: "delay", feedback: 0.99 }), "reject runaway feedback");
  w.assert(!w.setAudioAuxEffect({ mode: "room", roomSize: 5 }), "reject roomSize > 2");
  w.assert(!w.setAudioAuxEffect({ mode: "delay", delaySeconds: 0 }), "reject zero delay");
  w.assert(w.getAudioAuxEffect().mode === "delay", "preserve aux delay");

  // Start initial calm track and reject invalid transitions without interrupting it.
  w.assert(
    w.transitionMusic({
      clip: "calm",
      volume: 0.7,
      looping: true,
      fadeSeconds: 0.04,
      mode: "crossfade",
      curve: "equalPower",
      continuity: "restart",
    }),
    "start calm via transitionMusic"
  );
  w.assert(!w.transitionMusic({ clip: "does_not_exist", fadeSeconds: 0.2 }), "reject unknown clip");
  w.assert(!w.transitionMusic({ clip: "", fadeSeconds: 0.2 }), "reject empty clip");
  w.assert(!w.transitionMusic({ clip: "combat", volume: 0 }), "reject zero volume");
  w.assert(!w.transitionMusic({ clip: "combat", fadeSeconds: -1 }), "reject negative fade");
}

export function onFixedUpdate(w: WorldApi) {
  if (w.tick === 2) {
    w.playSound("hit", 0.9, 1.0, "sfx");
    w.playSound("click", 0.6, 1.0, "ui");
    // Invalid bus routing is ignored cleanly.
    w.playSound("click", 0.6, 1.0, "master" as any);
  }
  if (w.tick === 10) {
    w.assert(
      w.transitionMusic({
        clip: "combat",
        volume: 0.7,
        looping: true,
        fadeSeconds: 0.1,
        mode: "crossfade",
        curve: "equalPower",
        continuity: "syncTime",
      }),
      "crossfade to combat with syncTime"
    );
  }
  if (w.tick === 18) {
    w.playSoundAt("hit", [4, 0, 0], 0.8, 1.0, 20, 1, "ambience");
  }
  if (w.tick === 24) {
    w.assert(w.setAudioBusFilter("music", null), "clear music filter via null");
    w.assert(w.getAudioBusFilter("music").mode === "off", "music filter cleared");
    w.assert(w.setAudioAuxEffect(null), "clear aux effect via null");
    w.assert(w.getAudioAuxEffect().mode === "off", "aux effect cleared");
  }
}
"#;
    std::fs::write(dir.path().join("script.ts"), script).unwrap();

    let toml = r#"
[scene]
name = "audio-mixing-e2e"
mode = "2d"
fixed_dt = 0.02
gravity = [0.0, 0.0, 0.0]
seed = 16

[[scripts]]
path = "script.ts"

[[audio]]
name = "calm"
frequency_hz = 220.0
duration_secs = 1.0
gain = 0.35

[[audio]]
name = "combat"
frequency_hz = 330.0
duration_secs = 1.0
gain = 0.35

[[audio]]
name = "hit"
frequency_hz = 750.0
duration_secs = 0.08
gain = 0.5

[[audio]]
name = "click"
frequency_hz = 1600.0
duration_secs = 0.04
gain = 0.35
"#;

    let scene = Scene::from_toml_str(toml).unwrap();
    let mut sim = Simulation::from_scene_with_config(
        scene,
        dir.path(),
        SimulationConfig {
            is_test: true,
            replay: None,
            record_full_audio: true,
            script_snapshot: None,
        },
    )
    .unwrap();
    sim.step_ticks(30).unwrap();

    let snap = sim.snapshot();
    assert_eq!(snap.tick, 30);

    let events = sim.recorded_audio_events();
    let clips = sim.all_recorded_audio_clips();
    let rate = 16_000u32;

    let offline = mix_events_stereo_pcm(
        rate,
        sim.fixed_dt(),
        snap.tick,
        &clips,
        &events,
        Some(sim.base_dir()),
    )
    .unwrap();
    let offline_repeat = mix_events_stereo_pcm(
        rate,
        sim.fixed_dt(),
        snap.tick,
        &clips,
        &events,
        Some(sim.base_dir()),
    )
    .unwrap();
    assert_eq!(offline, offline_repeat, "offline mix must be deterministic");

    // Step LiveAudioMixer on the exact same recorded event stream and assert parity.
    let mut live = LiveAudioMixer::new(rate);
    live.load_clips(&clips, Some(sim.base_dir())).unwrap();
    let total_frames = offline.len() / 2;
    let mut live_pcm = vec![0i16; offline.len()];
    let mut scheduled: Vec<(usize, &AudioEvent)> = events
        .iter()
        .map(|e| {
            (
                ((e.tick as f64 * sim.fixed_dt() as f64) * rate as f64) as usize,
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

    let peak_off = offline.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    let peak_live = live_pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(peak_off > 4_000 && peak_live > 3_000);

    let max_err = offline
        .iter()
        .zip(&live_pcm)
        .map(|(&o, &l)| (l as f32 - o as f32 * LIVE_MASTER_HEADROOM).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_err <= 2.0,
        "live/offline parity drift exceeded 2 i16 units: max_err={max_err}"
    );
}

#[test]
fn scripted_group_isolation_room_tail_and_fade_out_in_pcm() {
    let dir = TempDir::new().unwrap();
    let script = r#"
import type { WorldApi } from "../../sdk/kardyn";

export function onInit(w: WorldApi) {
  // Low-pass music while leaving ui unfiltered; send sfx to room reverb while voice stays dry.
  w.assert(w.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 250 }), "lp music");
  w.assert(
    w.setAudioAuxEffect({ mode: "room", roomSize: 0.75, feedback: 0.6, dampingHz: 4000, returnGain: 0.9 }),
    "enable room aux"
  );
  w.assert(w.setAudioBusSend("sfx", 0.9), "send sfx to room");
}

export function onFixedUpdate(w: WorldApi) {
  // Tick 1: bright tone on filtered music bus.
  if (w.tick === 1) w.playSound("bright", 1.0, 1.0, "music");
  // Tick 10: identical bright tone on unfiltered ui bus.
  if (w.tick === 10) w.playSound("bright", 1.0, 1.0, "ui");
  // Tick 20: short ping on dry voice bus (no send).
  if (w.tick === 20) w.playSound("ping", 1.0, 1.0, "voice");
  // Tick 35: short ping on wet sfx bus (sent to room).
  if (w.tick === 35) w.playSound("ping", 1.0, 1.0, "sfx");
}
"#;
    std::fs::write(dir.path().join("script.ts"), script).unwrap();

    let toml = r#"
[scene]
name = "audio-isolation-pcm"
mode = "2d"
fixed_dt = 0.02
gravity = [0.0, 0.0, 0.0]
seed = 17

[[scripts]]
path = "script.ts"

[[audio]]
name = "bright"
frequency_hz = 2800.0
duration_secs = 0.10
gain = 0.6

[[audio]]
name = "ping"
frequency_hz = 600.0
duration_secs = 0.02
gain = 0.7
"#;

    let scene = Scene::from_toml_str(toml).unwrap();
    let mut sim = Simulation::from_scene_with_config(
        scene,
        dir.path(),
        SimulationConfig {
            is_test: true,
            replay: None,
            record_full_audio: true,
            script_snapshot: None,
        },
    )
    .unwrap();
    sim.step_ticks(55).unwrap();

    let rate = 16_000u32;
    let pcm = mix_events_stereo_pcm(
        rate,
        sim.fixed_dt(),
        sim.snapshot().tick,
        &sim.all_recorded_audio_clips(),
        &sim.recorded_audio_events(),
        Some(sim.base_dir()),
    )
    .unwrap();

    let rms_window = |start_frame: usize, end_frame: usize| -> f64 {
        let mut sum = 0.0f64;
        let mut n = 0usize;
        for f in start_frame..end_frame {
            let l = pcm[f * 2] as f64;
            let r = pcm[f * 2 + 1] as f64;
            sum += 0.5 * (l * l + r * r);
            n += 1;
        }
        (sum / n.max(1) as f64).sqrt()
    };

    // 1 tick = 0.02s = 320 frames at 16 kHz.
    let music_bright = rms_window(320 + 100, 320 + 1_200);
    let ui_bright = rms_window(10 * 320 + 100, 10 * 320 + 1_200);
    assert!(
        ui_bright > 5_000.0 && music_bright < ui_bright * 0.05,
        "music low-pass must attenuate 2800 Hz without affecting ui: music={music_bright:.1} ui={ui_bright:.1}"
    );

    // Dry voice ping ends after 0.02s (1 tick = 320 frames); frames +640..+2000 must be silent.
    let voice_tail = rms_window(20 * 320 + 640, 20 * 320 + 2_000);
    // Wet sfx ping produces room reverb tail across frames +640..+2000.
    let sfx_tail = rms_window(35 * 320 + 640, 35 * 320 + 2_000);
    assert!(
        voice_tail < 1.0 && sfx_tail > 100.0,
        "room aux send must affect sfx without bleeding into voice: voice_tail={voice_tail:.2} sfx_tail={sfx_tail:.2}"
    );
}

const BOUNDARY_SOURCE: &str = r#"
export function onInit(w: any) {
  w.setAudioBusVolume("sfx", 0.2);
  w.setAudioBusFilter("sfx", { mode: "lowPass", cutoffHz: 250 });
  w.setAudioBusSend("sfx", 0.9);
  w.setAudioAuxEffect({ mode: "delay", delaySeconds: 0.03, feedback: 0.6 });
  w.playMusic("tone", 0.5, true);
  w.playSound("tone");
}
export function onFixedUpdate(w: any) {
  if (w.tick === 2) {
    w.playSound("outgoing");
    w.loadScene("next.toml");
  }
}
"#;

const BOUNDARY_DESTINATION: &str = r#"
export function onInit(w: any) {
  w.assert(w.getAudioBusVolume("sfx") === 1, "fresh bus volume");
  w.assert(w.getAudioBusFilter("sfx").mode === "off", "fresh filter");
  w.assert(w.getAudioBusSend("sfx") === 0, "fresh send");
  w.assert(w.getAudioAuxEffect().mode === "off", "fresh aux");
  w.playSound("tone");
}
"#;

fn boundary_scene(script: &str) -> String {
    format!(
        r#"
[scene]
name = "audio-boundary"
mode = "2d"
fixed_dt = 0.02
[[scripts]]
path = "{script}"
[[audio]]
name = "tone"
frequency_hz = 2800.0
duration_secs = 0.02
gain = 0.4
[[audio]]
name = "outgoing"
frequency_hz = 600.0
duration_secs = 0.02
"#
    )
}

fn boundary_fixture(destination: &str) -> (TempDir, Simulation) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("source.ts"), BOUNDARY_SOURCE).unwrap();
    std::fs::write(dir.path().join("next.ts"), destination).unwrap();
    std::fs::write(dir.path().join("scene.toml"), boundary_scene("source.ts")).unwrap();
    std::fs::write(dir.path().join("next.toml"), boundary_scene("next.ts")).unwrap();
    let sim = Simulation::from_scene_file_with_config(
        dir.path().join("scene.toml"),
        SimulationConfig {
            is_test: true,
            record_full_audio: true,
            ..Default::default()
        },
    )
    .unwrap();
    (dir, sim)
}

fn is_reset(event: &AudioEvent) -> bool {
    matches!(
        event.mixer_command,
        Some(kardyn_core::audio::AudioMixerCommand::SceneReset)
    )
}

fn rewrite_watched_scene(path: &std::path::Path, source: &str) {
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, source).unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified + std::time::Duration::from_secs(1))
        .unwrap();
}

#[test]
fn scene_boundary_resets_live_and_recorded_audio_before_destination_init() {
    let (dir, mut sim) = boundary_fixture(BOUNDARY_DESTINATION);
    let mut live = LiveAudioMixer::new(16_000);
    live.load_clips(&sim.audio_clips(), Some(dir.path()))
        .unwrap();
    let initial = sim.drain_live_audio();
    for event in &initial {
        live.trigger(event);
    }
    // Populate the outgoing filter and aux delay histories.
    live.render_stereo_i16(&mut vec![0; 640]);
    sim.step_ticks(2).unwrap();
    assert!(sim.take_scene_transitioned());
    // Destination initialization must survive a tick before the sink drains it.
    sim.step_once().unwrap();
    let boundary = sim.drain_live_audio();
    assert_eq!(boundary.len(), 3);
    assert_eq!(boundary[0].clip, "outgoing");
    assert!(is_reset(&boundary[1]));
    assert_eq!(boundary[1].tick, 2);
    assert_eq!(boundary[2].clip, "tone");
    assert_eq!(
        sim.recorded_audio_events(),
        [initial, boundary.clone()].concat()
    );
    live.load_clips(&sim.audio_clips(), Some(dir.path()))
        .unwrap();
    for event in &boundary {
        live.trigger(event);
    }
    assert_eq!(live.bus_volume(kardyn_core::AudioBus::Sfx), 1.0);
    assert_eq!(live.bus_send(kardyn_core::AudioBus::Sfx), 0.0);
    let mut actual = vec![0; 3200];
    live.render_stereo_i16(&mut actual);
    let mut cold = LiveAudioMixer::new(16_000);
    cold.load_clips(&sim.audio_clips(), Some(dir.path()))
        .unwrap();
    cold.trigger(boundary.last().unwrap());
    let mut expected = vec![0; actual.len()];
    cold.render_stereo_i16(&mut expected);
    assert_eq!(
        actual, expected,
        "no outgoing filtering, voices or effect tails"
    );
    assert!(actual.iter().any(|&sample| sample != 0));
    assert!(actual[640..].iter().all(|&sample| sample == 0));
    let offline = mix_events_stereo_pcm(
        16_000,
        sim.fixed_dt(),
        6,
        &sim.all_recorded_audio_clips(),
        &sim.recorded_audio_events(),
        Some(dir.path()),
    )
    .unwrap();
    let frame = (2.0 * sim.fixed_dt() as f64 * 16_000.0) as usize;
    let dry = mix_events_stereo_pcm(
        16_000,
        sim.fixed_dt(),
        6,
        &sim.audio_clips(),
        &[boundary.last().unwrap().clone()],
        Some(dir.path()),
    )
    .unwrap();
    assert_eq!(&offline[frame * 2..], &dry[frame * 2..]);
}

#[test]
fn failed_scene_initialization_keeps_outgoing_audio_without_publishing_reset() {
    let (_dir, mut sim) = boundary_fixture(
        r#"
export function onInit(w: any) {
  w.playSound("tone");
  throw new Error("destination init failed");
}
"#,
    );
    let initial = sim.drain_live_audio();
    sim.step_once().unwrap();
    assert!(sim.step_once().is_err());
    assert!(!sim.take_scene_transitioned());
    let events = sim.drain_live_audio();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].clip, "outgoing");
    assert!(!sim.recorded_audio_events().iter().any(is_reset));
    assert_eq!(sim.recorded_audio_events(), [initial, events].concat());
}

#[test]
fn scene_hot_reload_publishes_reset_and_preserves_recording_only_on_success() {
    let (dir, mut sim) = boundary_fixture(BOUNDARY_DESTINATION);
    sim.drain_live_audio();
    sim.step_once().unwrap();
    let before = sim.recorded_audio_events();
    let path = dir.path().join("scene.toml");
    rewrite_watched_scene(&path, "invalid scene");
    assert!(sim.check_hot_reload().is_err());
    assert_eq!(sim.recorded_audio_events(), before);
    assert!(sim.drain_live_audio().is_empty());
    std::fs::write(
        dir.path().join("broken.ts"),
        "export function onInit(w: any) { w.playSound('tone'); throw new Error('failed reload init'); }",
    ).unwrap();
    rewrite_watched_scene(&path, &boundary_scene("broken.ts"));
    assert!(sim.check_hot_reload().is_err());
    assert_eq!(sim.recorded_audio_events(), before);
    assert!(sim.drain_live_audio().is_empty());
    rewrite_watched_scene(&path, &boundary_scene("next.ts"));
    assert!(sim.check_hot_reload().unwrap());
    sim.step_once().unwrap();
    let events = sim.drain_live_audio();
    assert_eq!(events.len(), 2);
    assert!(is_reset(&events[0]));
    assert_eq!(events[0].tick, 0);
    assert_eq!(events[1].clip, "tone");
    assert_eq!(sim.recorded_audio_events(), events);
    // More than bounded history proves the full-recording option survived reload.
    for _ in 0..4100 {
        assert!(sim.set_audio_bus_send(kardyn_core::AudioBus::Sfx, 0.5, 0.0));
    }
    assert_eq!(sim.recorded_audio_events().len(), 4102);
    assert!(sim.drain_live_audio().len() <= 4096);
}

#[test]
fn undrained_live_init_events_survive_ticks_and_script_only_reload_keeps_mixer_state() {
    let (dir, mut sim) = boundary_fixture(BOUNDARY_DESTINATION);
    sim.step_once().unwrap();
    assert_eq!(sim.drain_live_audio(), sim.recorded_audio_events());
    let before = sim.recorded_audio_events();
    std::fs::write(dir.path().join("source.ts"), "export function onFixedUpdate(w: any) { w.assert(Math.abs(w.getAudioBusSend('sfx') - 0.9) < 1e-6, 'send retained'); }").unwrap();
    sim.reload_scripts().unwrap();
    sim.step_once().unwrap();
    assert_eq!(sim.recorded_audio_events(), before);
    assert!(sim.drain_live_audio().is_empty());
}

#[test]
fn saturated_live_queue_keeps_destination_reset_and_initialization() {
    let (_dir, mut sim) = boundary_fixture(BOUNDARY_DESTINATION);
    for _ in 0..4100 {
        assert!(sim.set_audio_bus_send(kardyn_core::AudioBus::Sfx, 0.5, 0.0));
    }
    sim.step_ticks(2).unwrap();
    let events = sim.drain_live_audio();
    assert_eq!(events.len(), 4096);
    assert!(is_reset(&events[events.len() - 2]));
    assert_eq!(events.last().unwrap().clip, "tone");
}
