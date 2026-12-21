use super::*;

const ACTOR: &str = r#"
[[entities]]
name = "actor"
render = { primitive = "mesh", mesh = "assets/courier.glb" }
[entities.animation.machine]
initial = "rest"
parameters = { speed = 0.0, roll = false }
blend_duration = 0.12
transitions = [
  { from = "roll", to = "rest", on_finish = true, blend_duration = 0.0 },
  { from = "roll", to = "roll" },
  { to = "roll", when = { roll = true } },
  { to = "stride", when = { speed = { min = 1.0, max = 5.0 } } },
  { to = "race", when = { speed = { min = 5.0 } } },
  { to = "rest" },
]
[entities.animation.machine.states]
rest = { clip = "idle" }
stride = { clip = "walk" }
race = { clip = "run" }
roll = { clip = "dodge", speed = 2.0, looping = false }
"#;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d")
}

fn parse(entities: &str) -> Result<Scene> {
    Ok(Scene::from_toml_str(&format!(
        "[scene]\nname='clips'\nmode='3d'\n{entities}"
    ))?)
}

fn sim() -> Simulation {
    Simulation::from_scene(parse(ACTOR).unwrap(), &dir()).unwrap()
}

fn playback(sim: &Simulation) -> AnimationState {
    sim.core.borrow().entities[0].animation.clone().unwrap()
}

fn speed(sim: &Simulation, v: f32) {
    assert!(
        sim.core
            .borrow_mut()
            .set_animation_parameter("actor", "speed", Parameter::Number(v))
    );
}

#[test]
fn invalid_graphs_and_missing_asset_clips_fail_at_load() {
    for (from, to) in [
        ("initial = \"rest\"", "initial = \"missing\""),
        ("to = \"race\"", "to = \"unknown\""),
        ("from = \"roll\"", "from = \"missing\""),
        ("min = 1.0", "min = 5.0"),
        ("speed = 2.0", "speed = 0.0"),
        ("roll = true", "roll = 2"),
        ("roll = false", "other = false"),
        ("looping = false", "looping = true"),
        ("blend_duration = 0.12", "blend_duration = -1.0"),
        ("speed = 0.0", "speed = nan"),
    ] {
        assert!(parse(&ACTOR.replace(from, to)).is_err(), "{to}");
    }
    let invalid = parse(&ACTOR.replace("clip = \"run\"", "clip = \"no-clip\"")).unwrap();
    let message = Simulation::from_scene(invalid, &dir())
        .err()
        .unwrap()
        .to_string();
    assert!(
        message.contains("race") && message.contains("no-clip"),
        "{message}"
    );
}

#[test]
fn ordered_ranges_hold_current_clip_and_interrupted_fades_use_visible_pose() {
    let mut sim = sim();
    assert_eq!(playback(&sim).clip.as_deref(), Some("idle"));
    speed(&sim, 1.);
    sim.step_ticks(3).unwrap();
    let mut walk = playback(&sim);
    assert_eq!(walk.clip.as_deref(), Some("walk"));
    assert!((walk.time - 0.05).abs() < 1e-5);
    assert_eq!(walk.previous_clip.as_deref(), Some("idle"));
    speed(&sim, 5.);
    sim.step_once().unwrap();
    let run = playback(&sim);
    assert_eq!(run.clip.as_deref(), Some("run"));
    walk.machine = None;
    assert_eq!(run.previous_state.as_deref(), Some(&walk));
    sim.step_ticks(10).unwrap();
    assert!(playback(&sim).previous_state.is_none());
}

#[test]
fn one_shot_finishes_at_scaled_clip_end_and_only_one_rule_fires_per_tick() {
    let mut sim = sim();
    speed(&sim, 6.);
    assert!(
        sim.core
            .borrow_mut()
            .set_animation_parameter("actor", "roll", Parameter::Flag(true))
    );
    sim.step_once().unwrap();
    assert!(
        sim.core
            .borrow_mut()
            .set_animation_parameter("actor", "roll", Parameter::Flag(false))
    );
    sim.step_ticks(5).unwrap();
    let roll = playback(&sim);
    assert_eq!(roll.clip.as_deref(), Some("dodge"));
    assert!(roll.time >= 0.18 && !roll.looping);
    sim.step_once().unwrap();
    let rest = playback(&sim);
    assert_eq!(rest.clip.as_deref(), Some("idle"));
    assert!(rest.previous_state.is_none());
    sim.step_once().unwrap();
    assert_eq!(playback(&sim).clip.as_deref(), Some("run"));
}

#[test]
fn paused_machine_keeps_inputs_and_manual_clip_takes_over() {
    let mut sim = sim();
    assert!(sim.core.borrow_mut().set_animation_control(
        "actor",
        AnimationControlSpec {
            playing: Some(false),
            ..Default::default()
        }
    ));
    speed(&sim, 3.);
    sim.step_ticks(5).unwrap();
    assert_eq!(playback(&sim).time, 0.);
    assert_eq!(
        sim.core.borrow().animation_state("actor").as_deref(),
        Some("rest")
    );
    assert!(sim.core.borrow_mut().set_animation_control(
        "actor",
        AnimationControlSpec {
            playing: Some(true),
            ..Default::default()
        }
    ));
    sim.step_once().unwrap();
    assert_eq!(
        sim.core.borrow().animation_state("actor").as_deref(),
        Some("stride")
    );
    assert!(sim.core.borrow_mut().set_animation_control(
        "actor",
        AnimationControlSpec {
            clip: Some("jump".into()),
            reset_time: true,
            ..Default::default()
        }
    ));
    sim.step_ticks(10).unwrap();
    assert_eq!(playback(&sim).clip.as_deref(), Some("jump"));
    assert!(!sim.core.borrow_mut().set_animation_parameter(
        "actor",
        "speed",
        Parameter::Number(4.)
    ));
    assert!(sim.core.borrow().animation_state("actor").is_none());
}

#[test]
fn scripted_inputs_are_typed_and_isolated_between_actors() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("assets")).unwrap();
    let asset = "assets/courier.glb";
    std::fs::copy(dir().join(asset), temp.path().join(asset)).unwrap();
    let mut scene = parse(&format!(
        "{ACTOR}{}\n[[scripts]]\npath='test.ts'",
        ACTOR.replace("actor", "other")
    ))
    .unwrap();
    std::fs::write(
        temp.path().join("test.ts"),
        r#"
export function onInit(w) {
  w.assert(w.animationState("unknown") === null, "strict null");
  w.assert(w.setAnimationParameter("actor","speed",5), "valid speed");
  for(const v of [false,NaN,Infinity,null,"6"]) {
    w.assert(!w.setAnimationParameter("actor","speed",v), "invalid speed");
  }
  w.assert(!w.setAnimationParameter("actor","missing",1), "unknown key");
  w.assert(!w.setAnimationParameter("unknown","speed",1), "unknown entity");
}
export function onFixedUpdate(w) {
  w.assert(w.animationState("other")==="rest", "isolated");
  w.assert(w.animationState("actor")===(w.tick===1?"rest":"race"), "tick boundary");
}
"#,
    )
    .unwrap();
    let mut sim =
        Simulation::from_scene_with_options(scene.clone(), temp.path(), true, None).unwrap();
    sim.step_ticks(3).unwrap();
    scene.scripts.clear();
    let pristine = Simulation::from_scene(scene, temp.path()).unwrap();
    let before = playback(&pristine);
    speed(&pristine, -0.0);
    assert!(!before.bit_eq(&playback(&pristine)));
}

#[test]
fn rapid_changes_have_bounded_pose_history() {
    let mut sim = sim();
    for tick in 0..300 {
        speed(&sim, if tick % 2 == 0 { 3. } else { 6. });
        sim.step_once().unwrap();
    }
    let anim = playback(&sim);
    let mut outgoing = anim.previous_state.as_deref();
    let mut count = 0;
    while let Some(pose) = outgoing {
        count += 1;
        assert!(pose.machine.is_none());
        outgoing = pose.previous_state.as_deref();
    }
    assert_eq!(count, 6);
    serde_json::to_string(&anim).unwrap();
}

#[test]
fn courier_replay_drives_all_five_clips_and_the_roll_clears_the_floor() {
    let path = dir();
    let replay = InputLog::from_file(path.join("replay.json")).unwrap();
    let mut sim =
        Simulation::from_scene_file_with_options(path.join("scene.toml"), true, Some(replay))
            .unwrap();
    let (_, mesh) = AssetCache::new()
        .load_gltf(&path.join("assets/courier.glb"))
        .unwrap();
    let mut seen = BTreeSet::new();
    let mut upside_down = false;
    for tick in 1..=240 {
        sim.step_once().unwrap();
        let anim = playback(&sim);
        let state = &anim.machine.as_ref().unwrap().state;
        seen.insert(state.clone());
        assert_eq!(anim.clip.as_ref(), Some(state));
        match tick {
            10 => assert_eq!(state, "walk"),
            38 => assert_eq!(state, "run"),
            60 => assert_eq!(state, "jump"),
            98 | 240 => assert_eq!(state, "idle"),
            99..=109 => {
                assert_eq!(state, "dodge");
                let (head, _, _) = mesh.evaluate_node_transform("head", Some(&anim)).unwrap();
                upside_down |= head.y < -0.25;
                let pose = mesh.evaluate(Some(&anim));
                let bottom = pose
                    .iter()
                    .flat_map(|s| &s.vertices)
                    .map(|v| v.position[1])
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    bottom.is_finite() && bottom >= -0.87,
                    "tick {tick} at {bottom}"
                );
            }
            _ => {}
        }
    }
    assert!(upside_down);
    assert_eq!(seen.len(), 5);
}

#[test]
fn gait_sync_preserves_fractional_phase_across_loops_of_different_lengths() {
    let source = ACTOR.replace("to = \"race\"", "to = \"race\", sync_phase = true");
    let mut sim = Simulation::from_scene(parse(&source).unwrap(), &dir()).unwrap();
    speed(&sim, 2.);
    sim.step_ticks(40).unwrap();
    let before = playback(&sim);
    let phase = before.time.rem_euclid(0.52) / 0.52;
    speed(&sim, 6.);
    sim.step_once().unwrap();
    let after = playback(&sim);
    assert_eq!(after.clip.as_deref(), Some("run"));
    assert!((after.time - (phase * 0.4 + 1. / 60.)).abs() < 1e-5);
    assert_eq!(after.previous_time, before.time);
    speed(&sim, 2.);
    sim.step_once().unwrap();
    assert!((playback(&sim).time - 1. / 60.).abs() < 1e-5);
}

#[test]
fn resetting_time_discards_the_previous_machine_clock_remainder() {
    let mut fresh = sim();
    let mut sim = sim();
    sim.step_ticks(45).unwrap();
    let state = playback(&sim);
    assert_ne!(state.machine.as_ref().unwrap().time_remainder, 0.);
    assert!(sim.core.borrow_mut().set_animation_control(
        "actor",
        AnimationControlSpec {
            reset_time: true,
            ..Default::default()
        }
    ));
    sim.step_once().unwrap();
    fresh.step_once().unwrap();
    assert!(playback(&sim).bit_eq(&playback(&fresh)));
}

#[test]
fn two_second_one_shots_exit_on_the_same_tick_on_node_and_skinned_rigs() {
    let source = r#"
[[entities]]
name = "courier"
render = { primitive = "mesh", mesh = "third-person-3d/assets/courier.glb" }
[entities.animation.machine]
initial = "start"
transitions = [{ from = "start", to = "end", on_finish = true, sync_phase = true }]
[entities.animation.machine.states]
start = { clip = "idle", looping = false }
end = { clip = "walk" }

[[entities]]
name = "arm"
render = { primitive = "mesh", mesh = "animated-3d/assets/robot_arm.gltf" }
[entities.animation.machine]
initial = "start"
transitions = [{ from = "start", to = "end", on_finish = true, sync_phase = true }]
[entities.animation.machine.states]
start = { clip = "wave", looping = false }
end = { clip = "salute" }
"#;
    for hz in [30, 60, 120, 240] {
        let mut scene = parse(source).unwrap();
        scene.scene.fixed_dt = 1. / hz as f32;
        let mut sim = Simulation::from_scene(scene, dir().parent().unwrap()).unwrap();
        sim.step_ticks(2 * hz).unwrap();
        for entity in &sim.core.borrow().entities {
            let anim = entity.animation.as_ref().unwrap();
            assert_eq!(anim.machine.as_ref().unwrap().state, "start");
        }
        sim.step_once().unwrap();
        for entity in &sim.core.borrow().entities {
            let anim = entity.animation.as_ref().unwrap();
            assert_eq!(
                anim.machine.as_ref().unwrap().state,
                "end",
                "{} at {hz} Hz",
                entity.name
            );
            assert_eq!(anim.time, sim.fixed_dt());
        }
    }
}

#[test]
fn synchronized_fades_follow_each_mesh_clock_and_bone_socket() {
    let rigs = [
        ("third-person-3d/assets/courier.glb", "walk", "run", "fistR"),
        (
            "animated-3d/assets/robot_arm.gltf",
            "wave",
            "salute",
            "ElbowJoint",
        ),
    ];
    let examples = dir().join("..");
    let mut source = String::new();
    for (i, (mesh, from, to, bone)) in rigs.iter().enumerate() {
        source.push_str(&format!(
            r#"
[[entities]]
name = "actor{i}"
render = {{ primitive = "mesh", mesh = "{mesh}" }}
[entities.animation.machine]
initial = "slow"
parameters = {{ fast = false }}
blend_duration = 0.1
transitions = [
  {{ to = "fast", sync_phase = true, when = {{ fast = true }} }},
  {{ to = "slow", sync_phase = true }},
]
[entities.animation.machine.states]
slow = {{ clip = "{from}" }}
fast = {{ clip = "{to}", speed = 1.5 }}

[[entities]]
name = "socket{i}"
parent = "actor{i}"
parent_bone = "{bone}"
"#
        ));
    }
    let mut sim = Simulation::from_scene(parse(&source).unwrap(), &examples).unwrap();
    // 0.75 s is past the first loop on the courier, but still mid-wave on the arm.
    sim.step_ticks(45).unwrap();
    for name in ["actor0", "actor1"] {
        assert!(
            sim.core
                .borrow_mut()
                .set_animation_parameter(name, "fast", Parameter::Flag(true))
        );
    }
    let mut cache = AssetCache::new();
    let meshes = rigs.map(|(mesh, ..)| cache.load_gltf(&examples.join(mesh)).unwrap().1);
    assert!(!meshes[0].supports_gpu_skinning());
    assert!(meshes[1].supports_gpu_skinning());
    for tick in 1..=7 {
        sim.step_once().unwrap();
        let core = sim.core.borrow();
        for (i, (_, from, to, bone)) in rigs.iter().enumerate() {
            let mesh = &meshes[i];
            let anim = core.entities[2 * i].animation.as_ref().unwrap();
            let period = mesh.animation_duration(from).unwrap();
            let phase = 0.75_f32.rem_euclid(period) / period;
            let expected_time =
                phase * mesh.animation_duration(to).unwrap() + tick as f32 * 1.5 / 60.;
            assert_eq!(anim.clip.as_deref(), Some(*to));
            assert!((anim.time - expected_time).abs() < 1e-6);
            assert_eq!(anim.previous_clip.as_deref(), (tick < 6).then_some(*from));
            let (position, _, _) = mesh.evaluate_node_transform(bone, Some(anim)).unwrap();
            assert!(
                core.entities[2 * i + 1]
                    .static_pos
                    .abs_diff_eq(position, 1e-5)
            );
        }
    }
}
