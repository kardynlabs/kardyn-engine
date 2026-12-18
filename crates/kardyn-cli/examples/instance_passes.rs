//! Fixed-camera or optional moving-camera test for rigid draws crossing the two directional cascades.
use kardyn_core::{AlphaMode, EntityId};
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::Simulation;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let sim = Simulation::from_scene_file("examples/fps-3d/scene.toml")?;
    let mut scene = sim.snapshot();
    let mut camera = sim.camera();
    camera.position = [0., 6., 10.];
    camera.target = [0., 0., 0.];
    let prop = scene
        .entities
        .iter()
        .find(|e| e.name == "case0")
        .unwrap()
        .clone();
    scene.entities.clear();
    scene.hud.clear();
    scene.point_lights.clear();
    // Rotate through the six East Dock material sets using the same overrides for both formats.
    let maps = std::env::var("KARDYN_BENCH_MAPS").ok();
    let map_dir = std::env::var("KARDYN_BENCH_DIR").unwrap_or_else(|_| "assets/bench".into());
    if let Some(ext) = &maps {
        anyhow::ensure!(
            matches!(ext.as_str(), "png" | "ktx2"),
            "expected png or ktx2"
        );
    }
    for row in 0..12 {
        for col in 0..16 {
            let mut e = prop.clone();
            let id = row * 16 + col;
            if let Some(ext) = &maps {
                let map =
                    |channel: u32| Some(format!("{map_dir}/{}.{ext}", (id % 6) * 3 + channel));
                e.texture_path = map(0);
                e.normal_texture_path = map(1);
                e.metallic_roughness_texture_path = map(2);
            }
            e.id = EntityId::new(id, 1);
            e.name = format!("case{id}");
            e.position = [(col as f32 - 7.5) * 1.8, 0., 6. - row as f32 * 2.5];
            e.cast_shadow = id % 7 != 0;
            if row == 1 && col == 7 {
                e.alpha_mode = Some(AlphaMode::Mask);
                e.color[3] = 0.25;
            }
            if row == 1 && col == 8 {
                e.alpha_mode = Some(AlphaMode::Blend);
                e.color[3] = 0.45;
            }
            scene.entities.push(e);
        }
    }
    let moving = std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--move"));
    for shadows in [true, false] {
        let mut renderer = HeadlessRenderer::new()?;
        let mut triangles = 0;
        scene.lighting.shadows = shadows;
        let mut total = 0.;
        let mut submit = 0.;
        let mut pixels = Vec::new();
        for i in 0..140 {
            if moving {
                camera.position[2] = 10. + (i - 20).max(0) as f32 * 0.16;
            }
            // Invalidate both shadow caches.
            scene.entities[8].position[1] = (i % 2) as f32 * 0.1;
            let start = Instant::now();
            let slot =
                renderer.submit_rgba_frame(&scene, &camera, 1280, 720, Some(sim.base_dir()))?;
            let encoded = start.elapsed();
            renderer.read_submitted_frame(slot, &mut pixels)?;
            if i >= 20 {
                total += start.elapsed().as_secs_f64();
                submit += encoded.as_secs_f64();
                triangles += renderer.instance_stats().triangles;
            }
        }
        println!(
            "shadows={shadows} mean_triangles={} texture_bytes={} {:?} submit={:.3}ms frame={:.3}ms",
            triangles / 120,
            renderer.material_texture_bytes(),
            renderer.instance_stats(),
            submit * 1000. / 120.,
            total * 1000. / 120.
        );
        if let Some(dir) = std::env::args_os().nth(1) {
            let path = std::path::PathBuf::from(dir).join(format!("shadows-{shadows}.png"));
            renderer.render_to_png(&scene, &camera, 1280, 720, Some(sim.base_dir()), path)?;
        }
    }
    Ok(())
}
