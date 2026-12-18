//! Run with cargo run --release -p kardyn-cli --example frame_time -- path/to/scene.toml
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::Simulation;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("scene path");
    let replay = std::env::args()
        .nth(2)
        .map(kardyn_core::InputLog::from_file)
        .transpose()?;
    let count = std::env::var("KARDYN_BENCH_FRAMES").map_or(Ok(120), |s| s.parse::<usize>())?;
    anyhow::ensure!((1..=1_000_000).contains(&count), "invalid frame count");
    let mut renderer = HeadlessRenderer::new()?;
    for shadows in [true, false] {
        let mut sim = Simulation::from_scene_file_with_options(&path, false, replay.clone())?;
        let mut frames = Vec::new();
        let mut script = 0.0;
        let mut physics = 0.0;
        let mut render = 0.0;
        for i in 0..count + 20 {
            let start = Instant::now();
            let profile = sim.profile_ticks(1)?;
            let mut snap = sim.snapshot();
            snap.lighting.shadows = shadows;
            let draw = Instant::now();
            renderer.render_to_rgba(&snap, &sim.camera(), 1280, 720, Some(sim.base_dir()))?;
            if i >= 20 {
                render += draw.elapsed().as_secs_f64() * 1000.0;
                frames.push(start.elapsed().as_secs_f64() * 1000.0);
                script += profile.script_ms;
                physics += profile.physics_ms;
            }
        }
        frames.sort_by(f64::total_cmp);
        let n = count as f64;
        let mean = frames.iter().sum::<f64>() / n;
        println!(
            "shadows={shadows} mean={mean:.3}ms p95={:.3}ms {:.2}fps render+readback={:.3}ms script={:.4}ms physics={:.4}ms max={:.3}ms",
            frames[(count * 95).div_ceil(100) - 1],
            1000.0 / mean,
            render / n,
            script / n,
            physics / n,
            frames[count - 1]
        );
    }
    Ok(())
}
