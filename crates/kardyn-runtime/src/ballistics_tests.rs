use super::*;

fn range() -> Simulation {
    let scene = Scene::from_toml_str(
        r#"
[scene]
name="range"
mode="3d"
gravity=[0,0,0]
[[entities]]
name="shooter"
body={body_type="kinematic"}
collider={shape="sphere",radius=0.5}
[[entities]]
name="trigger"
transform={position=[0,0,-1]}
body={body_type="static"}
collider={shape="box",half_extents=[1,1,0.1],is_sensor=true}
[[entities]]
name="target"
transform={position=[0,0,-5]}
body={body_type="dynamic",mass=2}
collider={shape="box",half_extents=[1,1,0.5]}
[[entities]]
name="crate"
tags=["wood"]
transform={position=[0,0,-3]}
body={body_type="dynamic",mass=2}
collider={shape="box",half_extents=[1,1,0.25]}
[[entities]]
name="wall"
tags=["wood","concrete"]
transform={position=[0,0,-9]}
body={body_type="static"}
collider={shape="box",half_extents=[1,1,2]}
"#,
    )
    .unwrap();
    Simulation::from_scene(scene, Path::new(".")).unwrap()
}

fn shot() -> RoundSpec {
    RoundSpec {
        origin: [0.25, 0., 0.],
        direction: [0., 0., -2.],
        max_distance: 12.,
        exclude: Some("shooter".into()),
        energy: 100.,
        momentum: 10.,
        resistance_by_tag: BTreeMap::from([("wood".into(), 72.), ("concrete".into(), 200.)]),
    }
}

#[test]
fn sorted_spans_exclude_shooter_skip_triggers_and_respect_range() {
    let sim = range();
    let spec = shot();
    let hits = |range| sim.raycast_all(spec.origin, spec.direction, range, Some("shooter"));
    let all = hits(12.);
    assert_eq!(all, hits(12.));
    assert_eq!(
        all.iter()
            .map(|h| h.entry.name.as_str())
            .collect::<Vec<_>>(),
        ["crate", "target", "wall"]
    );
    let near = &all[0].entry;
    let far = all[0].exit.as_ref().unwrap();
    assert!((near.distance - 2.75).abs() < 1e-5 && (far.distance - 3.25).abs() < 1e-5);
    assert!((near.point[2] + 2.75).abs() < 1e-5 && (far.point[2] + 3.25).abs() < 1e-5);
    assert!(near.normal[2] > 0.99 && far.normal[2] < -0.99);
    assert_eq!(hits(3.).len(), 1);
    assert!(hits(3.)[0].exit.is_none());
    assert!(hits(2.).is_empty() && hits(f32::NAN).is_empty());
    assert!(sim.raycast_all(spec.origin, [0.; 3], 12., None).is_empty());
    let inside = sim.raycast_all(spec.origin, spec.direction, 12., None);
    assert_eq!(inside[0].entry.name, "shooter");
    assert_eq!(inside[0].entry.distance, 0.);
    assert_eq!(
        sim.raycast(spec.origin, spec.direction, 12.).unwrap(),
        inside[0].entry
    );
}

#[test]
fn loss_and_point_impulses_are_repeatable_and_cover_stops_the_round() {
    let run = || {
        let mut sim = range();
        let impacts = sim.fire_round(shot());
        assert_eq!(impacts.len(), 2);
        assert!((impacts[0].energy_out - 64.).abs() < 1e-4);
        assert_eq!(impacts[1].energy_in, impacts[0].energy_out);
        assert!(impacts[0].span.exit.is_some() && impacts[1].span.exit.is_none());
        assert!((impacts[0].impulse - 2.).abs() < 1e-4);
        assert!((impacts[1].impulse - 8.).abs() < 1e-4);
        sim.step_ticks(1).unwrap();
        let snapshot = sim.snapshot();
        let body = |name| snapshot.entities.iter().find(|x| x.name == name).unwrap();
        assert!((body("crate").linear_velocity[2] + 1.).abs() < 0.001);
        assert!((body("target").linear_velocity[2] + 4.).abs() < 0.001);
        assert!(body("crate").angular_velocity[1] > 0.01);
        (impacts, body("crate").position, body("target").position)
    };
    assert_eq!(run(), run());
    let mut sim = range();
    let mut round = shot();
    round.resistance_by_tag.insert("wood".into(), 210.);
    let hits = sim.fire_round(round);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].energy_out, 0.);
    assert!(hits[0].span.exit.is_none());
    assert_eq!(sim.snapshot().entities[2].linear_velocity, [0.; 3]);
    let mut round = shot();
    round.origin = [0., 0., -6.];
    let hits = sim.fire_round(round);
    assert_eq!(hits[0].span.entry.name, "wall");
    assert_eq!(hits[0].energy_out, 0.);
    assert!(hits[0].span.exit.is_none());
}

#[test]
fn east_dock_cover_replays_distinguish_a_pass_through_from_a_stop() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/fps-3d");
    for (replay, cover, target, tick) in [
        ("crate", "case0", "unit1", 31),
        ("bunker", "bunker3", "unit2", 75),
    ] {
        let input = InputLog::from_file(dir.join(format!("replay-{replay}.json"))).unwrap();
        let scene = dir.join("scene.toml");
        let mut initial =
            Simulation::from_scene_file_with_options(&scene, false, Some(input.clone())).unwrap();
        initial.step_ticks(tick).unwrap();
        let camera = initial.camera();
        let direction = Vec3::from(camera.target) - Vec3::from(camera.position);
        let path = initial.raycast_all(camera.position, direction.to_array(), 65., Some("player"));
        assert_eq!(path[0].entry.name, cover);
        assert_eq!(
            path[1].entry.name, target,
            "shot must line up with a warden behind cover"
        );
        let (end, _, report) =
            Simulation::verify_determinism(&scene, 150, Some(input), true).unwrap();
        assert!(report.deterministic);
        let body = |name| end.entities.iter().find(|x| x.name == name).unwrap();
        assert!(
            end.logs
                .iter()
                .any(|line| line.contains(&format!("Impact {cover} at")))
        );
        if replay == "crate" {
            let distance =
                Vec3::from(body("case0").position).distance(Vec3::new(-2.49, 0.46, 3.08));
            assert!(distance > 0.2);
            assert!(end.logs.iter().any(|line| line.contains("Exit case0 at")));
            let damage: f32 = end
                .logs
                .iter()
                .find_map(|line| line.strip_prefix("Damage unit1 "))
                .unwrap()
                .parse()
                .unwrap();
            assert!(
                damage > 0.0 && damage < 1.0,
                "unobstructed leg damage is one"
            );
        } else {
            assert!(
                !end.logs
                    .iter()
                    .any(|line| line.contains("Damage ") || line.contains("Exit "))
            );
            assert!(
                Vec3::from(body("unit2").position).distance(Vec3::new(3.35, 0.94, -2.24)) < 0.01
            );
        }
    }
}
