use kardyn_core::{Scene, TransformDesc, WorldSnapshot};
use kardyn_runtime::Simulation;
use std::path::Path;

fn ridge_from_guide(guide: &str) -> String {
    // Normalize both the Markdown fences and the multiline TOML that tests edit.
    guide
        .replace("\r\n", "\n")
        .split_once("```toml\n")
        .expect("terrain guide must include a TOML example")
        .1
        .split_once("\n```")
        .expect("terrain TOML example must have a closing fence")
        .0
        .to_owned()
}

fn ridge() -> String {
    ridge_from_guide(include_str!("../../../docs/terrain.md"))
}

#[test]
fn terrain_example_normalizes_windows_line_endings() {
    let guide = "```toml\r\n[[entities]]\r\nname = \"hills\"\r\n```\r\n";
    assert_eq!(ridge_from_guide(guide), "[[entities]]\nname = \"hills\"");
}

#[test]
fn heightfield_snapshot_preserves_world_style_and_detects_changes() {
    let scene = Scene::from_toml_str(&ridge()).unwrap();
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

#[test]
fn terrain_overlay_keeps_baked_collider_scale_after_preview_transform() {
    let scene = Scene::from_toml_str(&ridge().replace(
        "name = \"hills\"",
        "name = \"hills\"\ntransform = { position = [5, 1, -1], rotation_deg = [0, 90, 0], scale = [2, 1.5, 3] }",
    ))
    .unwrap();
    let mut sim = Simulation::from_scene(scene, Path::new(".")).unwrap();

    // Update position, rotation and scale via preview_transform.
    // Jolt moves and rotates the static body, while its baked heightfield mesh stays at [2, 1.5, 3].
    sim.preview_transform(
        "hills",
        &TransformDesc {
            position: [7.0, 2.0, 1.0],
            rotation_deg: [0.0, 0.0, 0.0],
            scale: [4.0, 3.0, 6.0],
        },
    )
    .unwrap();

    // Visual preview semantics stay intact: snapshot reports the new visual transform.
    let snap = sim.snapshot();
    assert!(approx_vec3(snap.entities[0].position, [7.0, 2.0, 1.0]));
    assert!(approx_vec3(snap.entities[0].scale, [4.0, 3.0, 6.0]));

    // Confirm Jolt physics moved/rotated the body but kept the initial baked scale [2, 1.5, 3]:
    // peak local [0, 3, 0] * [2, 1.5, 3] + [7, 2, 1] = [7, 6.5, 1] (not y = 11.0).
    let peak_hit = sim
        .raycast([7.0, 20.0, 1.0], [0.0, -1.0, 0.0], 30.0)
        .expect("raycast should hit moved heightfield peak");
    assert!(
        approx_vec3(peak_hit.point, [7.0, 6.5, 1.0]),
        "unexpected peak hit after preview_transform: {:?}",
        peak_hit.point
    );

    // Midpoint on unrotated +X slope between (1,1)=[7,6.5,1] and (1,2)=[11,2,1] sits at [9, 4.25, 1].
    let slope_hit = sim
        .raycast([9.0, 20.0, 1.0], [0.0, -1.0, 0.0], 30.0)
        .expect("raycast should hit baked +X slope");
    assert!(
        approx_vec3(slope_hit.point, [9.0, 4.25, 1.0]),
        "unexpected slope hit after preview_transform: {:?}",
        slope_hit.point
    );

    // x = 13 is inside the visual scale [4, 3, 6] (reaches x = 15) but outside Jolt's baked x <= 11.
    assert!(
        sim.raycast([13.0, 20.0, 1.0], [0.0, -1.0, 0.0], 30.0)
            .is_none(),
        "Jolt collider should not extend past baked scale"
    );

    // Debug overlay must match Jolt's actual collider (moved/rotated, baked scale [2, 1.5, 3]).
    let lines = sim.collider_debug_lines();
    assert_eq!(lines.len(), 12);
    assert_eq!(
        lines
            .iter()
            .filter(
                |l| approx_vec3(l.start, [7.0, 6.5, 1.0]) || approx_vec3(l.end, [7.0, 6.5, 1.0])
            )
            .count(),
        4,
        "overlay peak did not match Jolt peak [7, 6.5, 1]: {lines:?}"
    );
    // (r=0, c=0) to (r=0, c=1): [-2,0,-2]..[0,0,-2] * [2,1.5,3] + [7,2,1] = [3,2,-5]..[7,2,-5].
    assert!(
        lines.iter().any(
            |l| approx_vec3(l.start, [3.0, 2.0, -5.0]) && approx_vec3(l.end, [7.0, 2.0, -5.0])
        ),
        "overlay boundary did not match baked Jolt scale: {lines:?}"
    );
    assert!(
        lines.iter().all(|l| l.start[0] <= 11.001
            && l.end[0] <= 11.001
            && l.start[1] <= 6.501
            && l.end[1] <= 6.501),
        "overlay exceeded baked Jolt extents: {lines:?}"
    );

    // Negative load-time scale is also preserved in the overlay after preview_transform sets positive scale.
    let neg_scene = Scene::from_toml_str(&ridge().replace(
        "name = \"hills\"",
        "name = \"hills\"\ntransform = { position = [2, 0, 0], scale = [-2, 1, 3] }",
    ))
    .unwrap();
    let mut neg_sim = Simulation::from_scene(neg_scene, Path::new(".")).unwrap();
    neg_sim
        .preview_transform(
            "hills",
            &TransformDesc {
                position: [2.0, 0.0, 0.0],
                rotation_deg: [0.0, 0.0, 0.0],
                scale: [4.0, 2.0, 1.0],
            },
        )
        .unwrap();
    assert!(approx_vec3(
        neg_sim.snapshot().entities[0].scale,
        [4.0, 2.0, 1.0]
    ));
    let neg_hit = neg_sim
        .raycast([-1.5, 10.0, 5.5], [0.0, -1.0, 0.0], 20.0)
        .expect("raycast should still hit negatively scaled heightfield after preview_transform");
    assert!(approx_vec3(neg_hit.point, [-1.5, 0.0, 5.5]));
    let neg_lines = neg_sim.collider_debug_lines();
    assert_eq!(neg_lines.len(), 12);
    assert!(
        neg_lines
            .iter()
            .any(|l| approx_vec3(l.start, [6.0, 0.0, -6.0]) && approx_vec3(l.end, [2.0, 0.0, -6.0])),
        "overlay lost negative baked scale after preview_transform: {neg_lines:?}"
    );
}

#[test]
fn terrain_overlay_keeps_baked_collider_scale_after_live_script_set_scale() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("scale.ts"),
        r#"
export function onFixedUpdate(world: any): void {
  if (world.tick === 1) {
    world.assert(world.setScale("hills", 4, 3, 6), "setScale hills");
  }
}
"#,
    )
    .unwrap();
    let toml = format!(
        "{}\n[[scripts]]\npath = \"scale.ts\"\n",
        ridge().replace(
            "name = \"hills\"",
            "name = \"hills\"\ntransform = { position = [5, 1, -1], scale = [2, 1.5, 3] }",
        )
    );
    let scene = Scene::from_toml_str(&toml).unwrap();
    let mut sim = Simulation::from_scene(scene, tmp.path()).unwrap();
    sim.step_ticks(1).unwrap();

    // Script mutated visual scale in snapshot.
    assert!(approx_vec3(
        sim.snapshot().entities[0].scale,
        [4.0, 3.0, 6.0]
    ));

    // Jolt heightfield still collides at initial baked scale [2, 1.5, 3].
    let peak_hit = sim
        .raycast([5.0, 20.0, -1.0], [0.0, -1.0, 0.0], 30.0)
        .expect("raycast should hit baked peak");
    assert!(
        approx_vec3(peak_hit.point, [5.0, 5.5, -1.0]),
        "unexpected peak hit after setScale: {:?}",
        peak_hit.point
    );
    assert!(
        sim.raycast([11.0, 20.0, -1.0], [0.0, -1.0, 0.0], 30.0)
            .is_none(),
        "Jolt collider should miss outside baked x <= 9"
    );

    // Overlay must match Jolt's baked collider, not the live visual scale.
    let lines = sim.collider_debug_lines();
    assert_eq!(lines.len(), 12);
    assert_eq!(
        lines
            .iter()
            .filter(
                |l| approx_vec3(l.start, [5.0, 5.5, -1.0]) || approx_vec3(l.end, [5.0, 5.5, -1.0])
            )
            .count(),
        4,
        "overlay peak did not match Jolt peak [5, 5.5, -1]: {lines:?}"
    );
    // (r=0, c=0) to (r=0, c=1): [-2,0,-2]..[0,0,-2] * [2,1.5,3] + [5,1,-1] = [1,1,-7]..[5,1,-7].
    assert!(
        lines.iter().any(
            |l| approx_vec3(l.start, [1.0, 1.0, -7.0]) && approx_vec3(l.end, [5.0, 1.0, -7.0])
        ),
        "overlay boundary did not match baked Jolt scale: {lines:?}"
    );
}

#[test]
fn terrain_overlay_keeps_baked_collider_scale_under_scaled_parent() {
    let toml = format!(
        "{}\n[[entities]]\nname = \"root\"\ntransform = {{ position = [10, 0, 0], scale = [2, 3, 4] }}\n",
        ridge().replace(
            "name = \"hills\"",
            "name = \"hills\"\nparent = \"root\"\ntransform = { position = [1, 0, 0], scale = [2, 1.5, 3] }",
        )
    );
    let scene = Scene::from_toml_str(&toml).unwrap();
    let sim = Simulation::from_scene(scene, Path::new(".")).unwrap();

    // Hierarchy positions the child at [12, 0, 0] and scales visuals by parent * local = [4, 4.5, 12],
    // while Jolt baked the heightfield with the entity's own initial transform scale [2, 1.5, 3].
    let hills = sim
        .snapshot()
        .entities
        .into_iter()
        .find(|e| e.name == "hills")
        .unwrap();
    assert!(approx_vec3(hills.position, [12.0, 0.0, 0.0]));
    assert!(approx_vec3(hills.scale, [4.0, 4.5, 12.0]));

    let peak_hit = sim
        .raycast([12.0, 20.0, 0.0], [0.0, -1.0, 0.0], 30.0)
        .expect("raycast should hit parented heightfield peak");
    assert!(
        approx_vec3(peak_hit.point, [12.0, 4.5, 0.0]),
        "unexpected parented peak hit: {:?}",
        peak_hit.point
    );
    assert!(
        sim.raycast([18.0, 20.0, 0.0], [0.0, -1.0, 0.0], 30.0)
            .is_none(),
        "Jolt collider should miss outside baked x <= 16"
    );

    let lines = sim.collider_debug_lines();
    assert_eq!(lines.len(), 12);
    assert_eq!(
        lines
            .iter()
            .filter(
                |l| approx_vec3(l.start, [12.0, 4.5, 0.0]) || approx_vec3(l.end, [12.0, 4.5, 0.0])
            )
            .count(),
        4,
        "overlay peak did not match Jolt peak [12, 4.5, 0]: {lines:?}"
    );
    assert!(
        lines.iter().any(
            |l| approx_vec3(l.start, [8.0, 0.0, -6.0]) && approx_vec3(l.end, [12.0, 0.0, -6.0])
        ),
        "overlay boundary did not match baked Jolt scale under parent: {lines:?}"
    );
}

#[test]
fn terrain_overlay_keeps_baked_scale_after_earlier_entity_despawns() {
    let toml = ridge().replace(
        "[[entities]]\nname = \"hills\"",
        "[[entities]]\nname = \"marker\"\ntransform = { position = [0, 0, 0], scale = [9, 9, 9] }\n\n[[entities]]\nname = \"hills\"\ntransform = { position = [5, 1, -1], scale = [2, 1.5, 3] }",
    );
    let scene = Scene::from_toml_str(&toml).unwrap();
    let mut sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
    assert!(sim.despawn_entity("marker"));
    sim.preview_transform(
        "hills",
        &TransformDesc {
            position: [5.0, 1.0, -1.0],
            rotation_deg: [0.0, 0.0, 0.0],
            scale: [4.0, 3.0, 6.0],
        },
    )
    .unwrap();

    let lines = sim.collider_debug_lines();
    assert_eq!(lines.len(), 12);
    assert_eq!(
        lines
            .iter()
            .filter(
                |l| approx_vec3(l.start, [5.0, 5.5, -1.0]) || approx_vec3(l.end, [5.0, 5.5, -1.0])
            )
            .count(),
        4,
        "overlay peak used wrong scene index after despawn: {lines:?}"
    );
}
