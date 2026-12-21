#![cfg(not(any(target_os = "android", target_os = "ios")))]

use kardyn_core::{InputLog, WorldSnapshot};
use kardyn_render::WindowHost;
use kardyn_render::window::{FixedStepScheduler, FrameInput};
use kardyn_runtime::{InteractiveHost, Simulation};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Lightweight `WindowHost` wrapper exposing full `Simulation` history alongside
/// the production `FixedStepScheduler`.
struct SimWindowHost {
    sim: Simulation,
    drained_audio: Vec<kardyn_core::AudioEvent>,
}

impl SimWindowHost {
    fn new(sim: Simulation) -> Self {
        let mut host = Self {
            sim,
            drained_audio: Vec::new(),
        };
        host.drained_audio.extend(host.sim.drain_live_audio());
        host
    }
}

impl WindowHost for SimWindowHost {
    fn has_menu(&self) -> bool {
        self.sim.has_menu()
    }

    fn fixed_dt(&self) -> f32 {
        self.sim.fixed_dt()
    }

    fn step_tick(&mut self, keys_down: &BTreeSet<String>) -> anyhow::Result<()> {
        self.step_tick_with_input(keys_down, &BTreeMap::new(), [0.5, 0.5], [0.0, 0.0])
    }

    fn step_tick_with_input(
        &mut self,
        keys_down: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
    ) -> anyhow::Result<()> {
        if self.sim.has_replay() {
            self.sim.step_once()?;
        } else {
            self.sim.step_once_with_full_input(
                keys_down.clone(),
                axes.clone(),
                mouse_pos,
                scroll_delta,
            )?;
        }
        self.drained_audio.extend(self.sim.drain_live_audio());
        Ok(())
    }

    fn check_hot_reload(&mut self) -> anyhow::Result<bool> {
        self.sim.check_hot_reload()
    }

    fn snapshot(&self) -> WorldSnapshot {
        self.sim.snapshot()
    }

    fn on_reset(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    fn on_exit(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum FrameRateProfile {
    Constant(f32),
    JitterAndHitch,
}

impl FrameRateProfile {
    fn name(self) -> String {
        match self {
            Self::Constant(fps) => format!("{fps}fps"),
            Self::JitterAndHitch => "jitter-hitch".into(),
        }
    }

    fn dt_for_frame(self, frame_index: usize) -> f32 {
        match self {
            Self::Constant(fps) => 1.0 / fps,
            Self::JitterAndHitch => {
                const PATTERN: &[f32] = &[
                    0.004, 0.008, 0.033, 0.002, 0.120, 0.050, 0.006, 0.017, 0.250, 0.011, 0.041,
                    0.003,
                ];
                PATTERN[frame_index % PATTERN.len()]
            }
        }
    }
}

fn empty_frame_input<'a>(
    buttons: &'a BTreeSet<String>,
    axes: &'a BTreeMap<String, f32>,
) -> FrameInput<'a> {
    FrameInput {
        gamepad_buttons: buttons,
        gamepad_axes: axes,
        viewport_size: [1280, 720],
        scale_factor: 1.0,
        free_cam_active: false,
        pointer_captured: false,
    }
}

fn drive_host_until_tick<H: WindowHost>(
    host: &mut H,
    profile: FrameRateProfile,
    target_tick: u64,
) -> (u64, usize, usize, usize) {
    let mut sched = FixedStepScheduler::new(host.fixed_dt());
    let buttons = BTreeSet::new();
    let axes = BTreeMap::new();
    let input = empty_frame_input(&buttons, &axes);
    let mut frames = 0usize;
    let mut zero_step_frames = 0usize;
    let mut multi_step_frames = 0usize;
    let mut total_steps = 0u64;

    while total_steps < target_tick {
        let dt = profile.dt_for_frame(frames);
        let report = sched.advance_frame(host, dt, &input, |_, _| {});
        assert!(
            !report.paused_on_error,
            "unexpected error under {}",
            profile.name()
        );
        assert!(
            report.steps_executed <= 8,
            "exceeded max substeps under {}",
            profile.name()
        );
        assert!(
            (0.0..1.0).contains(&report.alpha),
            "alpha out of [0, 1) under {}: {}",
            profile.name(),
            report.alpha
        );
        if report.steps_executed == 0 {
            zero_step_frames += 1;
        } else if report.steps_executed > 1 {
            multi_step_frames += 1;
        }
        total_steps += u64::from(report.steps_executed);
        frames += 1;
        assert!(
            frames < 200_000,
            "scheduler stalled under {}",
            profile.name()
        );
    }

    (total_steps, frames, zero_step_frames, multi_step_frames)
}

#[test]
fn beacon_03_combat_and_ability_drills_are_bit_exact_across_render_frame_rates() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let scene_path = dir.join("scene.toml");

    let profiles = [
        FrameRateProfile::Constant(24.0),
        FrameRateProfile::Constant(30.0),
        FrameRateProfile::Constant(60.0),
        FrameRateProfile::Constant(90.0),
        FrameRateProfile::Constant(120.0),
        FrameRateProfile::Constant(144.0),
        FrameRateProfile::Constant(240.0),
        FrameRateProfile::JitterAndHitch,
    ];

    for (replay_name, target_tick) in [("combat.json", 240_u64), ("ability-drill.json", 390_u64)] {
        let replay = InputLog::from_file(dir.join(replay_name)).unwrap();

        for profile in profiles {
            // Exercise the production desktop InteractiveHost + FixedStepScheduler.
            let sim =
                Simulation::from_scene_file_with_options(&scene_path, true, Some(replay.clone()))
                    .unwrap();
            let mut host =
                InteractiveHost::new(scene_path.clone(), sim, Some(replay.clone()), None);
            let (reached, _frames, zero_steps, multi_steps) =
                drive_host_until_tick(&mut host, profile, target_tick);

            if let FrameRateProfile::Constant(fps) = profile {
                if fps > 60.0 {
                    assert!(zero_steps > 0, "expected zero-step frames at {fps}fps");
                }
                if fps < 60.0 {
                    assert!(multi_steps > 0, "expected multi-step frames at {fps}fps");
                }
            } else {
                assert!(zero_steps > 0 && multi_steps > 0);
            }

            let actual = host.snapshot();
            assert_eq!(actual.tick, reached);

            // Compare bit-for-bit against a direct tick-stepped baseline at the exact same tick.
            let mut baseline =
                Simulation::from_scene_file_with_options(&scene_path, true, Some(replay.clone()))
                    .unwrap();
            baseline.step_ticks(reached).unwrap();
            let expected = baseline.render_snapshot();

            assert_eq!(
                actual.first_bit_diff(&expected),
                None,
                "{replay_name} diverged under {} at tick {reached}",
                profile.name()
            );

            // Also verify full-history snapshot (audio events, collisions, logs) via SimWindowHost.
            if matches!(
                profile,
                FrameRateProfile::Constant(30.0)
                    | FrameRateProfile::Constant(144.0)
                    | FrameRateProfile::JitterAndHitch
            ) {
                let mut full_sim = Simulation::from_scene_file_with_options(
                    &scene_path,
                    true,
                    Some(replay.clone()),
                )
                .unwrap();
                full_sim.enable_audio_recording();
                let mut full_host = SimWindowHost::new(full_sim);
                let (full_reached, _, _, _) =
                    drive_host_until_tick(&mut full_host, profile, target_tick);
                assert_eq!(full_reached, reached);
                let full_actual = full_host.snapshot();
                let full_expected = baseline.snapshot();
                assert_eq!(
                    full_actual.first_bit_diff(&full_expected),
                    None,
                    "{replay_name} full snapshot diverged under {}",
                    profile.name()
                );
                let strike_ticks: Vec<u64> = full_host
                    .drained_audio
                    .iter()
                    .filter(|ev| ev.clip == "strike")
                    .map(|ev| ev.tick)
                    .collect();
                if replay_name == "combat.json" {
                    assert_eq!(strike_ticks, [139, 172, 205]);
                } else {
                    assert_eq!(strike_ticks, [139]);
                }
            }
        }
    }
}

#[test]
fn on_after_fixed_update_hook_ordering_with_combat_and_collisions_in_2d_and_3d() {
    let profiles = [
        FrameRateProfile::Constant(24.0),
        FrameRateProfile::Constant(30.0),
        FrameRateProfile::Constant(60.0),
        FrameRateProfile::Constant(120.0),
        FrameRateProfile::Constant(144.0),
        FrameRateProfile::Constant(240.0),
        FrameRateProfile::JitterAndHitch,
    ];

    for mode in ["2d", "3d"] {
        let dir = tempfile::tempdir().unwrap();
        let scene_path = dir.path().join("scene.toml");
        let collider_shape = r#"{ shape = "box", half_extents = [0.2, 0.2, 0.2] }"#;
        std::fs::write(
            &scene_path,
            format!(
                r#"
[scene]
name = "hook-timing-{mode}"
mode = "{mode}"
gravity = [0, 0, 0]

[[scripts]]
path = "timing.ts"

[[entities]]
name = "hero"
tags = ["hero"]
health = 10
transform = {{ position = [0, 0, 0] }}
body = {{ body_type = "kinematic" }}
collider = {collider_shape}

[[entities]]
name = "target"
tags = ["foe"]
health = 10
transform = {{ position = [1.0, 0, 0] }}
body = {{ body_type = "dynamic", mass = 1.0, linear_damping = 0.0, fixed_rotation = true }}
collider = {{ shape = "box", half_extents = [0.2, 0.2, 0.2], layer = 2 }}

[[entities]]
name = "gate"
tags = ["sensor"]
transform = {{ position = [1.65, 0, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.15, 1.0, 1.0], is_sensor = true, layer = 4 }}

[[entities]]
name = "wall"
tags = ["wall"]
transform = {{ position = [2.35, 0, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.2, 1.0, 1.0], layer = 8 }}
"#
            ),
        )
        .unwrap();

        std::fs::write(
            dir.path().join("timing.ts"),
            r#"
let tickCollisions: string[] = [];
let hitTick = 0;
let sensorTick = 0;
let wallTick = 0;

export function onFixedUpdate(w: any, dt: number) {
  tickCollisions = [];
  const before = w.combatState("hero")!;
  const hpBefore = w.combatState("target")!.health;
  w.assert(Math.abs(dt - w.dt) < 1e-7, "dt mismatch in onFixedUpdate");
  w.log(`pre:${w.tick}:${before.phase}:${before.hits.length}:${hpBefore}`);

  if (w.tick === 2) {
    const ok = w.startMelee("hero", {
      hitbox: { range: 2.0, direction: [1, 0, 0], halfAngleDeg: 45, tag: "foe", layers: 2 },
      damage: 4,
      knockback: 18,
      windupTicks: 2,
      activeTicks: 2,
      recoveryTicks: 2,
    });
    w.assert(ok, "startMelee must succeed on tick 2");
  }
}

export function onCollision(w: any, ev: any) {
  const pair = [ev.entityA, ev.entityB].sort().join("+");
  const hero = w.combatState("hero")!;
  const targetHp = w.combatState("target")!.health;
  // Combat runs before physics on every tick, so collisions caused by knockback
  // already see reduced health on the impact tick and all later ticks.
  if (w.tick >= 4) {
    w.assert(targetHp === 6, `expected post-hit hp 6 during collision on tick ${w.tick}, got ${targetHp}`);
  }
  if (ev.isSensor && pair === "gate+target" && sensorTick === 0) {
    sensorTick = w.tick;
  }
  if (!ev.isSensor && pair === "target+wall" && wallTick === 0) {
    wallTick = w.tick;
  }
  tickCollisions.push(`${pair}:${ev.isSensor ? "sensor" : "solid"}:hits=${hero.hits.length}`);
  w.log(`col:${w.tick}:${pair}:${ev.isSensor ? "S" : "C"}:hp=${targetHp}`);
}

export function onAfterFixedUpdate(w: any, dt: number) {
  w.assert(Math.abs(dt - w.dt) < 1e-7, "dt mismatch in onAfterFixedUpdate");
  const after = w.combatState("hero")!;
  const hpAfter = w.combatState("target")!.health;
  if (after.hits.length > 0) {
    w.assert(w.tick === 4, `expected hit on tick 4 (2 windup ticks from tick 2), got ${w.tick}`);
    w.assert(after.hits.length === 1 && after.hits[0].damage === 4 && after.hits[0].remaining === 6, "hit payload");
    w.assert(after.phase === "active", `expected next-tick phase active after first active tick, got ${after.phase}`);
    w.assert(w.getEntity("target")!.position.x > 1.15, "dynamic target must already move on hit tick");
    hitTick = w.tick;
    w.playSound("hit", 1, 1);
  }
  w.ui.text(0.5, 0.1, `tick=${w.tick} hp=${hpAfter} hit=${hitTick}`, 1, [1, 1, 1, 1], "center");
  w.log(`post:${w.tick}:${after.phase}:${after.hits.length}:${hpAfter}:${tickCollisions.join(",")}`);
  if (w.tick === 24) {
    w.assert(hitTick === 4, "missing melee hit");
    w.assert(sensorTick >= 4 && sensorTick < wallTick, `bad collision sequence sensor=${sensorTick} wall=${wallTick}`);
    w.assert(wallTick > 4 && wallTick <= 20, `wall collision out of range: ${wallTick}`);
  }
}
"#,
        )
        .unwrap();

        // Direct 60 Hz tick baseline.
        let mut baseline =
            Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
        baseline.step_ticks(24).unwrap();
        let base_snap = baseline.snapshot();
        assert!(
            base_snap
                .logs
                .iter()
                .any(|l| l.starts_with("col:") && l.contains("gate+target:S"))
        );
        assert!(
            base_snap
                .logs
                .iter()
                .any(|l| l.starts_with("col:") && l.contains("target+wall:C"))
        );

        // Verify exact hook ordering on the hit tick (tick 4) and collision ticks.
        let pre4 = base_snap
            .logs
            .iter()
            .position(|l| l == "pre:4:active:0:10")
            .unwrap();
        let post4 = base_snap
            .logs
            .iter()
            .position(|l| l.starts_with("post:4:active:1:6:"))
            .unwrap();
        assert!(pre4 < post4);

        let col_idx = base_snap
            .logs
            .iter()
            .position(|l| l.contains("target+wall:C"))
            .unwrap();
        let col_tick: u64 = base_snap.logs[col_idx]
            .split(':')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let pre_col = base_snap
            .logs
            .iter()
            .position(|l| l.starts_with(&format!("pre:{col_tick}:")))
            .unwrap();
        let post_col = base_snap
            .logs
            .iter()
            .position(|l| l.starts_with(&format!("post:{col_tick}:")))
            .unwrap();
        assert!(
            pre_col < col_idx && col_idx < post_col,
            "{mode}: expected pre < col < post on tick {col_tick}"
        );

        // Now drive through FixedStepScheduler across every render frame rate.
        for profile in profiles {
            let sim = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
            let mut host = SimWindowHost::new(sim);
            let (reached, _, _, _) = drive_host_until_tick(&mut host, profile, 24);

            let mut ref_sim =
                Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
            ref_sim.step_ticks(reached).unwrap();

            let actual = host.snapshot();
            let expected = ref_sim.snapshot();
            assert_eq!(
                actual.first_bit_diff(&expected),
                None,
                "{mode} combat/collision/onAfterFixedUpdate diverged under {} at tick {reached}",
                profile.name()
            );
            assert_eq!(
                actual.logs,
                expected.logs,
                "{mode} logs under {}",
                profile.name()
            );
            assert_eq!(
                host.drained_audio
                    .iter()
                    .filter(|e| e.clip == "hit")
                    .map(|e| e.tick)
                    .collect::<Vec<_>>(),
                [4],
                "{mode} hit audio tick under {}",
                profile.name()
            );
        }
    }
}

#[test]
fn on_after_fixed_update_respects_pause_hot_reload_and_scene_transition_fixed_dt_change() {
    let dir = tempfile::tempdir().unwrap();
    let scene_a = dir.path().join("scene_a.toml");
    let scene_b = dir.path().join("scene_b.toml");
    let script_a = dir.path().join("a.ts");
    let script_b = dir.path().join("b.ts");

    std::fs::write(
        &scene_a,
        r#"
[scene]
name = "scene-a"
mode = "3d"
fixed_dt = 0.016666668
gravity = [0, 0, 0]

[[scripts]]
path = "a.ts"

[[entities]]
name = "hero"
health = 5
transform = { position = [0, 0, 0] }
body = { body_type = "kinematic" }
collider = { shape = "box", half_extents = [0.2, 0.2, 0.2] }

[[entities]]
name = "dummy"
tags = ["foe"]
health = 5
transform = { position = [0, 0, -1] }
body = { body_type = "kinematic" }
collider = { shape = "box", half_extents = [0.2, 0.2, 0.2] }
"#,
    )
    .unwrap();

    std::fs::write(
        &scene_b,
        r#"
[scene]
name = "scene-b"
mode = "3d"
fixed_dt = 0.008333334
gravity = [0, 0, 0]

[[scripts]]
path = "b.ts"

[[entities]]
name = "hero"
health = 5
transform = { position = [0, 0, 0] }
body = { body_type = "kinematic" }
collider = { shape = "box", half_extents = [0.2, 0.2, 0.2] }
"#,
    )
    .unwrap();

    // Scene A:
    // tick 1: start 1-windup, 1-active, 2-recovery melee swing.
    // tick 2: active tick hits dummy -> onAfterFixedUpdate logs hit.
    // tick 3..4: pause menu freezes swing in recovery and suppresses onAfterFixedUpdate.
    // tick 5: unpause -> swing resumes recovery, onAfterFixedUpdate runs with 0 hits.
    // tick 6: queue loadScene("scene_b.toml") -> onAfterFixedUpdate STILL runs on tick 6 before transition!
    std::fs::write(
        &script_a,
        r#"
export function onFixedUpdate(w: any) {
  const c = w.combatState("hero")!;
  w.log(`a_pre:${w.tick}:${c.phase}:${c.hits.length}`);
  if (w.tick === 1) {
    w.assert(w.startMelee("hero", {
      hitbox: { range: 2, tag: "foe" },
      damage: 2,
      windupTicks: 1,
      activeTicks: 1,
      recoveryTicks: 2,
    }), "start swing");
  } else if (w.tick === 3) {
    w.assert(w.ui.setMenu({
      pause: true,
      width: 100,
      height: 80,
      root: { kind: "button", id: "resume", text: "Resume" },
    }), "open pause menu");
  } else if (w.tick === 5) {
    w.assert(w.ui.setMenu(null), "close pause menu");
  } else if (w.tick === 6) {
    w.assert(w.loadScene("scene_b.toml"), "queue scene transition");
  }
}

export function onAfterFixedUpdate(w: any) {
  const c = w.combatState("hero")!;
  w.log(`a_post:${w.tick}:${c.phase}:${c.hits.length}`);
}
"#,
    )
    .unwrap();

    std::fs::write(
        &script_b,
        r#"
export function onFixedUpdate(w: any, dt: number) {
  w.assert(Math.abs(dt - 1 / 120) < 1e-6, `scene B dt=${dt}`);
  w.log(`b_pre:${w.tick}`);
}
export function onAfterFixedUpdate(w: any, dt: number) {
  w.assert(Math.abs(dt - 1 / 120) < 1e-6, `scene B post dt=${dt}`);
  w.log(`b_post:${w.tick}`);
}
"#,
    )
    .unwrap();

    let sim = Simulation::from_scene_file_with_options(&scene_a, true, None).unwrap();
    let mut host = SimWindowHost::new(sim);
    let mut sched = FixedStepScheduler::new(host.fixed_dt());
    let buttons = BTreeSet::new();
    let axes = BTreeMap::new();
    let input = empty_frame_input(&buttons, &axes);

    // Run at 30 FPS (2 ticks/frame) for 3 frames -> reaches tick 6 and transitions to 120 Hz scene B.
    let f1 = sched.advance_frame(&mut host, 1.0 / 30.0, &input, |_, _| {});
    assert_eq!(f1.steps_executed, 2);
    assert!(!f1.fixed_dt_changed);

    let f2 = sched.advance_frame(&mut host, 1.0 / 30.0, &input, |_, _| {});
    assert_eq!(f2.steps_executed, 2);
    assert!(!f2.fixed_dt_changed);

    // Frame 3 at 20 FPS (normally 3 ticks at 60 Hz): tick 5 unpauses, tick 6 queues scene B (120 Hz).
    // Scheduler must detect fixed_dt change immediately on tick 6 and NOT execute a 3rd tick with the old step count.
    let f3 = sched.advance_frame(&mut host, 1.0 / 20.0, &input, |_, _| {});
    assert_eq!(f3.steps_executed, 2);
    assert!(f3.fixed_dt_changed);
    assert!((sched.fixed_dt() - 1.0 / 120.0).abs() < 1e-6);

    // Next 60 FPS frame (16.67ms) must now execute 2 ticks in 120 Hz scene B!
    let f4 = sched.advance_frame(&mut host, 1.0 / 60.0, &input, |_, _| {});
    assert_eq!(f4.steps_executed, 2);
    assert!(!f4.fixed_dt_changed);

    let snap = host.snapshot();
    assert_eq!(snap.scene_name, "scene-b");
    assert_eq!(snap.tick, 8);
    assert_eq!(
        snap.logs,
        vec![
            "a_pre:1:idle:0",
            "a_post:1:active:0",
            "a_pre:2:active:0",
            "a_post:2:recovery:1",
            "a_pre:3:recovery:1",
            // Tick 3 and tick 4 are paused: no a_post, stale hit cleared.
            "a_pre:4:recovery:0",
            "a_pre:5:recovery:0",
            "a_post:5:recovery:0",
            "a_pre:6:recovery:0",
            // Tick 6 still runs onAfterFixedUpdate before transitioning to scene B.
            "a_post:6:idle:0",
            "b_pre:7",
            "b_post:7",
            "b_pre:8",
            "b_post:8",
        ]
    );

    // Hot-reload scene B to remove onAfterFixedUpdate, then restore it.
    std::fs::write(
        &script_b,
        "export function onFixedUpdate(w: any) { w.log(`b_only:${w.tick}`); }",
    )
    .unwrap();
    host.sim.reload_scripts().unwrap();
    let f5 = sched.advance_frame(&mut host, 1.0 / 120.0, &input, |_, _| {});
    assert_eq!(f5.steps_executed, 1);
    assert_eq!(
        host.snapshot().logs.last().map(String::as_str),
        Some("b_only:9")
    );

    std::fs::write(
        &script_b,
        "export function onAfterFixedUpdate(w: any) { w.log(`b_restored:${w.tick}`); }",
    )
    .unwrap();
    host.sim.reload_scripts().unwrap();
    let f6 = sched.advance_frame(&mut host, 1.0 / 120.0, &input, |_, _| {});
    assert_eq!(f6.steps_executed, 1);
    assert_eq!(
        host.snapshot().logs.last().map(String::as_str),
        Some("b_restored:10")
    );
}

#[test]
fn live_keyboard_and_gamepad_strike_taps_survive_high_and_low_render_fps() {
    let dir = tempfile::tempdir().unwrap();
    let scene_path = dir.path().join("scene.toml");
    std::fs::write(
        &scene_path,
        r#"
[scene]
name = "live-taps"
mode = "3d"
gravity = [0, 0, 0]

[[scripts]]
path = "taps.ts"

[[entities]]
name = "hero"
health = 5
transform = { position = [0, 0, 0] }
body = { body_type = "kinematic" }
collider = { shape = "box", half_extents = [0.2, 0.2, 0.2] }

[[entities]]
name = "foe"
tags = ["foe"]
health = 5
transform = { position = [0, 0, -1] }
body = { body_type = "kinematic" }
collider = { shape = "box", half_extents = [0.2, 0.2, 0.2] }
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("taps.ts"),
        r#"
export function onInit(w: any) {
  w.input.bindAction("attack", ["KeyJ", "GamepadWest"]);
}
export function onFixedUpdate(w: any) {
  if (w.input.wasActionPressed("attack")) {
    w.startMelee("hero", {
      hitbox: { range: 2, tag: "foe" },
      damage: 1,
      activeTicks: 1,
      recoveryTicks: 1,
    });
  }
}
export function onAfterFixedUpdate(w: any) {
  const hits = w.combatState("hero")!.hits;
  if (hits.length > 0) {
    w.log(`hit:${w.tick}:${hits[0].remaining}`);
  }
}
"#,
    )
    .unwrap();

    for fps in [30.0_f32, 60.0, 144.0, 240.0] {
        let sim = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
        let mut host = SimWindowHost::new(sim);
        let mut sched = FixedStepScheduler::new(host.fixed_dt());
        let empty_buttons = BTreeSet::new();
        let pad_west: BTreeSet<String> = ["GamepadWest".into()].into();
        let empty_axes = BTreeMap::new();
        let dt = 1.0 / fps;

        // Warm up 2 ticks.
        let mut ticks = 0u32;
        for _ in 0..16 {
            let r = sched.advance_frame(
                &mut host,
                dt,
                &empty_frame_input(&empty_buttons, &empty_axes),
                |_, _| {},
            );
            assert!(!r.paused_on_error);
            ticks += r.steps_executed;
            if ticks >= 2 {
                break;
            }
        }
        assert_eq!(ticks, 2);

        // Brief keyboard tap (pressed & released immediately before the frame advances).
        sched.set_key("KeyJ", true);
        sched.set_key("KeyJ", false);
        let mut hit_after_key = false;
        for _ in 0..12 {
            sched.advance_frame(
                &mut host,
                dt,
                &empty_frame_input(&empty_buttons, &empty_axes),
                |_, _| {},
            );
            if host.snapshot().logs.len() == 1 {
                hit_after_key = true;
                break;
            }
        }
        assert!(hit_after_key, "keyboard tap dropped at {fps}fps");

        // Advance past 1-tick recovery so the next strike can start.
        for _ in 0..10 {
            sched.advance_frame(
                &mut host,
                dt,
                &empty_frame_input(&empty_buttons, &empty_axes),
                |_, _| {},
            );
        }

        // Brief gamepad tap lasting only one render frame (even a zero-step frame at 144/240fps!).
        sched.advance_frame(
            &mut host,
            dt,
            &empty_frame_input(&pad_west, &empty_axes),
            |_, _| {},
        );
        let mut hit_after_pad = false;
        for _ in 0..12 {
            sched.advance_frame(
                &mut host,
                dt,
                &empty_frame_input(&empty_buttons, &empty_axes),
                |_, _| {},
            );
            if host.snapshot().logs.len() == 2 {
                hit_after_pad = true;
                break;
            }
        }
        assert!(hit_after_pad, "gamepad tap dropped at {fps}fps");

        let foe = host
            .snapshot()
            .entities
            .into_iter()
            .find(|e| e.name == "foe")
            .unwrap();
        assert_eq!(
            foe.combat.unwrap().health,
            Some(3),
            "expected 2 hits at {fps}fps"
        );
    }
}

#[test]
fn combat_targeting_semantics_hold_in_crowded_2d_and_3d_scenes() {
    for mode in ["2d", "3d"] {
        let dir = tempfile::tempdir().unwrap();
        let scene_path = dir.path().join("scene.toml");
        let mut toml = format!(
            r#"
[scene]
name = "crowded-{mode}"
mode = "{mode}"
gravity = [0, 0, 0]

[[scripts]]
path = "crowd.ts"

[[entities]]
name = "hero"
health = 20
transform = {{ position = [0, 0, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "box", half_extents = [0.2, 0.2, 0.2], layer = 1 }}

[[entities]]
name = "beta"
tags = ["enemy"]
health = 6
transform = {{ position = [1.0, 1.0, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "box", half_extents = [0.15, 0.15, 0.15], layer = 2 }}

[[entities]]
name = "alpha"
tags = ["enemy"]
health = 6
transform = {{ position = [1.0, -1.0, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "box", half_extents = [0.15, 0.15, 0.15], layer = 2 }}

[[entities]]
name = "shielded"
tags = ["enemy"]
health = 6
transform = {{ position = [1.5, 0.2, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "box", half_extents = [0.15, 0.15, 0.15], layer = 2 }}

[[entities]]
name = "occluded"
tags = ["enemy"]
health = 6
transform = {{ position = [1.9, 0.0, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "box", half_extents = [0.15, 0.15, 0.15], layer = 2 }}

[[entities]]
name = "wall"
transform = {{ position = [0.85, 0.0, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.08, 0.08, 0.08], layer = 4 }}

[[entities]]
name = "beacon"
tags = ["usable"]
transform = {{ position = [0.5, 0.2, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.1, 0.1, 0.1], layer = 8, is_sensor = true }}
"#
        );

        // Add 100 nearby untagged props in a ring around the hero to stress filtering & occlusion.
        for i in 0..100 {
            let angle = (i as f32 / 100.0) * std::f32::consts::TAU;
            let r = 2.6 + (i % 4) as f32 * 0.2;
            let x = angle.cos() * r;
            let y = if mode == "2d" { angle.sin() * r } else { 0.0 };
            let z = if mode == "2d" { 0.0 } else { angle.sin() * r };
            toml.push_str(&format!(
                r#"
[[entities]]
name = "prop_{i}"
transform = {{ position = [{x:.3}, {y:.3}, {z:.3}] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.12, 0.12, 0.12], layer = 2 }}
"#
            ));
        }

        std::fs::write(&scene_path, toml).unwrap();
        std::fs::write(
            dir.path().join("crowd.ts"),
            r#"
export function onFixedUpdate(w: any) {
  if (w.tick === 1) {
    // Sensors are selectable, never block sight, and equal distances break ties alphabetically.
    const nearest = w.interactionTarget("hero", {
      range: 2.2, direction: [1, 0, 0], halfAngleDeg: 50, layers: 2, tag: "enemy",
    });
    w.assert(nearest === "alpha", `expected alpha, got ${nearest}`);
    const sensor = w.interactionTarget("hero", {
      range: 2.0, direction: [1, 0, 0], halfAngleDeg: 45, layers: 8, tag: "usable",
    });
    w.assert(sensor === "beacon", `expected beacon, got ${sensor}`);
    // occluders=0 bypasses wall occlusion for both tagged and untagged queries.
    const unoccluded = w.interactionTarget("hero", {
      range: 2.2, direction: [1, 0, 0], halfAngleDeg: 5, layers: 2, occluders: 0, tag: "enemy",
    });
    w.assert(unoccluded === "occluded", `expected occluded with occluders=0, got ${unoccluded}`);
    const untaggedBlocked = w.interactionTarget("hero", {
      range: 2.2, direction: [1, 0, 0], halfAngleDeg: 5, layers: 2,
    });
    w.assert(untaggedBlocked === null, `expected wall to block untagged query, got ${untaggedBlocked}`);
    // Shielded absorbs tick 1 damage via meleeArmor=5 for 1 tick; still counts as struck for this swing.
    w.assert(w.abilities.apply("shielded", { id: "guard", durationTicks: 1, modifiers: { meleeArmor: 5 } }), "guard");
    w.assert(w.startMelee("hero", {
      hitbox: { range: 2.2, direction: [1, 0, 0], halfAngleDeg: 50, layers: 2, tag: "enemy" },
      damage: 2,
      activeTicks: 3,
      recoveryTicks: 1,
    }), "start swing");
  }
  if (w.tick === 2) {
    // Move the wall out of the way on active tick 2 so occluded becomes visible mid-swing.
    w.setPosition("wall", 0.85, 5.0, 0);
  }
  if (w.tick === 5) {
    // Untagged melee swing exercises the overlap_sphere pre-filtered path across all 100 nearby props.
    w.assert(w.startMelee("hero", {
      hitbox: { range: 2.2, direction: [1, 0, 0], halfAngleDeg: 15, layers: 2 },
      damage: 1,
      activeTicks: 2,
    }), "start untagged swing");
  }
}

export function onAfterFixedUpdate(w: any) {
  const hits = w.combatState("hero")!.hits.map((h: any) => `${h.target}:${h.damage}:${h.remaining}`);
  if (hits.length > 0) {
    w.log(`t${w.tick}:${hits.join(",")}`);
  }
}
"#,
        )
        .unwrap();

        let mut sim = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
        sim.step_ticks(7).unwrap();
        let snap = sim.snapshot();
        assert_eq!(
            snap.logs,
            vec![
                "t1:alpha:2:4,beta:2:4",
                "t2:occluded:2:4",
                "t5:shielded:1:5,occluded:1:3"
            ],
            "{mode} crowded targeting mismatch"
        );
        let hp = |name: &str| {
            snap.entities
                .iter()
                .find(|e| e.name == name)
                .unwrap()
                .combat
                .as_ref()
                .unwrap()
                .health
        };
        assert_eq!(hp("alpha"), Some(4));
        assert_eq!(hp("beta"), Some(4));
        assert_eq!(hp("occluded"), Some(3));
        // Shielded was struck on tick 1 while armor blocked all damage, so tick 2 did not re-strike it;
        // the separate untagged swing on tick 5 hit it once for 1 damage.
        assert_eq!(hp("shielded"), Some(5));
    }
}

#[test]
fn kinematic_recoil_and_dynamic_collision_timing_match_across_render_frame_rates() {
    let profiles = [
        FrameRateProfile::Constant(24.0),
        FrameRateProfile::Constant(30.0),
        FrameRateProfile::Constant(60.0),
        FrameRateProfile::Constant(120.0),
        FrameRateProfile::Constant(144.0),
        FrameRateProfile::Constant(240.0),
        FrameRateProfile::JitterAndHitch,
    ];

    for mode in ["2d", "3d"] {
        let dir = tempfile::tempdir().unwrap();
        let scene_path = dir.path().join("scene.toml");
        std::fs::write(
            &scene_path,
            format!(
                r#"
[scene]
name = "recoil-collision-{mode}"
mode = "{mode}"
gravity = [0, 0, 0]

[[scripts]]
path = "recoil.ts"

[[entities]]
name = "hero"
health = 10
transform = {{ position = [0, 0, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "box", half_extents = [0.15, 0.15, 0.15], layer = 1 }}

[[entities]]
name = "kin_target"
tags = ["foe"]
health = 10
transform = {{ position = [0.8, 0, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "box", half_extents = [0.15, 0.15, 0.15], layer = 2 }}

[[entities]]
name = "stop_wall"
transform = {{ position = [1.55, 0, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.15, 1.0, 1.0], layer = 4 }}

[[entities]]
name = "proj"
transform = {{ position = [-2.0, 2.0, 0] }}
body = {{ body_type = "dynamic", mass = 1.0, linear_velocity = [12.0, 0.0, 0.0], linear_damping = 0.0, fixed_rotation = true }}
collider = {{ shape = "box", half_extents = [0.15, 0.15, 0.15], layer = 16 }}

[[entities]]
name = "tripwire"
transform = {{ position = [-0.4, 2.0, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.1, 1.0, 1.0], is_sensor = true, layer = 32 }}

[[entities]]
name = "backstop"
transform = {{ position = [0.8, 2.0, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.15, 1.0, 1.0], layer = 32 }}
"#
            ),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("recoil.ts"),
            r#"
export function onFixedUpdate(w: any) {
  if (w.tick === 3) {
    w.assert(w.startMelee("hero", {
      hitbox: { range: 1.5, direction: [1, 0, 0], halfAngleDeg: 30, tag: "foe", layers: 2 },
      damage: 3,
      knockback: 24,
      windupTicks: 1,
      activeTicks: 2,
    }), "start recoil swing");
  }
}

export function onCollision(w: any, ev: any) {
  const pair = [ev.entityA, ev.entityB].sort().join("+");
  w.log(`c:${w.tick}:${pair}:${ev.isSensor ? "S" : "C"}`);
}

export function onAfterFixedUpdate(w: any) {
  const k = w.getEntity("kin_target")!.position;
  w.assert(k.x <= 1.26, `kinematic recoil tunneled past stop_wall: x=${k.x}`);
  const hits = w.combatState("hero")!.hits;
  if (hits.length > 0) {
    w.log(`h:${w.tick}:${hits[0].target}:${k.x.toFixed(3)}`);
  }
}
"#,
        )
        .unwrap();

        let mut base = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
        base.step_ticks(30).unwrap();
        let base_snap = base.snapshot();
        assert!(
            base_snap
                .logs
                .iter()
                .any(|l| l.starts_with("h:4:kin_target:"))
        );
        assert!(base_snap.logs.iter().any(|l| l.contains("proj+tripwire:S")));
        assert!(base_snap.logs.iter().any(|l| l.contains("backstop+proj:C")));
        let kin_pos = base_snap
            .entities
            .iter()
            .find(|e| e.name == "kin_target")
            .unwrap()
            .position;
        assert!(
            (1.0..=1.26).contains(&kin_pos[0]),
            "{mode}: expected kinematic target stopped near wall, got {:?}",
            kin_pos
        );

        for profile in profiles {
            let sim = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
            let mut host = SimWindowHost::new(sim);
            let (reached, _, _, _) = drive_host_until_tick(&mut host, profile, 30);

            let mut ref_sim =
                Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
            ref_sim.step_ticks(reached).unwrap();
            let actual = host.snapshot();
            let expected = ref_sim.snapshot();
            assert_eq!(
                actual.first_bit_diff(&expected),
                None,
                "{mode} recoil/projectile timing diverged under {} at tick {reached}",
                profile.name()
            );
            assert_eq!(actual.logs, expected.logs);
        }
    }
}

#[test]
fn crowded_arena_multi_actor_combat_determinism_and_timing() {
    let dir = tempfile::tempdir().unwrap();
    let scene_path = dir.path().join("arena.toml");
    let mut toml = String::from(
        r#"
[scene]
name = "crowded-arena"
mode = "3d"
gravity = [0, 0, 0]

[[scripts]]
path = "arena.ts"
"#,
    );

    // 16 fighters around a ring, paired into 8 duelists + 8 targets.
    for i in 0..8 {
        let angle = (i as f32 / 8.0) * std::f32::consts::TAU;
        let ax = angle.cos() * 4.0;
        let az = angle.sin() * 4.0;
        let tx = angle.cos() * 5.2;
        let tz = angle.sin() * 5.2;
        toml.push_str(&format!(
            r#"
[[entities]]
name = "fighter_{i}"
tags = ["fighter"]
health = 500
transform = {{ position = [{ax:.3}, 0, {az:.3}] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "capsule", radius = 0.25, half_height = 0.45, layer = 1 }}

[[entities]]
name = "dummy_{i}"
tags = ["dummy"]
health = 500
transform = {{ position = [{tx:.3}, 0, {tz:.3}] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "capsule", radius = 0.25, half_height = 0.45, layer = 2 }}
"#
        ));
    }

    // 200 static arena props within combat range of the ring to stress spatial queries.
    for i in 0..200 {
        let angle = (i as f32 / 200.0) * std::f32::consts::TAU;
        let r = 3.2 + (i % 7) as f32 * 0.45;
        let px = angle.cos() * r;
        let pz = angle.sin() * r;
        toml.push_str(&format!(
            r#"
[[entities]]
name = "pillar_{i}"
transform = {{ position = [{px:.3}, 0.5, {pz:.3}] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [0.1, 0.5, 0.1], layer = 2 }}
"#
        ));
    }

    std::fs::write(&scene_path, toml).unwrap();
    std::fs::write(
        dir.path().join("arena.ts"),
        r#"
export function onFixedUpdate(w: any) {
  for (let i = 0; i < 8; i++) {
    const angle = (i / 8) * Math.PI * 2;
    const dir: [number, number, number] = [Math.cos(angle), 0, Math.sin(angle)];
    if (w.tick % 6 === 1) {
      w.startMelee(`fighter_${i}`, {
        hitbox: { range: 2.4, direction: dir, halfAngleDeg: 55, tag: "dummy", layers: 2, occluders: 4 },
        damage: 1,
        windupTicks: 0,
        activeTicks: 4,
        recoveryTicks: 1,
      });
    }
    w.interactionTarget(`fighter_${i}`, {
      range: 2.4, direction: dir, halfAngleDeg: 55, tag: "dummy", layers: 2, occluders: 4,
    });
  }
}

export function onAfterFixedUpdate(w: any) {
  if (w.tick === 120) {
    let totalDamage = 0;
    for (let i = 0; i < 8; i++) {
      totalDamage += 500 - w.combatState(`dummy_${i}`)!.health!;
    }
    w.assert(totalDamage === 8 * 20, `expected 160 total melee damage across 20 cycles, got ${totalDamage}`);
  }
}
"#,
    )
    .unwrap();

    let mut sim = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
    let stats = sim.profile_ticks(120).unwrap();
    println!(
        "[crowded_arena_120ticks] total_ms={:.3} script_ms={:.3} physics_ms={:.3}",
        stats.total_ms, stats.script_ms, stats.physics_ms
    );

    // Verify cross-frame-rate determinism under 30 FPS and 144 FPS as well.
    let base_snap = sim.snapshot();
    for profile in [
        FrameRateProfile::Constant(30.0),
        FrameRateProfile::Constant(144.0),
    ] {
        let s = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
        let mut host = SimWindowHost::new(s);
        let (reached, _, _, _) = drive_host_until_tick(&mut host, profile, 120);
        if reached == 120 {
            assert_eq!(host.snapshot().first_bit_diff(&base_snap), None);
        } else {
            let mut ref_s =
                Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
            ref_s.step_ticks(reached).unwrap();
            assert_eq!(host.snapshot().first_bit_diff(&ref_s.snapshot()), None);
        }
    }
}
