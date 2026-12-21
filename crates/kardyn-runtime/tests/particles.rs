use kardyn_core::{Scene, Vec3};
use kardyn_runtime::Simulation;

const SCENE: &str = r#"
[scene]
name = "particles"
mode = "3d"
seed = 17
fixed_dt = 0.125
gravity = [0, -4, 0]

[[entities]]
name = "torch"
"#;

fn scripted(scene: &str, script: &str) -> Simulation {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("test.ts"), script).unwrap();
    let scene = Scene::from_toml_str(&format!("{scene}\n[[scripts]]\npath = \"test.ts\"")).unwrap();
    Simulation::from_scene(scene, tmp.path()).unwrap()
}

#[test]
fn local_cone_rotates_but_wind_is_world_space_and_curves_survive_removal() {
    let scene = format!(
        r#"{SCENE}
[entities.transform]
rotation_deg = [0, 0, 90]
[entities.emitter]
rate = 8
velocity = [0, 2, 0]
spread = 0
gravity_scale = 0.5
lifetime = 1
size_start = 0
size_end = 0
color_start = [1,0,0,1]
color_end = [0,0,0,0]
[entities.emitter.profile]
cone_deg = 0
wind = [4, 0, 0]
drag = 2
size_curve = [{{at = 0.25, value = 2}}]
color_curve = [{{at = 0.25, value = [0,0,1,0.5]}}]
"#
    );
    let parsed = Scene::from_toml_str(&scene).unwrap();
    let encoded = serde_json::to_string(&parsed).unwrap();
    let decoded: Scene = serde_json::from_str(&encoded).unwrap();
    assert_eq!(parsed.entities[0].emitter, decoded.entities[0].emitter);
    for invalid in [
        "cone_deg = 181",
        "cone_deg = -1",
        "drag = -1",
        "wind = [0, inf, 0]",
        "size_curve = [{at = 0.1, value = -1}]",
    ] {
        let field = invalid.split_once(" = ").unwrap().0;
        let line = scene.lines().find(|line| line.starts_with(field)).unwrap();
        assert!(
            Scene::from_toml_str(&scene.replace(line, invalid)).is_err(),
            "{invalid}"
        );
    }
    let mut sim = scripted(
        &scene,
        r#"
export function onFixedUpdate(w) {
    if (w.tick === 2 && !w.setEmitter("torch", null)) throw Error("remove");
}"#,
    );
    sim.step_ticks(2).unwrap();
    let snap = sim.snapshot();
    assert_eq!(snap.particles.len(), 1);
    let p = &snap.particles[0];
    let expected = Vec3::new(-1.5, -0.25, 0.0) * (-0.25_f32).exp() * 0.125;
    assert!(Vec3::from_array(p.position).distance(expected) < 1e-6);
    assert_eq!(p.size, 1.0);
    assert_eq!(p.color, [0.5, 0.0, 0.5, 0.75]);
    sim.step_once().unwrap();
    let snap = sim.snapshot();
    assert_eq!(snap.particles[0].size, 2.0);
    assert_eq!(snap.particles[0].color, [0., 0., 1., 0.5]);
    sim.step_ticks(6).unwrap();
    assert!(sim.snapshot().particles.is_empty());
}

#[test]
fn rejected_profiles_change_neither_emitter_nor_random_sequence() {
    for mode in ["2d", "3d"] {
        let scene = SCENE.replace("3d", mode);
        let run = |reject: bool| {
            let script = r#"
export function onInit(w) {
    const valid = {coneDeg: 25, wind: [1,0,0], drag: 1, sizeCurve: [{at: 0.25, value: 2}]};
    if (!w.setEmitter("torch", {rate: 8, profile: valid})) throw Error("set");
    if (REJECT) {
        for (const profile of [
            {coneDeg: NaN}, {coneDeg: 190}, {drag: -1}, {wind: [1,2]},
            {colorCurve: [{at: 0.4, value: [1, 0, 0, 1]}, {at: 0.2, value: [1, 1, 0, 1]}]},
            {sizeCurve: [{at: 0, value: 0}]}, {typo: 1}
        ]) {
            if (w.spawnParticles({velocity: [0, 1, 0], profile})) throw Error("burst accepted");
            if (w.setEmitter("torch", {rate: 80, profile})) throw Error("emitter accepted");
        }
        if (w.spawnParticles({profile: {coneDeg: 10}})) throw Error("missing axis");
    }
    if (!w.spawnParticles({velocity: [0, 2, 0], spread: 0.5, count: 32,
            gravityScale: 0, lifetime: 2, profile: valid})) throw Error("burst");
}"#
            .replace("REJECT", &reject.to_string());
            let mut sim = scripted(&scene, &script);
            sim.step_once().unwrap();
            sim.snapshot()
        };
        let snap = run(true);
        assert!(snap.bit_eq(&run(false)));
        assert_eq!(snap.particles.len(), 33);
        let mut has_depth = false;
        for p in &snap.particles[..32] {
            // Undo drag and wind to recover each cone sample.
            let v = Vec3::from_array(p.position) * 8.0 * 0.125_f32.exp() - Vec3::X * 0.125;
            assert!((1.5..=2.5).contains(&v.length()));
            assert!(v.normalize().y >= 25_f32.to_radians().cos() - 1e-5);
            assert!(p.size > 0.3);
            has_depth |= v.z != 0.0;
        }
        assert_eq!(has_depth, mode == "3d");
    }
}

#[test]
fn empty_profiles_leave_legacy_particles_bit_identical() {
    for mode in ["2d", "3d"] {
        let run = |profile: &str| {
            let script = r#"
export function onInit(w) {
    w.setEmitter("torch", {rate: 16, PROFILE});
    w.spawnParticles({count: 12, lifetime: 4, PROFILE});
}"#
            .replace("PROFILE", profile);
            let mut sim = scripted(&SCENE.replace("3d", mode), &script);
            sim.step_ticks(5).unwrap();
            sim.snapshot()
        };
        let snap = run("");
        assert_eq!(snap.particles.len(), 22);
        assert!(snap.bit_eq(&run("profile: {}")));
    }
}
