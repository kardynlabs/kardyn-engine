use kardyn_core::{Scene, WorldSnapshot};
use kardyn_runtime::Simulation;
use std::path::Path;

fn ridge() -> &'static str {
    include_str!("../../../docs/terrain.md")
        .split_once("```toml\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0
}

#[test]
fn heightfield_snapshot_preserves_world_style_and_detects_changes() {
    let scene = Scene::from_toml_str(ridge()).unwrap();
    let sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
    let snapshot = sim.snapshot();
    let mut copy: WorldSnapshot =
        serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
    assert!(snapshot.bit_eq(&copy));
    let style = copy.entities[0].terrain.as_mut().unwrap();
    assert_eq!(style.tile_size, Some([2.0, 2.0]));
    assert_eq!(style.heights[1].strength, 1.0);
    assert_eq!(style.slopes[0].strength, 0.0);
    style.slopes[0].strength = -0.0;
    assert!(snapshot.first_bit_diff(&copy).is_some());
}

#[test]
fn terrain_rejects_bad_band_limits_and_non_heightfields() {
    for (old, new) in [
        ("tile_size = [2, 2]", "tile_size = [2, 0]"),
        ("at = 3", "at = 0"),
        ("at = 50", "at = 91"),
        ("strength = 0", "strength = 1.1"),
        ("0.08", "-0.1"),
        ("primitive = \"heightfield\"", "primitive = \"box\""),
        ("tile_size", "tile_sze"),
    ] {
        assert!(
            Scene::from_toml_str(&ridge().replace(old, new)).is_err(),
            "accepted {new}"
        );
    }
}

#[test]
fn terrain_overlay_uses_transformed_collider_heights_and_edges() {
    let scene = Scene::from_toml_str(&ridge().replace(
        "name = \"hills\"",
        "name = \"hills\"\ntransform = { position = [5, 1, -1] }",
    ))
    .unwrap();
    let sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
    let lines = sim.collider_debug_lines();
    assert_eq!(lines.len(), 12);
    assert!(
        lines
            .iter()
            .any(|l| l.start == [3., 1., -3.] && l.end == [5., 1., -3.])
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.start == [5., 4., -1.] || l.end == [5., 4., -1.])
            .count(),
        4
    );
}

fn approx_vec3(actual: [f32; 3], expected: [f32; 3]) -> bool {
    (0..3).all(|i| (actual[i] - expected[i]).abs() < 1e-4)
}

#[test]
fn terrain_overlay_applies_transform_scale_and_matches_physics_heightfield() {
    let scene = Scene::from_toml_str(&ridge().replace(
        "name = \"hills\"",
        "name = \"hills\"\ntransform = { position = [5, 1, -1], rotation_deg = [0, 90, 0], scale = [2, 1.5, 3] }",
    ))
    .unwrap();
    let sim = Simulation::from_scene(scene, Path::new(".")).unwrap();

    // Confirm Jolt physics uses transform.scale on the heightfield collider:
    // peak (r=1, c=1) has local [0, 3, 0], scaled [0, 4.5, 0], world [5, 5.5, -1].
    let peak_hit = sim
        .raycast([5.0, 10.0, -1.0], [0.0, -1.0, 0.0], 20.0)
        .expect("raycast should hit scaled heightfield peak");
    assert!(
        approx_vec3(peak_hit.point, [5.0, 5.5, -1.0]),
        "unexpected peak hit: {:?}",
        peak_hit.point
    );

    // Midpoint along the scaled +X slope between (1,1)=[5,5.5,-1] and (2,1)=[11,1,-1]
    // sits at x=8 (outside the unscaled x in [3,7] bounds) with height (5.5 + 1.0)/2 = 3.25.
    let slope_hit = sim
        .raycast([8.0, 10.0, -1.0], [0.0, -1.0, 0.0], 20.0)
        .expect("raycast should hit stretched heightfield beyond unscaled extents");
    assert!(
        approx_vec3(slope_hit.point, [8.0, 3.25, -1.0]),
        "unexpected slope hit: {:?}",
        slope_hit.point
    );

    // Flat stretched outer cell at [10.5, _, -4.5] sits at y=1.0.
    let outer_hit = sim
        .raycast([10.5, 10.0, -4.5], [0.0, -1.0, 0.0], 20.0)
        .expect("raycast should hit scaled outer cell");
    assert!(
        approx_vec3(outer_hit.point, [10.5, 1.0, -4.5]),
        "unexpected outer hit: {:?}",
        outer_hit.point
    );

    let lines = sim.collider_debug_lines();
    assert_eq!(lines.len(), 12);
    // Edge from (r=0, c=0) to (r=0, c=1): [-2,0,-2]..[0,0,-2] scaled by [2,1.5,3] and rotated
    // +90 deg Y becomes [-6,0,4]..[-6,0,0], translated by [5,1,-1] to [-1,1,3]..[-1,1,-1].
    assert!(
        lines.iter().any(
            |l| approx_vec3(l.start, [-1.0, 1.0, 3.0]) && approx_vec3(l.end, [-1.0, 1.0, -1.0])
        ),
        "missing scaled/rotated boundary edge in {lines:?}"
    );
    // Peak at [5, 5.5, -1] has 4 incident edges including the ridge to (2,1) at [11, 1, -1].
    assert_eq!(
        lines
            .iter()
            .filter(
                |l| approx_vec3(l.start, [5.0, 5.5, -1.0]) || approx_vec3(l.end, [5.0, 5.5, -1.0])
            )
            .count(),
        4
    );
    assert!(
        lines.iter().any(|l| (approx_vec3(l.start, [5.0, 5.5, -1.0])
            && approx_vec3(l.end, [11.0, 1.0, -1.0]))
            || (approx_vec3(l.end, [5.0, 5.5, -1.0]) && approx_vec3(l.start, [11.0, 1.0, -1.0]))),
        "missing scaled ridge edge matching physics slope"
    );

    // Negative scale also matches Jolt's scaled mesh vertices.
    let neg_scene = Scene::from_toml_str(&ridge().replace(
        "name = \"hills\"",
        "name = \"hills\"\ntransform = { position = [2, 0, 0], scale = [-2, 1, 3] }",
    ))
    .unwrap();
    let neg_sim = Simulation::from_scene(neg_scene, Path::new(".")).unwrap();
    let neg_hit = neg_sim
        .raycast([-1.5, 10.0, 5.5], [0.0, -1.0, 0.0], 20.0)
        .expect("raycast should hit negatively scaled heightfield");
    assert!(
        approx_vec3(neg_hit.point, [-1.5, 0.0, 5.5]),
        "unexpected negative-scale hit: {:?}",
        neg_hit.point
    );
    let neg_lines = neg_sim.collider_debug_lines();
    assert_eq!(neg_lines.len(), 12);
    // (r=0, c=0) local [-2,0,-2] * [-2,1,3] + [2,0,0] = [6,0,-6]; (r=0, c=1) = [2,0,-6].
    assert!(
        neg_lines
            .iter()
            .any(|l| approx_vec3(l.start, [6.0, 0.0, -6.0]) && approx_vec3(l.end, [2.0, 0.0, -6.0])),
        "missing negatively scaled edge in {neg_lines:?}"
    );
}
