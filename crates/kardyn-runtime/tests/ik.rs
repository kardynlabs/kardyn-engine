use kardyn_core::{Quat, Vec3, WorldSnapshot};
use kardyn_runtime::Simulation;
use std::{fs, path::Path};

const SCENE: &str = r#"
[scene]
name="ankle"
mode="3d"
gravity=[0,0,0]
[[scripts]]
path="script.ts"
[[entities]]
name="actor"
transform={position=[0,0.9,0],rotation_deg=[0,90,0]}
body={body_type="kinematic"}
collider={shape="capsule",radius=0.2,half_height=0.45,layer=1}
render={primitive="mesh",mesh="courier.glb",size=[1.1,1.1,1.1]}
animation={clip="idle",playing=false}
[[entities]]
name="shoe"
parent="actor"
parent_bone="ankleR"
[[entities]]
name="slope"
body={body_type="static"}
collider={shape="heightfield",rows=2,cols=2,heights=[0.1,0.5,0.1,0.5],scale=[2,1,2],layer=1}
[[entities]]
name="trigger"
transform={position=[0,0.55,0]}
body={body_type="static"}
collider={shape="box",half_extents=[1,0.01,1],layer=1,is_sensor=true}
[[entities]]
name="ignored"
transform={position=[0,0.45,0]}
body={body_type="static"}
collider={shape="box",half_extents=[1,0.01,1],layer=2}
"#;

fn simulation(script: &str) -> (tempfile::TempDir, Simulation) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/third-person-3d/assets/courier.glb"),
        root.join("courier.glb"),
    )
    .unwrap();
    fs::write(root.join("scene.toml"), SCENE).unwrap();
    fs::write(root.join("script.ts"), script).unwrap();
    let sim =
        Simulation::from_scene_file_with_options(root.join("scene.toml"), true, None).unwrap();
    (dir, sim)
}

fn shoe(snapshot: &WorldSnapshot) -> (Vec3, Vec3) {
    let foot = snapshot.entities.iter().find(|e| e.name == "shoe").unwrap();
    (
        foot.position.into(),
        Quat::from_array(foot.rotation) * Vec3::Y,
    )
}

#[test]
fn foot_follows_heightfield_normal_and_releases_on_a_miss() {
    let script = r#"
export function onInit(w) {
  w.assert(w.setIK("actor", [{root:"hipR",mid:"kneeR",tip:"ankleR",pole:[0.12,-0.3,-1],
      ground:{above:0.7,below:0.5,offset:0.05,layers:1}}]), "foot");
}
"#;
    let (_dir, mut sim) = simulation(script);
    let before = shoe(&sim.snapshot()).0;
    sim.step_once().unwrap();
    let snap = sim.snapshot();
    let (pos, up) = shoe(&snap);
    let surface = Vec3::new(-0.2, 1., 0.).normalize();
    assert!(up.distance(surface) < 1e-4, "{up:?}");
    let sole = pos - 0.05 * surface;
    assert!((sole.y - (0.3 + 0.2 * sole.x)).abs() < 1e-4, "{sole:?}");
    assert!((sole.x - before.x).abs() < 1e-4 && (sole.z - before.z).abs() < 1e-4);
    sim.step_ticks(10).unwrap();
    assert_eq!(shoe(&sim.snapshot()), (pos, up));
    let (_dir, mut other) = simulation(script);
    other.step_ticks(11).unwrap();
    assert_eq!(sim.snapshot().first_bit_diff(&other.snapshot()), None);
    sim.set_position("actor", [5., 0.9, 0.]).unwrap();
    sim.step_once().unwrap();
    let after = sim.snapshot();
    assert!(shoe(&after).0.distance(before + 5. * Vec3::X) < 1e-4);
    let actor = after.entities.iter().find(|e| e.name == "actor").unwrap();
    assert!(actor.animation.as_ref().unwrap().ik[0].contact.is_none());
}

#[test]
fn direct_targets_are_atomic_and_clearable() {
    let (_dir, mut sim) = simulation(
        r#"
export function onInit(w) {
  const leg={root:"hipR",mid:"kneeR",tip:"ankleR",pole:[0.12,-0.3,-1],target:[0.12,-0.5,0.1]};
  w.assert(w.setIK("actor",[leg]),"leg");
  for (const invalid of [{tip:"bootR"},{mid:"missing"},{ground:{above:1,below:1}},
          {weight:1.1},{pole:[0,0,NaN]},{target:null}]) {
    w.assert(!w.setIK("actor",[{...leg,...invalid}]), "reject invalid");
  }
  w.assert(!w.setIK("actor",[leg,leg]),"overlap");
  w.assert(!w.setIK("shoe",[leg]),"no mesh");
}
export function onFixedUpdate(w) {
  if(w.tick===2) w.assert(w.setIK("actor",[]),"clear");
}
"#,
    );
    sim.step_once().unwrap();
    let snapshot = sim.snapshot();
    let (position, _) = shoe(&snapshot);
    assert!(
        position.distance(Vec3::new(0.11, 0.35, -0.132)) < 1e-4,
        "{position:?}"
    );
    let mut other = snapshot.clone();
    let actor = other
        .entities
        .iter_mut()
        .find(|e| e.name == "actor")
        .unwrap();
    actor.animation.as_mut().unwrap().ik[0].chain.weight = 0.5;
    assert!(snapshot.first_bit_diff(&other).is_some());
    sim.step_once().unwrap();
    assert!(shoe(&sim.snapshot()).0.distance(position) > 0.1);
}

#[test]
fn rust_ik_tracks_a_socket_through_machine_transitions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let log = kardyn_core::InputLog::from_file(root.join("replay.json")).unwrap();
    let mut sim =
        Simulation::from_scene_file_with_options(root.join("scene.toml"), true, Some(log)).unwrap();
    let target = [0.30, 0.2, -0.2];
    let arm = kardyn_core::ik::Chain {
        root: "shoulderR".into(),
        mid: "elbowR".into(),
        tip: "fistR".into(),
        target: Some(target),
        pole: [0.65, -0.1, 0.],
        weight: 1.,
        ground: None,
    };
    assert!(sim.set_ik("courier", vec![arm]));
    let mut states = std::collections::BTreeSet::new();
    for _ in 0..50 {
        sim.step_once().unwrap();
        let snap = sim.snapshot();
        let courier = snap.entities.iter().find(|e| e.name == "courier").unwrap();
        let gauntlet = snap.entities.iter().find(|e| e.name == "gauntlet").unwrap();
        let anim = courier.animation.as_ref().unwrap();
        states.insert(anim.clip.clone().unwrap());
        assert_eq!(anim.ik.len(), 1);
        assert!(
            anim.previous_state
                .as_ref()
                .is_none_or(|old| old.ik.is_empty())
        );
        let goal =
            Vec3::from(courier.position) + Quat::from_array(courier.rotation) * Vec3::from(target);
        assert!(
            goal.distance(gauntlet.position.into()) < 1e-4,
            "tick {} {:?} {goal:?} {:?}",
            snap.tick,
            anim.clip,
            gauntlet.position
        );
    }
    assert!(states.contains("walk") && states.contains("run") && states.contains("jump"));
}
