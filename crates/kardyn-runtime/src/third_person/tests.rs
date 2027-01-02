use super::*;

fn scene(extra: &str, script: &str) -> Simulation {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    std::fs::write(
        &path,
        format!(
            r#"
[scene]
name = "controls"
mode = "3d"
gravity = [0, -18, 0]
[[scripts]]
path = "script.ts"
[[entities]]
name = "ground"
transform = {{ position = [0, -0.25, 0] }}
body = {{ body_type = "static" }}
collider = {{ shape = "box", half_extents = [20, 0.25, 20] }}
[[entities]]
name = "hero"
transform = {{ position = [0, 0.82, 0] }}
body = {{ body_type = "kinematic" }}
collider = {{ shape = "capsule", radius = 0.3, half_height = 0.5 }}
[[entities]]
name = "target"
transform = {{ position = [4, 0.82, 0] }}
{extra}
"#
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("script.ts"), script).unwrap();
    Simulation::from_scene_file_with_options(path, true, None).unwrap()
}

fn position(sim: &Simulation, name: &str) -> Vec3 {
    sim.core.borrow().get_entity(name).unwrap().position.into()
}

#[test]
fn independent_motors_preserve_analog_input_and_limit_diagonals() {
    let mut sim = scene(
        r#"
[[entities]]
name = "second"
transform = { position = [-4, 0.82, 0] }
body = { body_type = "kinematic" }
collider = { shape = "capsule", radius = 0.3, half_height = 0.5 }
"#,
        r#"
export function onFixedUpdate(w) {
  const a = w.moveThirdPerson("hero", {forward:1, right:1, yaw:0, acceleration:600, sprint:true});
  const b = w.moveThirdPerson("second", {forward:0.5, yaw:Math.PI/2, acceleration:600});
  w.assert(Math.abs(Math.hypot(a.velocity.x,a.velocity.z)-7)<0.001, "diagonal sprint");
  w.assert(Math.abs(b.velocity.x-2)<0.001 && Math.abs(b.velocity.z)<0.001, "analog walk");
  w.assert(w.moveThirdPerson("hero", {})===null, "no extra step");
}
"#,
    );
    sim.step_ticks(30).unwrap();
    assert!((position(&sim, "second").x + 3.).abs() < 0.001);
    let p = position(&sim, "hero");
    assert!((p.x - 3.5 / std::f32::consts::SQRT_2).abs() < 0.001 && (p.x + p.z).abs() < 0.001);
}

#[test]
fn jump_requires_a_new_press_and_ground_contact() {
    let mut sim = scene(
        "",
        r#"
export function onFixedUpdate(w) {
  const m = w.moveThirdPerson("hero", {jump:w.tick !== 60, dodge:w.tick === 5});
  w.assert(!m.dodging, "no air dodge");
  if (w.tick === 1 || w.tick === 61) w.assert(m.velocity.y>5, "jump on press");
  if (w.tick >= 45 && w.tick <= 60) w.assert(m.grounded && m.velocity.y===0, "held jump");
}
"#,
    );
    sim.step_ticks(61).unwrap();
    assert!(position(&sim, "hero").y > 0.9);
}

#[test]
fn dodge_commits_to_direction_and_respects_duration_and_cooldown() {
    let mut sim = scene(
        "",
        r#"
export function onFixedUpdate(w) {
  const t = w.tick;
  const m = w.moveThirdPerson("hero", {yaw:0, right:t===1?1:0, forward:t<=10?1:0,
    dodge:t===1 || t===15 || t===37, dodgeDuration:0.125});
  w.assert(m.dodging === (t<=8 || t===37), "dodge window");
}
"#,
    );
    sim.step_ticks(8).unwrap();
    let p = position(&sim, "hero");
    assert!((p.x + p.z).abs() < 0.001 && (p.x.hypot(p.z) - 1.25).abs() < 0.001);
    sim.step_ticks(29).unwrap();
}

#[test]
fn solid_walls_interrupt_dodges_and_ceilings_stop_jump_ascent() {
    let mut sim = scene(
        r#"
[[entities]]
name = "wall"
transform = { position = [0, 1, -1] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [2, 1, 0.1] }
[[entities]]
name = "roof"
transform = { position = [0, 2, 0] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [2, 0.1, 2] }
"#,
        r#"
let ceiling = false;
export function onFixedUpdate(w) {
  const m=w.moveThirdPerson("hero",{yaw:0,forward:1,dodge:w.tick===1,dodgeSpeed:100,jump:w.tick===3});
  if(w.tick===1) w.assert(m.hitWall && Math.abs(m.velocity.z)<40, "wall limits actual speed");
  if(w.tick===2) w.assert(!m.dodging, "wall cancels dodge");
  if(ceiling) w.assert(m.velocity.y<=0, "ceiling cancels rise");
  ceiling ||= m.hitCeiling;
  if(w.tick===30) w.assert(ceiling && m.grounded, "ceiling and landing");
}
"#,
    );
    sim.step_ticks(30).unwrap();
    assert!(position(&sim, "hero").z >= -0.601);
}

#[test]
fn camera_catches_offset_edges_ignores_sensors_and_eases_back_out() {
    let mut sim = scene(
        r#"
[[entities]]
name = "trigger"
transform = { position = [0, 1, 0.9] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [1, 1, 0.1], is_sensor = true }
[[entities]]
name = "edge"
transform = { position = [0.25, 1, 2] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [0.1, 1, 0.1], layer = 2 }
"#,
        r#"
function aim(w,layers) { w.orbitCamera("hero",{height:0,pitch:0,distance:5,layers}); }
export function onInit(w) { aim(w,1); }
export function onFixedUpdate(w) {
  if(w.tick===2) w.despawnEntity("edge");
  aim(w,3);
}
"#,
    );
    assert_eq!(sim.camera().position[2], 5.);
    sim.step_once().unwrap();
    let blocked = sim.camera().position[2];
    assert!((1.6..1.9).contains(&blocked), "{blocked}");
    sim.step_once().unwrap();
    assert!((blocked..5.).contains(&sim.camera().position[2]));
    sim.step_ticks(50).unwrap();
    assert!(sim.camera().position[2] > 4.99);
}

#[test]
fn camera_tracks_moving_subject_and_releases_lock_when_target_despawns() {
    let mut sim = scene(
        "",
        r#"
export function onFixedUpdate(w) {
  if (w.tick===2) w.despawnEntity("target");
  const v=w.orbitCamera("hero",{lockTarget:"target",height:0,response:0});
  w.assert(v.locked===(w.tick===1) && Math.abs(v.yaw-Math.PI/2)<0.001,"lock fallback");
  w.moveThirdPerson("hero",{right:1,turnSpeed:100});
  if(w.tick===3) w.setCamera([2,3,4],[0,0,0]);
}
"#,
    );
    sim.step_once().unwrap();
    let p = position(&sim, "hero");
    assert!(p.z > 0. && p.x.abs() < 0.001);
    assert_eq!(p.to_array(), sim.camera().target);
    let q = sim.core.borrow().get_entity("hero").unwrap().rotation;
    assert!((Quat::from_array(q) * Vec3::NEG_Z).x > 0.99);
    sim.step_ticks(2).unwrap();
    assert_eq!(sim.camera().position, [2., 3., 4.]);
}

#[test]
fn orbit_on_bodyless_entity_wraps_short_way_and_limits_pitch() {
    let mut sim = scene(
        "",
        r#"
export function onInit(w) { w.orbitCamera("target",{yaw:3.12,pitch:5,layers:0}); }
export function onFixedUpdate(w) {
  const v=w.orbitCamera("target",{yaw:-3.12,layers:0});
  w.assert(v.yaw>3.12 && v.pitch<1.5 && v.pitch>1.4, "orbit limits");
}
"#,
    );
    sim.step_once().unwrap();
    let cam = sim.camera();
    assert!((Vec3::from(cam.position).distance(cam.target.into()) - 4.5).abs() < 0.001);
}

#[test]
fn rejected_inputs_do_not_consume_tick_and_teleports_clear_momentum() {
    let mut sim = scene(
        "",
        r#"
export function onFixedUpdate(w) {
  w.assert(w.moveThirdPerson("ground",{})===null,"static body");
  w.assert(w.moveThirdPerson("hero",{speed:-1})===null,"negative speed");
  w.assert(w.orbitCamera("hero",{pitch:NaN})===null,"bad angle");
  w.assert(w.orbitCamera("missing",{})===null,"unknown subject");
  const m=w.moveThirdPerson("hero",{dodge:true,yaw:0});
  if(w.tick===1) w.setPosition("hero",1,0.82,1);
  else w.assert(!m.dodging && m.velocity.z===0,"teleport");
}
"#,
    );
    sim.step_ticks(2).unwrap();
    assert_eq!(position(&sim, "hero").z, 1.);
}

#[test]
fn courier_replay_clears_hurdle_dodges_and_strafes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let replay = InputLog::from_file(dir.join("replay.json")).unwrap();
    let mut sim =
        Simulation::from_scene_file_with_options(dir.join("scene.toml"), true, Some(replay))
            .unwrap();
    sim.step_ticks(62).unwrap();
    let peak = position(&sim, "courier");
    assert!(peak.z.abs() < 0.2 && peak.y > 1.6);
    sim.step_ticks(36).unwrap();
    let landed = position(&sim, "courier");
    assert!(landed.z < -2. && landed.y < 0.9);
    sim.step_ticks(17).unwrap();
    assert!(position(&sim, "courier").x > 1.75);
    sim.step_ticks(75).unwrap();
    assert!(
        sim.core
            .borrow()
            .controls
            .orbit
            .as_ref()
            .unwrap()
            .view
            .locked
    );
    assert!(position(&sim, "courier").x < 0.);
    sim.step_ticks(50).unwrap();
    assert!(
        !sim.core
            .borrow()
            .controls
            .orbit
            .as_ref()
            .unwrap()
            .view
            .locked
    );
}

#[test]
fn courier_climbs_stairs_using_stick_input_and_zooms_with_scroll() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d/scene.toml");
    let mut sim = Simulation::from_scene_file_with_options(path, true, None).unwrap();
    sim.set_position("courier", [-4., 0.87, 6.]).unwrap();
    for _ in 0..79 {
        sim.step_once_with_input(BTreeSet::new(), [("gamepad_ly".to_string(), 1.)].into())
            .unwrap();
    }
    let p = position(&sim, "courier");
    assert!(p.z < 1.4 && p.y > 1.6, "{p}");
    sim.step_once_with_full_input(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., 1.])
        .unwrap();
    let cam = sim.camera();
    let distance = Vec3::from(cam.position).distance(cam.target.into());
    assert!((4.2..4.6).contains(&distance), "{distance}");
}

#[test]
fn orbit_recovers_from_initial_overlap_without_a_zero_view_direction() {
    let mut sim = scene(
        r#"
[[entities]]
name = "block"
transform = { position = [0, 2.0, 0] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [0.4, 0.1, 0.4] }
"#,
        r#"
export function onFixedUpdate(w) {
    if(w.tick===2) w.despawnEntity("block");
    w.orbitCamera("hero",{height:1.18,pitch:0});
}
"#,
    );
    sim.step_once().unwrap();
    let cam = sim.camera();
    assert_eq!(cam.position[2], 0.);
    assert!(Vec3::from(cam.position).distance(cam.target.into()) > 0.9);
    sim.step_once().unwrap();
    assert!((0.1..4.5).contains(&sim.camera().position[2]));
}

#[test]
fn third_person_controls_leave_2d_scenes_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    std::fs::write(
        &path,
        r#"
[scene]
name="flat"
mode="2d"
[[scripts]]
path="script.ts"
[[entities]]
name="player"
body={ body_type="kinematic" }
collider={ shape="box", half_extents=[0.5,0.5,0.5] }
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("script.ts"),
        r#"
export function onFixedUpdate(w) {
  w.assert(w.moveThirdPerson("player", {forward:1})===null,"no 3D movement");
  w.assert(w.orbitCamera("player", {})===null,"no 3D camera");
}
"#,
    )
    .unwrap();
    let mut sim = Simulation::from_scene_file_with_options(path, true, None).unwrap();
    let initial = sim.camera();
    sim.step_once().unwrap();
    assert_eq!(sim.camera().position, initial.position);
    assert_eq!(position(&sim, "player"), Vec3::ZERO);
}

#[test]
fn courier_cannot_walk_through_or_step_over_the_high_hurdle() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d/scene.toml");
    let mut sim = Simulation::from_scene_file_with_options(path, true, None).unwrap();
    for _ in 0..100 {
        sim.step_once_with_input(["KeyW".into(), "Shift".into()].into(), BTreeMap::new())
            .unwrap();
    }
    let p = position(&sim, "courier");
    assert!((0.6..0.7).contains(&p.z) && p.y < 0.9, "{p}");
}

#[test]
fn lock_stop_limits_only_inward_motion_for_the_locked_character() {
    let mut sim = scene(
        "",
        r#"
export function onFixedUpdate(w) {
  const t = w.tick;
  const view = w.orbitCamera("hero", {lockTarget: t <= 33 ? "target" : null});
  w.assert(!w.moveThirdPerson("hero", {lockStopDistance: -1}), "invalid stop distance");
  const m = w.moveThirdPerson("hero", {
    yaw: view.targetYaw ?? Math.PI/2, speed: 6, acceleration: 600,
    forward: t === 33 ? -1 : 1, right: t === 32 ? 1 : 0, lockStopDistance: 1.25
  });
  w.assert(!m.hitWall, "soft stop must not report a wall");
}
"#,
    );
    sim.step_ticks(31).unwrap();
    let stopped = position(&sim, "hero");
    assert!((stopped.x - 2.75).abs() < 1e-4);
    sim.step_once().unwrap();
    let side = position(&sim, "hero");
    assert!((side.x - stopped.x).abs() < 1e-4 && side.z > 0.06);
    sim.step_once().unwrap();
    assert!(position(&sim, "hero").x < 2.66);
    sim.step_ticks(2).unwrap();
    assert!(position(&sim, "hero").x > 2.8);
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn courier_replay_and_orbit_camera_are_bit_exact_across_render_frame_rates() {
    use kardyn_render::WindowHost;
    use kardyn_render::window::{FixedStepScheduler, FrameInput};

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let scene_path = dir.join("scene.toml");
    let replay = InputLog::from_file(dir.join("replay.json")).unwrap();
    let empty_buttons = BTreeSet::new();
    let empty_axes = BTreeMap::new();
    let frame_input = FrameInput {
        gamepad_buttons: &empty_buttons,
        gamepad_axes: &empty_axes,
        viewport_size: [1280, 720],
        scale_factor: 1.0,
        free_cam_active: false,
        pointer_captured: false,
    };

    let patterns: &[(&str, &[f32])] = &[
        ("24fps", &[1.0 / 24.0]),
        ("30fps", &[1.0 / 30.0]),
        ("60fps", &[1.0 / 60.0]),
        ("120fps", &[1.0 / 120.0]),
        ("144fps", &[1.0 / 144.0]),
        ("240fps", &[1.0 / 240.0]),
        (
            "jitter-hitch",
            &[0.004, 0.033, 0.007, 0.140, 0.005, 0.050, 0.016],
        ),
    ];

    for &(label, dts) in patterns {
        let sim = Simulation::from_scene_file_with_options(&scene_path, true, Some(replay.clone()))
            .unwrap();
        let mut host = InteractiveHost::new(scene_path.clone(), sim, Some(replay.clone()), None);
        let mut sched = FixedStepScheduler::new(host.fixed_dt());
        let mut ticks = 0_u64;
        let mut frame = 0_usize;
        while ticks < 240 {
            assert!(frame < 2000, "scheduler stalled under {label}");
            let report =
                sched.advance_frame(&mut host, dts[frame % dts.len()], &frame_input, |_, _| {});
            assert!(!report.paused_on_error, "{label}");
            assert!((0.0..1.0).contains(&report.alpha), "{label}");
            ticks += u64::from(report.steps_executed);
            frame += 1;
        }
        let actual = host.snapshot();
        assert_eq!(actual.tick, ticks);

        let mut baseline =
            Simulation::from_scene_file_with_options(&scene_path, true, Some(replay.clone()))
                .unwrap();
        baseline.step_ticks(ticks).unwrap();
        assert_eq!(
            actual.first_bit_diff(&baseline.render_snapshot()),
            None,
            "third-person replay diverged under {label} at tick {ticks}"
        );
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn live_third_person_jump_dodge_and_scroll_taps_survive_high_and_low_render_fps() {
    use kardyn_render::WindowHost;
    use kardyn_render::window::{FixedStepScheduler, FrameInput};

    let dir = tempfile::tempdir().unwrap();
    let scene_path = dir.path().join("scene.toml");
    std::fs::write(
        &scene_path,
        r#"
[scene]
name = "live-third-person-fps"
mode = "3d"
gravity = [0, -18, 0]
[[scripts]]
path = "script.ts"
[[entities]]
name = "ground"
transform = { position = [0, -0.25, 0] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [20, 0.25, 20] }
[[entities]]
name = "hero"
transform = { position = [0, 0.82, 0] }
body = { body_type = "kinematic" }
collider = { shape = "capsule", radius = 0.3, half_height = 0.5 }
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("script.ts"),
        r#"
let distance = 5.0;
export function onInit(w) {
  w.input.bindAction("jump", ["Space"]);
  w.input.bindAction("dodge", ["GamepadEast"]);
  w.orbitCamera("hero", { distance, pitch: 0.2, height: 1.0, response: 0 });
}
export function onFixedUpdate(w) {
  distance = Math.max(3, Math.min(8, distance - w.input.scrollDelta().y * 0.5));
  w.orbitCamera("hero", { distance, pitch: 0.2, height: 1.0, response: 0 });
  w.moveThirdPerson("hero", {
    yaw: 0,
    forward: 0,
    jump: w.input.isActionDown("jump"),
    dodge: w.input.isActionDown("dodge"),
    dodgeDuration: 0.125,
  });
}
"#,
    )
    .unwrap();

    let empty_buttons = BTreeSet::new();
    let pad_dodge: BTreeSet<String> = ["GamepadEast".into()].into();
    let empty_axes = BTreeMap::new();

    for fps in [30.0_f32, 60.0, 144.0, 240.0] {
        let sim = Simulation::from_scene_file_with_options(&scene_path, true, None).unwrap();
        let mut host = InteractiveHost::new(scene_path.clone(), sim, None, None);
        let mut sched = FixedStepScheduler::new(host.fixed_dt());
        let dt = 1.0 / fps;
        let idle = FrameInput {
            gamepad_buttons: &empty_buttons,
            gamepad_axes: &empty_axes,
            viewport_size: [1280, 720],
            scale_factor: 1.0,
            free_cam_active: false,
            pointer_captured: false,
        };

        let advance = |sched: &mut FixedStepScheduler, host: &mut InteractiveHost, count: u32| {
            let mut ticks = 0;
            for _ in 0..(count * 5) {
                let report = sched.advance_frame(host, dt, &idle, |_, _| {});
                assert!(!report.paused_on_error);
                ticks += report.steps_executed;
                if ticks >= count {
                    return;
                }
            }
            panic!("scheduler stalled at {fps} fps");
        };

        // Settle hero on the ground.
        advance(&mut sched, &mut host, 4);

        // Brief jump tap + scroll zoom accumulated across any zero-step frames.
        sched.set_key("Space", true);
        sched.set_key("Space", false);
        sched.add_scroll(0.0, 2.0);
        let mut jumped = false;
        for _ in 0..20 {
            sched.advance_frame(&mut host, dt, &idle, |_, _| {});
            let snap = host.snapshot();
            let hero = snap.entities.iter().find(|e| e.name == "hero").unwrap();
            if hero.position[1] > 0.95 {
                jumped = true;
                let cam_dist =
                    Vec3::from(snap.camera.position).distance(Vec3::from(snap.camera.target));
                assert!(
                    (cam_dist - 4.0).abs() < 0.05,
                    "scroll zoom drifted at {fps}fps: dist={cam_dist}"
                );
                break;
            }
        }
        assert!(jumped, "brief jump tap lost at {fps}fps");

        // Wait until hero lands back on ground.
        advance(&mut sched, &mut host, 60);
        let pre_dodge_z = host
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "hero")
            .unwrap()
            .position[2];

        // Single-frame gamepad dodge tap (can fall on a zero-step frame at 144/240fps).
        let pad_frame = FrameInput {
            gamepad_buttons: &pad_dodge,
            ..idle.clone()
        };
        sched.advance_frame(&mut host, dt, &pad_frame, |_, _| {});
        advance(&mut sched, &mut host, 10);
        let post_dodge_z = host
            .snapshot()
            .entities
            .iter()
            .find(|e| e.name == "hero")
            .unwrap()
            .position[2];
        assert!(
            post_dodge_z < pre_dodge_z - 0.8,
            "gamepad dodge tap lost at {fps}fps: pre={pre_dodge_z}, post={post_dodge_z}"
        );
    }
}

#[test]
fn camera_fov_changes_preserve_pose_and_reject_bad_angles() {
    let mut sim = scene(
        "[camera]\nfit_aspect = 1.5",
        r#"
export function onInit(w) { w.setCamera([2,3,4], [0,0,0]); w.setCameraFov(42); }
export function onFixedUpdate(w) {
    if (w.tick === 1) {
        for (const f of [-50, 1, 179, 360, NaN, Infinity, -Infinity, null, "60"]) w.setCameraFov(f);
    } else w.setCameraFov(w.tick === 2 ? 1.5 : 178.5);
}
"#,
    );
    let mut expected = sim.camera();
    assert_eq!(expected.fov_deg, 42.);
    assert_eq!(expected.position, [2., 3., 4.]);
    assert_eq!(expected.fit_aspect, Some(1.5));
    for fov in [42., 1.5, 178.5] {
        sim.step_once().unwrap();
        expected.fov_deg = fov;
        assert_eq!(sim.camera(), expected);
        assert_eq!(sim.snapshot().camera, expected);
    }
}

#[test]
fn camera_fov_ignores_2d_scenes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("camera.ts"),
        "export function onInit(w) { w.setCameraFov(72); }",
    )
    .unwrap();
    let scene = Scene::from_toml_str(
        "[scene]\nname='ortho'\nmode='2d'\n[camera]\nfov_deg=48\n[[scripts]]\npath='camera.ts'",
    )
    .unwrap();
    let sim = Simulation::from_scene(scene, dir.path()).unwrap();
    assert_eq!(sim.camera().fov_deg, 48.);
}
