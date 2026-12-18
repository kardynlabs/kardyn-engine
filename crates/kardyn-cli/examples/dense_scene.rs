//! Compare identical moving-camera frames with all lights vs clustered lighting
//! and box occlusion. Run from the workspace root with an optional capture dir.
use kardyn_core::{EntityId, PointLightDesc, RenderPrimitive};
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::Simulation;
use std::{path::PathBuf, time::Instant};

fn main() -> anyhow::Result<()> {
    let dir = std::env::args_os().nth(1).map(PathBuf::from);
    let sim = Simulation::from_scene_file("examples/fps-3d/scene.toml")?;
    let mut scene = sim.snapshot();
    let mut camera = sim.camera();
    let prop = scene
        .entities
        .iter()
        .find(|e| e.name == "case0")
        .unwrap()
        .clone();
    scene.entities.clear();
    scene.hud.clear();
    scene.lighting.shadows = false;
    scene.lighting.intensity = 0.45;
    scene.lighting.ibl_intensity = 0.35;
    scene.point_lights = (0..64)
        .map(|i| PointLightDesc {
            name: format!("light{i}"),
            position: [(i % 8) as f32 * 3.0 - 10.5, 1.7, 6. - (i / 8) as f32 * 3.0],
            color: if i % 2 == 0 {
                [1., 0.25, 0.04]
            } else {
                [0.05, 0.5, 1.]
            },
            intensity: 12.,
            range: 3.5,
            direction: (i % 3 == 0).then_some([0., -1., 0.]),
            cone_deg: None,
            shadow_caster: false,
        })
        .collect();
    for i in 0..192 {
        let mut e = prop.clone();
        e.id = EntityId::new(i, 1);
        e.position = [
            (i % 16) as f32 * 1.45 - 10.875,
            0.,
            6. - (i / 16) as f32 * 2.,
        ];
        scene.entities.push(e);
    }
    for (i, (position, half)) in [
        ([0., -0.6, -5.], [14., 0.14, 14.]),
        ([-4., 1., 3.], [2.8, 2., 0.12]),
        ([3., 1., 0.], [2.8, 2., 0.12]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = prop.clone();
        e.id = EntityId::new(192 + i as u32, 1);
        e.primitive = Some(RenderPrimitive::Box);
        e.mesh_path = None;
        e.render_size = half;
        e.position = position;
        e.color = [0.24, 0.31, 0.38, 1.];
        scene.entities.push(e);
    }
    camera.target = [0., 0., -1.];
    let mut renderers = [HeadlessRenderer::new()?, HeadlessRenderer::new()?];
    renderers[0].set_reference_mode(true);
    let mut times = [vec![], vec![]];
    let mut frames = [vec![], vec![]];
    let mut triangles = [0; 2];
    let mut candidates = [0.; 2];
    let mut culled = [0; 2];
    let mut max_delta = 0;
    for frame in 0..70 {
        camera.position = [((frame as f32 - 10.) * 0.10).sin() * 2., 3.4, 10.];
        for pass in 0..2 {
            let mode = (frame + pass) % 2;
            let renderer = &mut renderers[mode];
            let start = Instant::now();
            let slot =
                renderer.submit_rgba_frame(&scene, &camera, 1280, 720, Some(sim.base_dir()))?;
            renderer.read_submitted_frame(slot, &mut frames[mode])?;
            if frame >= 10 {
                times[mode].push(start.elapsed().as_secs_f64() * 1000.);
                let stats = renderer.instance_stats();
                triangles[mode] += stats.triangles;
                candidates[mode] += stats.lights_per_cluster;
                culled[mode] += stats.occluded_sections;
            }
            if frame == 10
                && let Some(out) = &dir
            {
                renderer.render_to_png(
                    &scene,
                    &camera,
                    1280,
                    720,
                    Some(sim.base_dir()),
                    out.join(format!("dense-{mode}.png")),
                )?;
            }
        }
        for (&a, &b) in frames[0].iter().zip(&frames[1]) {
            max_delta = max_delta.max(a.abs_diff(b));
        }
    }
    for (i, t) in times.iter_mut().enumerate() {
        t.sort_by(f64::total_cmp);
        println!(
            "reference={} median_ms={:.3} p95_ms={:.3} triangles={} lights_per_cluster={:.2} occluded_sections={:.1}",
            i == 0,
            (t[29] + t[30]) * 0.5,
            t[56],
            triangles[i] / 60,
            candidates[i] / 60.,
            culled[i] as f32 / 60.
        );
    }
    println!("max_channel_delta={max_delta}");
    anyhow::ensure!(
        max_delta <= 1 && triangles[1] < triangles[0] && candidates[1] < candidates[0],
        "dense scene regression"
    );
    Ok(())
}
