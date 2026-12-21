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
