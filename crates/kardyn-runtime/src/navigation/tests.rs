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
