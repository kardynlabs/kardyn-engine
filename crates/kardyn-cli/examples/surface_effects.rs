//! Compare the same East Dock frames with and without projected marks and contact shadows.
use kardyn_core::{InputLog, scene::Decal};
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::Simulation;
use std::{path::PathBuf, time::Instant};

fn main() -> anyhow::Result<()> {
    let dir = PathBuf::from("examples/fps-3d");
    let replay = InputLog::from_file(dir.join("replay.json"))?;
    let mut sim =
        Simulation::from_scene_file_with_options(dir.join("scene.toml"), true, Some(replay))?;
    let mut renderer = HeadlessRenderer::new()?;
    let mut times = [Vec::new(), Vec::new()];
    let mut pixels = Vec::new();
    for i in 0..140 {
        sim.step_ticks(2)?;
        let camera = sim.camera();
        let mut scene = sim.render_snapshot();
        let strength = scene.post_process.contact_shadows;
        // Fixed floor projections keep coverage independent of replay hit locations.
        let marks: Vec<_> = (-2..=2)
            .map(|x| Decal {
                position: [x as f32 * 0.38, 0., -0.5],
                normal: [0., 1., 0.],
                radius: 0.11,
                depth: 0.09,
                color: [0.01, 0.007, 0.004, 0.95],
            })
            .collect();
        for pass in 0..2 {
            let mode = (i + pass) % 2;
            scene.post_process.contact_shadows = if mode == 1 { strength } else { 0. };
            scene.post_process.decals.clear();
            if mode == 1 {
                scene.post_process.decals.clone_from(&marks);
            }
            let start = Instant::now();
            let slot =
                renderer.submit_rgba_frame(&scene, &camera, 1280, 720, Some(sim.base_dir()))?;
            renderer.read_submitted_frame(slot, &mut pixels)?;
            if i >= 20 {
                times[mode].push(start.elapsed().as_secs_f64() * 1000.);
            }
            if matches!(i, 19 | 139)
                && let Some(out) = std::env::args_os().nth(1)
            {
                renderer.render_to_png(
                    &scene,
                    &camera,
                    1280,
                    720,
                    Some(sim.base_dir()),
                    PathBuf::from(out).join(format!("{i}-{mode}.png")),
                )?;
                println!(
                    "frame={i} effects={mode} triangles={} bytes={}",
                    renderer.instance_stats().triangles,
                    renderer.material_texture_bytes()
                );
            }
        }
    }
    for (mode, t) in times.iter_mut().enumerate() {
        t.sort_by(f64::total_cmp);
        println!("effects={mode} median={:.3}ms", (t[59] + t[60]) * 0.5);
    }
    Ok(())
}
