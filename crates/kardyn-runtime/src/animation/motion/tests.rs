use super::*;
use std::fs;

// A one-second stride moves the scene root by (2, 1, 0). The half-second
// sprint travels the same distance, with a different footfall phase.
fn actor(desc: &str, script: &str) -> (tempfile::TempDir, Simulation) {
    let dir = tempfile::tempdir().unwrap();
    let floats: [f32; 19] = [
        0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 1., 0., 0., 0., 2., 1., 0., 0., 0.5,
    ];
    fs::write(
        dir.path().join("motion.bin"),
        floats
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    fs::write(dir.path().join("motion.gltf"), r#"{
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "nodes":[{"name":"Root","mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"uri":"motion.bin","byteLength":76}],
        "bufferViews":[
          {"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":8},
          {"buffer":0,"byteOffset":44,"byteLength":24},{"buffer":0,"byteOffset":68,"byteLength":8}
        ],
        "accessors":[
          {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
          {"bufferView":1,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]},
          {"bufferView":2,"componentType":5126,"count":2,"type":"VEC3"},
          {"bufferView":3,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[0.5]}
        ],
        "animations":[
          {"name":"stride","channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}],"samplers":[{"input":1,"output":2}]},
          {"name":"sprint","channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}],"samplers":[{"input":3,"output":2}]}
        ]
    }"#).unwrap();
    let path = dir.path().join("scene.toml");
    fs::write(
        &path,
        format!(
            r#"
[scene]
name = "locomotion"
mode = "3d"
fixed_dt = 0.125
[[scripts]]
path = "game.ts"
[[entities]]
name = "hero"
render = {{ primitive = "mesh", mesh = "motion.gltf" }}
{desc}
"#
        ),
    )
    .unwrap();
    fs::write(dir.path().join("game.ts"), script).unwrap();
    let sim = Simulation::from_scene_file_with_options(path, true, None).unwrap();
    (dir, sim)
}

#[test]
fn multiple_cycles_apply_scaled_motion_once_and_deliver_events_in_order() {
    let (dir, mut sim) = actor(
        r#"
transform = {scale = [2,1,1]}
animation = { clip = "stride", time = 0.75, speed = 20 }
"#,
        r#"
export function onInit(w) {
  if (!w.setAnimationMotion("hero", {root:{node:"Root"}, clips:{stride:{events:[
    {name:"end",time:1}, {name:"a",time:0.25}, {name:"b",time:0.25}
  ]}}})) throw Error("bind");
  for (const spec of [{root:{node:"unknown"}},{clips:{bad:{}}},{clips:{stride:{
    markers:[{name:"L",time:0.1},{name:"L",time:0.2}]
  }}},{clips:{stride:{events:[{name:"late",time:1.25}]}}}]) {
    if (w.setAnimationMotion("hero", spec)) throw Error("invalid spec");
  }
}
export function onFixedUpdate(w) {
  if (w.tick === 2) w.setAnimation("hero",{playing:false});
}
export function onAfterFixedUpdate(w) {
  const names = w.animationEvents("hero").map(e => e.clip === "stride" ? e.name : "wrong");
  const order = w.tick === 1 ? "end,a,b,end,a,b,end,a,b" : "";
  if (names.join(",") !== order || w.rootMotion("hero")[0] !== (w.tick === 1 ? 10 : 0)) throw Error("events");
  if (w.rootMotion("missing") !== null || w.animationEvents("missing").length) throw Error("missing");
}
"#,
    );
    sim.step_once().unwrap();
    let snap = sim.snapshot();
    let hero = &snap.entities[0];
    assert_eq!(hero.position, [10., 0., 0.]);
    let mut assets = AssetCache::new();
    let (_, mesh) = assets.load_gltf(&dir.path().join("motion.gltf")).unwrap();
    let (offset, _, _) = mesh
        .evaluate_node_transform("Root", hero.animation.as_ref())
        .unwrap();
    assert_eq!(offset, Vec3::new(0., 0.25, 0.));
    let mut altered = snap.clone();
    altered.entities[0]
        .animation
        .as_mut()
        .unwrap()
        .motion
        .as_mut()
        .unwrap()
        .events
        .pop();
    assert!(snap.first_bit_diff(&altered).is_some());
    sim.step_once().unwrap();
    assert_eq!(sim.snapshot().entities[0].position, hero.position);
    assert!(
        Simulation::verify_determinism(dir.path().join("scene.toml"), 4, None, true)
            .unwrap()
            .2
            .deterministic
    );
}

#[test]
fn sync_uses_matching_marker_interval_without_replaying_skipped_events() {
    let (_dir, mut sim) = actor(
        r#"
[entities.animation.machine]
initial = "walk"
parameters = { fast = false }
transitions = [{to = "run", when = { fast = true }, sync_phase = true, blend_duration = 0.25}]
[entities.animation.machine.states]
walk = { clip = "stride" }
run = { clip = "sprint" }
"#,
        r#"
export function onInit(w) {
  if (!w.setAnimationMotion("hero",{root:{node:"Root"}, clips:{
    stride:{markers:[{name:"L",time:0},{name:"R",time:0.5}]},
    sprint:{markers:[{name:"L",time:0.125},{name:"R",time:0.375}],events:[
      {name:"skip",time:0.125},{name:"land",time:0.375}
    ]}
  }})) throw Error("bind");
}
export function onFixedUpdate(w) { if (w.tick === 3) w.setAnimationParameter("hero","fast",true); }
"#,
    );
    sim.step_ticks(3).unwrap();
    let snap = sim.snapshot();
    let hero = &snap.entities[0];
    let anim = hero.animation.as_ref().unwrap();
    assert_eq!(anim.time, 0.375);
    assert_eq!(hero.position[0], 1.);
    let motion = anim.motion.as_ref().unwrap();
    assert_eq!(motion.events.len(), 1);
    assert_eq!(motion.events[0].cue.name, "land");
    assert_eq!(
        synced_time(&motion.spec, "stride", "sprint", 0.75, 1., 0.5),
        Some(0.)
    );
}

#[test]
fn non_looping_motion_clamps_at_end_and_freezes_after_final_event() {
    let (_dir, mut sim) = actor(
        r#"animation = { clip = "stride", looping = false, time = 0.875, speed = 2 }"#,
        r#"
export function onInit(w) {
  if (!w.setAnimationMotion("hero",{root:{node:"Root",vertical:true},
    clips:{stride:{events:[{name:"done",time:1}]}}})) throw Error("bind");
}
"#,
    );
    sim.step_once().unwrap();
    assert_eq!(sim.snapshot().entities[0].position, [0.25, 0.125, 0.]);
    assert_eq!(sim.animation_events("hero").len(), 1);
    sim.step_once().unwrap();
    assert!(sim.animation_events("hero").is_empty());
    assert_eq!(sim.root_motion("hero"), Some([0.; 3]));
    assert!(sim.set_animation_motion("hero", None));
    assert_eq!(sim.root_motion("hero"), None);
}

#[test]
fn kinematic_root_sweeps_against_static_wall() {
    let (_dir, mut sim) = actor(
        r#"
body = {body_type="kinematic"}
collider = {shape="sphere", radius=0.2}
animation = {clip="stride", speed=16}
[[entities]]
name="wall"
transform = {position=[1,0,0]}
body = {body_type="static"}
collider = {shape="box", half_extents=[0.1,3,3]}
"#,
        r#"
export function onInit(w) {
  if (!w.setAnimationMotion("hero",{root:{node:"Root"}})) throw Error("bind");
}
"#,
    );
    sim.step_once().unwrap();
    let x = sim.snapshot().entities[0].position[0];
    assert!((0.6..0.71).contains(&x), "wall at x=1, got {x}");
    assert_eq!(sim.root_motion("hero").unwrap()[0], x);
}

#[test]
fn event_only_tracks_do_not_move_the_actor_and_bound_extreme_playback() {
    let (_dir, mut sim) = actor(r#"animation = {clip="stride", speed=8000}"#, "");
    let spec = serde_json::from_value(serde_json::json!({"clips":{"stride":{
        "events":[{"name":"step","time":0.5}]
    }}}))
    .unwrap();
    assert!(sim.set_animation_motion("hero", Some(spec)));
    sim.step_once().unwrap();
    assert_eq!(sim.animation_events("hero").len(), MAX_CUES);
    assert_eq!(sim.root_motion("hero"), None);
    assert_eq!(sim.snapshot().entities[0].position, [0.; 3]);
}

#[test]
fn missing_or_reordered_marker_pairs_fall_back_during_interrupted_fades() {
    for markers in [
        r#"[{"name":"L","time":0.0625},{"name":"X","time":0.25}]"#,
        r#"[{"name":"L","time":0.0625},{"name":"X","time":0.125},{"name":"R","time":0.375}]"#,
    ] {
        let (_dir, mut sim) = actor(
            r#"
[entities.animation.machine]
initial="walk"
parameters={fast=false}
blend_duration=0.5
transitions=[{to="run",when={fast=true},sync_phase=true},{to="walk",sync_phase=true}]
[entities.animation.machine.states]
walk={clip="stride"}
run={clip="sprint"}
"#,
            "",
        );
        let spec = serde_json::from_value(serde_json::json!({"clips":{
            "stride":{"markers":[{"name":"L","time":0},{"name":"R","time":0.5}]},
            "sprint":{"markers":serde_json::from_str::<serde_json::Value>(markers).unwrap(),
                "events":[{"name":"skipped","time":0.0625},{"name":"land","time":0.25}]}
        }}))
        .unwrap();
        assert!(sim.set_animation_motion("hero", Some(spec)));
        sim.step_ticks(2).unwrap();
        assert!(sim.core.borrow_mut().set_animation_parameter(
            "hero",
            "fast",
            Parameter::Flag(true)
        ));
        sim.step_once().unwrap();
        let before = sim.snapshot().entities[0].animation.clone().unwrap();
        assert_eq!(before.time, 0.25); // normalized 0.25 * 0.5, then one fixed step
        assert_eq!(
            sim.animation_events("hero")
                .iter()
                .map(|e| e.cue.name.as_str())
                .collect::<Vec<_>>(),
            ["land"]
        );
        assert!(sim.core.borrow_mut().set_animation_parameter(
            "hero",
            "fast",
            Parameter::Flag(false)
        ));
        sim.step_once().unwrap();
        let after = sim.snapshot().entities[0].animation.clone().unwrap();
        let outgoing = after.previous_state.as_ref().unwrap();
        assert_eq!(outgoing.clip, before.clip);
        assert_eq!(outgoing.time, before.time);
        assert_eq!(outgoing.blend_elapsed, before.blend_elapsed);
        assert!(outgoing.previous_state.is_some());
        assert!(sim.animation_events("hero").is_empty());
    }
}

#[test]
fn exact_loop_end_emits_once_and_playback_reset_restarts_event_crossings() {
    let (_dir, mut sim) = actor(r#"animation={clip="stride",time=0.875}"#, "");
    let spec = serde_json::from_value(serde_json::json!({"clips":{"stride":{"events":[
        {"name":"early","time":0.125},{"name":"end","time":1}
    ]}}}))
    .unwrap();
    assert!(sim.set_animation_motion("hero", Some(spec)));
    for expected in ["end", "early"] {
        sim.step_once().unwrap();
        let events = sim.animation_events("hero");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cue.name, expected);
    }
    assert!(sim.core.borrow_mut().set_animation_control(
        "hero",
        AnimationControlSpec {
            reset_time: true,
            ..Default::default()
        }
    ));
    sim.step_once().unwrap();
    assert_eq!(
        sim.snapshot().entities[0].animation.as_ref().unwrap().time,
        0.125
    );
    assert_eq!(sim.animation_events("hero")[0].cue.name, "early");
    sim.step_ticks(7).unwrap();
    assert_eq!(sim.animation_events("hero")[0].cue.name, "end");
    sim.step_once().unwrap();
    assert_eq!(sim.animation_events("hero")[0].cue.name, "early");
}
