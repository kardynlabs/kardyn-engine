use super::*;
use kardyn_script::navigation::SurfaceSpec;

#[test]
fn grid_takes_the_only_open_corridor_and_rejects_blocked_goals() {
    let grid = |blocked| {
        Surface::build(
            SurfaceSpec::Grid {
                origin: [0.; 2],
                size: [5, 3],
                cell_size: 1.,
                blocked,
            },
            true,
        )
        .unwrap()
    };
    let start = Vec3::new(0.5, 0.5, 0.);
    let end = Vec3::new(4.5, 0.5, 0.);
    let map = grid(vec![[2, 0], [2, 1]]);
    let path = map.path(start, end, 0.4).unwrap();
    assert_eq!(path.len(), 8);
    assert_eq!(path[3], Vec3::new(2.5, 2.5, 0.));
    assert_eq!(path, map.path(start, end, 0.4).unwrap());
    assert!(map.path(start, end, 0.51).is_none());
    assert!(map.path(start, Vec3::new(2.5, 0.5, 0.), 0.1).is_none());
    assert!(
        grid(vec![[2, 0], [2, 1], [2, 2]])
            .path(start, end, 0.4)
            .is_none()
    );
}

#[test]
fn mesh_crosses_a_sloped_portal_but_cannot_jump_to_an_island() {
    let map = Surface::build(
        SurfaceSpec::Mesh {
            vertices: vec![
                [-2., 0., 0.],
                [0., 1., -0.25],
                [0., 1., 0.25],
                [2., 2., 0.],
                [3., 2., 0.],
                [4., 2., 0.],
                [4., 2., 1.],
            ],
            triangles: vec![[0, 1, 2], [2, 1, 3], [4, 5, 6]],
        },
        false,
    )
    .unwrap();
    let start = Vec3::new(-1., 1., 0.);
    let goal = Vec3::new(1., 1.5, 0.);
    let path = map.path(start, goal, 0.2).unwrap();
    assert_eq!(path, [Vec3::new(0., 1.5, 0.), Vec3::new(1., 2., 0.)]);
    assert!(map.path(start, goal, 0.26).is_none());
    assert!(map.path(start, Vec3::new(3.8, 2., 0.1), 0.1).is_none());
    assert!(map.path(start, Vec3::new(-5., 0., 0.), 0.1).is_none());
}

fn group(n: u32) -> Vec<Actor> {
    (0..n)
        .map(|i| {
            let pos = Vec3::new((i % 32) as f32 * 0.52, 0., (i / 32) as f32 * 0.52);
            Actor {
                id: EntityId::new(i, 0),
                pos,
                goal: pos + Vec3::Z * 5.,
                radius: 0.2,
                step: 0.04,
            }
        })
        .collect()
}

#[test]
fn steering_separates_neighbors_and_respects_speed() {
    let mut actors = group(2);
    actors[1].pos = Vec3::X * 0.35;
    actors[1].goal = actors[1].pos + Vec3::Z * 5.;
    let deltas = steer(&actors, false);
    assert!(deltas[0].x < 0. && deltas[1].x > 0.);
    assert!(deltas.iter().all(|d| d.length() <= 0.040001));
    assert_eq!(steer(&actors, false), deltas);
}

#[test]
#[ignore = "manual release timing"]
fn steering_cost() {
    for n in [32, 128, 512, 2048] {
        let actors = group(n);
        let mut samples = Vec::new();
        for _ in 0..7 {
            let start = Instant::now();
            for _ in 0..200 {
                std::hint::black_box(steer(&actors, false));
            }
            samples.push(start.elapsed().as_secs_f64() * 5000.);
        }
        samples.sort_by(f64::total_cmp);
        println!("{n} movers, median {:.2} us per steering tick", samples[3]);
    }
}

#[test]
fn relay_couriers_and_articulated_target_replay_together() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/relay-3d");
    let replay = InputLog::from_file(dir.join("replay.json")).unwrap();
    let play = || {
        let mut sim = Simulation::from_scene_file_with_options(
            dir.join("scene.toml"),
            true,
            Some(replay.clone()),
        )
        .unwrap();
        let mut paths = Vec::new();
        let mut positions = Vec::new();
        let mut chest_motion = 0.0_f32;
        let mut elbow_angle = 0.0_f32;
        let mut routed = [false; 3];
        for tick in 1..=600 {
            sim.step_once().unwrap();
            let core = sim.core.borrow();
            let state = |name: &str| {
                core.physics
                    .body_state(core.entities[core.name_to_idx[name]].id)
                    .unwrap()
            };
            for (i, name) in ["bot0", "bot1", "bot2"].iter().enumerate() {
                let pos = state(name).position;
                if pos.x.abs() < 1.58 {
                    assert!(pos.z.abs() > 1.30);
                    routed[i] = true;
                }
                if tick == 600 {
                    assert!(pos.distance(Vec3::new(4.7, 0.29, (i as f32 - 1.) * 1.28)) < 0.02);
                }
                positions.push(pos);
            }
            let chest = state("chest");
            let upper = state("upperL");
            let arm = state("armL");
            chest_motion = chest_motion.max(chest.position.z.abs());
            elbow_angle = elbow_angle.max(arm.rotation.angle_between(upper.rotation).abs());
            let a = upper.position + upper.rotation * Vec3::new(0., -0.20, 0.);
            let b = arm.position + arm.rotation * Vec3::new(0., 0.197, 0.);
            assert!(a.distance(b) < 0.04, "elbow detached");
            if core.clock.tick() == 300 {
                paths = core
                    .navigation
                    .movers
                    .values()
                    .map(|m| m.path.clone())
                    .collect();
            }
        }
        assert_eq!(routed, [true; 3]);
        assert_eq!(paths.len(), 3);
        assert!(
            chest_motion > 0.1 && elbow_angle > 0.05,
            "chest displacement {chest_motion}, joint rotation {elbow_angle}"
        );
        (paths, positions)
    };
    assert_eq!(play(), play());
}

#[test]
fn grid_destination_moves_a_box2d_body_and_reports_unreachable() {
    let scene = Scene::from_toml_str(
        r#"
[scene]
name="grid"
mode="2d"
gravity=[0,0,0]
[[entities]]
name="runner"
transform={position=[0.5,0.5,0]}
body={body_type="kinematic"}
collider={shape="circle",radius=0.22}
[[entities]]
name="pillar"
transform={position=[1.5,0.5,0]}
body={body_type="static"}
collider={shape="box",half_extents=[0.5,0.5,0.5]}
"#,
    )
    .unwrap();
    let mut sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
    let destination = |goal| Request::Destination {
        name: "runner".into(),
        goal,
        speed: 3.,
        radius: 0.22,
    };
    {
        let mut core = sim.core.borrow_mut();
        let surface = SurfaceSpec::Grid {
            origin: [0., 0.],
            size: [3, 2],
            cell_size: 1.,
            blocked: vec![[1, 0]],
        };
        assert!(matches!(
            core.navigate(Request::Configure { surface }),
            Reply::Success(true)
        ));
        assert!(matches!(
            core.navigate(destination([1.5, 0.5, 0.])),
            Reply::Success(false)
        ));
        assert!(matches!(
            core.navigate(Request::Status {
                name: "runner".into()
            }),
            Reply::Status("unreachable")
        ));
        assert!(matches!(
            core.navigate(destination([2.5, 0.5, 0.])),
            Reply::Success(true)
        ));
    }
    sim.step_ticks(120).unwrap();
    assert!(
        Vec3::from(sim.snapshot().entities[0].position).distance(Vec3::new(2.5, 0.5, 0.)) < 0.02
    );
    assert!(matches!(
        sim.core.borrow_mut().navigate(Request::Status {
            name: "runner".into()
        }),
        Reply::Status("arrived")
    ));
}

#[test]
fn simultaneous_couriers_avoid_the_reactor_and_each_other() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/relay-3d");
    let run = || {
        let mut sim = Simulation::from_scene_file(dir.join("scene.toml")).unwrap();
        let names = ["bot0", "bot1", "bot2"];
        for (i, name) in names.iter().enumerate() {
            let ok = sim.core.borrow_mut().navigate(Request::Destination {
                name: name.to_string(),
                goal: [4.7, 0., (i as f32 - 1.) * 1.28],
                speed: 3.5,
                radius: 0.245,
            });
            assert!(matches!(ok, Reply::Success(true)));
        }
        let mut trace = Vec::new();
        let mut closest = f32::MAX;
        for _ in 0..420 {
            sim.step_once().unwrap();
            let core = sim.core.borrow();
            let positions = names.map(|n| {
                core.physics
                    .body_state(core.entities[core.name_to_idx[n]].id)
                    .unwrap()
                    .position
            });
            for (i, p) in positions.iter().enumerate() {
                if p.x.abs() < 1.58 {
                    assert!(p.z.abs() > 1.30);
                }
                for other in &positions[..i] {
                    closest = closest.min(p.distance(*other));
                }
            }
            trace.push(positions);
        }
        assert!(
            (0.48..0.735).contains(&closest),
            "minimum distance {closest}"
        );
        for mover in sim.core.borrow().navigation.movers.values() {
            assert_eq!(mover.status, "arrived", "last tick {:?}", trace.last());
        }
        trace
    };
    assert_eq!(run(), run());
}

#[test]
fn reject_invalid_articulated_joint_settings_before_loading_jolt() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/relay-3d/scene.toml");
    let mut scene = Scene::from_file(path).unwrap();
    let joint = scene.joints[0].clone();
    scene.joints[0].swing_deg = Some([15., 45.]);
    assert!(scene.validate().is_err());
    scene.joints[0] = joint.clone();
    scene.joints[0].limits_deg = Some([-45., 45.]);
    assert!(scene.validate().is_err());
    scene.joints[0] = joint;
    scene.joints[1].limits_deg = Some([-250., 45.]);
    assert!(scene.validate().is_err());
    scene.joints[1].limits_deg = Some([-20., 45.]);
    assert!(scene.validate().is_ok());
}
