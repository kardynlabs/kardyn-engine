use kardyn_runtime::Simulation;
use std::fs;
const SCENE: &str = r#"
[scene]
name = "impact"
mode = "3d"
gravity = [0,0,0]
fixed_dt = 0.016666668
[[scripts]]
path = "impact.ts"

[[entities]]
name = "wall"
transform = { position = [0.88,0,0] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [0.05,1,1] }

[[entities]]
name = "actor"
body = { body_type = "dynamic", linear_velocity = [108,0,0], ccd = true, restitution = 0.0 }
collider = { shape = "box", half_extents = [0.1,0.1,0.1] }
"#;

fn simulation(scene: &str, script: &str) -> Simulation {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("scene.toml");
    fs::write(&path, scene).unwrap();
    fs::write(tmp.path().join("impact.ts"), script).unwrap();
    Simulation::from_scene_file(&path).unwrap()
}

#[test]
fn ccd_stops_between_endpoints_and_reacts_on_the_contact_tick() {
    for mode in ["2d", "3d"] {
        for hz in [30, 60, 120] {
            // A discrete update would place the entire box beyond the thin barrier.
            let scene = SCENE
                .replace("3d", mode)
                .replace("0.016666668", &format!("{:.9}", 1. / hz as f64))
                .replace("108,", &format!("{},", 1.8 * hz as f64));
            let run = || {
                let mut sim = simulation(
                    &scene,
                    r#"
export function onInit(w) {
    if (!w.impacts.watch("actor", {minSpeed: 10, recoveryTicks: 3})) throw Error("watch");
}
export function onAfterFixedUpdate(w) {
    const hit = w.impacts.get("actor");
    if (hit && hit.remainingTicks === 3) w.state.set("hit", hit.tick);
}
"#,
                );
                for _ in 0..3 {
                    sim.step_once().unwrap();
                    let s = sim.snapshot();
                    assert!(s.entities[1].position[0] < 0.8, "{mode} {hz} tunneled");
                    if let Some(hit) = sim.impact("actor") {
                        assert_eq!(hit.tick, s.tick);
                        assert_eq!(s.state["hit"], s.tick.to_string());
                        assert_eq!(hit.other, "wall");
                        assert!(hit.normal[0] < -0.99);
                        assert!((hit.speed - 1.8 * hz as f32).abs() < 0.01);
                        sim.step_ticks(2).unwrap();
                        assert_eq!(sim.impact("actor").unwrap().remaining_ticks, 1);
                        sim.step_once().unwrap();
                        assert!(sim.impact("actor").is_none());
                        return s;
                    }
                }
                panic!("no contact in {mode} at {hz}");
            };
            assert_eq!(run().first_bit_diff(&run()), None);
        }
    }
}

#[test]
fn watch_validation_pause_and_removal_preserve_lifetimes() {
    let mut sim = simulation(
        SCENE,
        r#"
export function onInit(w) {
    const spec = {minSpeed: 5, recoveryTicks: 4};
    if (!w.impacts.watch("actor", spec)) throw Error("watch");
    for (const bad of [{minSpeed:0}, {minSpeed:Infinity}, {parameter:"missing"}, {recoveryTicks:0}, {recoveryTicks:65536}, {unexpected:true}]) {
        if (w.impacts.watch("actor", {...spec,...bad})) throw Error("invalid watch");
    }
    if (w.impacts.watch("absent",spec)) throw Error("unknown body");
}
export function onFixedUpdate(w) {
    if (w.tick === 2) w.ui.setMenu({pause:true,width:100,height:80,root:{kind:"button",id:"go",text:"Go"}});
    if (w.tick === 6) w.ui.setMenu(null);
}
"#,
    );
    sim.step_once().unwrap();
    let first = sim.snapshot();
    assert_eq!(sim.impact("actor").unwrap().remaining_ticks, 4);
    assert!(
        sim.collider_debug_lines()
            .iter()
            .any(|line| line.color == [1., 0.10, 0.08, 1.])
    );
    sim.step_ticks(4).unwrap();
    assert_eq!(sim.impact("actor").unwrap().remaining_ticks, 4);
    sim.step_once().unwrap();
    assert_eq!(sim.impact("actor").unwrap().remaining_ticks, 3);
    let mut changed = first.clone();
    changed
        .impacts
        .get_mut("actor")
        .unwrap()
        .current
        .as_mut()
        .unwrap()
        .speed += 1.;
    assert_eq!(first.first_bit_diff(&changed).unwrap().field, "impacts");
    assert!(sim.despawn_entity("actor"));
    assert!(sim.impact("actor").is_none());
    assert!(sim.snapshot().impacts.is_empty());
}

#[test]
fn below_threshold_and_sensor_contacts_do_not_trigger() {
    for mode in ["2d", "3d"] {
        let scene = SCENE.replace("3d", mode);
        let script = r#"export function onInit(w) {
            if (!w.impacts.watch("actor", { minSpeed: 110, recoveryTicks: 5 })) throw Error("watch");
        }"#;
        let mut sim = simulation(&scene, script);
        sim.step_ticks(3).unwrap();
        assert!(sim.total_collisions() > 0);
        assert!(sim.impact("actor").is_none());
        assert!(sim.stop_impacts("actor"));
        assert!(!sim.stop_impacts("actor"));
        let sensor = scene
            .replace("0.05,1,1]", "0.4,1,1], is_sensor=true")
            .replace("108,", "18,");
        let mut sim = simulation(&sensor, &script.replace("110", "1"));
        sim.step_ticks(4).unwrap();
        assert!(sim.total_collisions() > 0);
        assert!(sim.impact("actor").is_none());
    }
}

#[test]
fn simultaneous_corner_hits_choose_fastest_then_name_and_restart_recovery() {
    for mode in ["2d", "3d"] {
        for reverse in [false, true] {
            for y_speed in [6_f32, 12., 18.] {
                let walls = [
                    r#"
[[entities]]
name="z_wall"
transform={position=[0.14,0,0]}
body={body_type="static"}
collider={shape="box",half_extents=[0.05,2,2]}
"#,
                    r#"
[[entities]]
name="a_wall"
transform={position=[0,0.14,0]}
body={body_type="static"}
collider={shape="box",half_extents=[2,0.05,2]}
"#,
                ];
                let scene = format!(
                    r#"
[scene]
name="corner"
mode="{mode}"
gravity=[0,0,0]
[[scripts]]
path="impact.ts"
[[entities]]
name="actor"
body={{body_type="dynamic",linear_velocity=[12,{y_speed},0],fixed_rotation=true}}
collider={{shape="box",half_extents=[0.1,0.1,0.1]}}
{}{}
"#,
                    walls[usize::from(reverse)],
                    walls[usize::from(!reverse)]
                );
                let mut separating = simulation(
                    &scene.replace(
                        &format!("linear_velocity=[12,{y_speed},0]"),
                        "linear_velocity=[-0.1,-0.1,0]",
                    ),
                    r#"export function onInit(w) {
                        if (!w.impacts.watch("actor",{minSpeed:0.01,recoveryTicks:4})) throw Error("watch");
                    }"#,
                );
                separating.step_once().unwrap();
                assert!(
                    !separating.snapshot().collisions.is_empty(),
                    "separating contact in {mode}"
                );
                assert!(separating.impact("actor").is_none());
                let mut sim = simulation(
                    &scene,
                    r#"
export function onInit(w) {
    if (!w.impacts.watch("actor",{minSpeed:1,recoveryTicks:4})) throw Error("watch");
}
"#,
                );
                sim.step_once().unwrap();
                let contacts = sim.snapshot().collisions;
                for wall in ["a_wall", "z_wall"] {
                    assert!(
                        contacts
                            .iter()
                            .any(|c| c.name_a == wall || c.name_b == wall),
                        "missing {wall} contact in {mode}: {contacts:?}"
                    );
                }
                let hit = sim.impact("actor").unwrap();
                assert_eq!(
                    hit.other,
                    if y_speed < 12. { "z_wall" } else { "a_wall" },
                    "{mode} reversed={reverse} speed={y_speed}"
                );
                assert!((hit.speed - y_speed.max(12.)).abs() < 1e-4);
                assert_eq!(hit.remaining_ticks, 4);
                // Moving away ages the reaction before the next distinct impact.
                sim.set_velocity("actor", [-1., -1., 0.]).unwrap();
                sim.step_once().unwrap();
                assert_eq!(sim.impact("actor").unwrap().tick, hit.tick);
                assert_eq!(sim.impact("actor").unwrap().remaining_ticks, 3);
                // A later hit restarts recovery even when it is slower than the old hit.
                sim.set_position("actor", [0., 0., 0.]).unwrap();
                sim.set_velocity("actor", [12., 12., 0.]).unwrap();
                sim.step_once().unwrap();
                let restarted = sim.impact("actor").unwrap();
                assert_eq!(restarted.tick, 3);
                assert_eq!(restarted.remaining_ticks, 4);
                assert!((restarted.speed - 12.).abs() < 1e-4);
                sim.set_velocity("actor", [-1., -1., 0.]).unwrap();
                sim.step_ticks(4).unwrap();
                assert!(sim.impact("actor").is_none());
            }
        }
    }
}
