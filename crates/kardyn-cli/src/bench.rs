//! Repeat an identical input window. Keep initialization and verification outside the clock.
use crate::bench_memory::{self, AllocationScope};
use crate::bench_profile::{BenchProfileCollector, distribution};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::Simulation;
use serde_json::json;
use std::{path::PathBuf, time::Instant};

#[derive(Args)]
pub(crate) struct Options {
    scene: PathBuf,
    #[arg(long)]
    replay: Option<PathBuf>,
    /// Require this scene seed. Does not change the scene or replay.
    #[arg(long)]
    seed: Option<u64>,
    /// Ticks per run. Defaults to the scene's default_ticks.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    ticks: Option<u64>,
    /// Complete, unmeasured runs before sampling.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(0..=1000))]
    warmup: u32,
    /// Complete measured runs, each starting from tick zero.
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=1000))]
    samples: u32,
    /// Render and read back one offscreen RGBA frame after every tick.
    #[arg(long)]
    render: bool,
    #[arg(long, requires = "render", default_value_t = 640, value_parser = clap::value_parser!(u32).range(1..=4096))]
    width: u32,
    #[arg(long, requires = "render", default_value_t = 360, value_parser = clap::value_parser!(u32).range(1..=4096))]
    height: u32,
    /// Disable GPU timestamp queries while keeping CPU render profiling active.
    #[arg(long, requires = "render")]
    no_gpu_timestamps: bool,
}

fn fingerprint(value: &impl serde::Serialize) -> Result<String> {
    use ring::digest::{SHA256, digest};
    Ok(hex::encode(digest(&SHA256, &serde_json::to_vec(value)?)))
}

pub(crate) fn run(opts: Options) -> Result<()> {
    bench_memory::enable_tracking();
    let replay = super::load_replay(opts.replay.as_ref())?;
    // Test mode keeps saves in memory and enables scene assertions, including onInit.
    let fresh = || super::load_sim(&opts.scene, true, replay.clone());
    let probe = fresh()?;
    let seed = probe.scene_seed();
    if let Some(expected) = opts.seed {
        ensure!(
            expected == seed,
            "expected seed {expected}, scene uses {seed}"
        );
    }
    let ticks = opts.ticks.unwrap_or_else(|| probe.default_ticks());
    let dt = probe.fixed_dt();
    drop(probe);
    ensure!(ticks > 0, "a run needs at least one tick");
    if opts.render {
        ensure!(
            ticks <= 1_000_000 / u64::from(opts.samples),
            "rendered benchmarks support at most 1000000 measured frames"
        );
    }

    let (reference, collisions, verification) =
        Simulation::verify_determinism(&opts.scene, ticks, replay.clone(), true)?;
    if let Some(diff) = &verification.first_diff {
        bail!(
            "verification diverged at tick {} in {}",
            diff.tick,
            diff.field
        );
    }

    let mut renderer = opts.render.then(HeadlessRenderer::new).transpose()?;
    let gpu_timestamps = !opts.no_gpu_timestamps;
    if let Some(renderer) = &mut renderer {
        renderer.set_profiling_enabled(true);
        renderer.set_gpu_timestamps_enabled(gpu_timestamps);
    }
    let total_measured_frames = if opts.render {
        (ticks * u64::from(opts.samples)) as usize
    } else {
        0
    };
    let mut pixels = if opts.render {
        Vec::with_capacity((opts.width * opts.height * 4) as usize)
    } else {
        Vec::new()
    };
    let mut frames = Vec::with_capacity(total_measured_frames);
    let mut collector = BenchProfileCollector::new(
        opts.samples as usize,
        total_measured_frames,
        opts.render,
        gpu_timestamps,
    );
    let mut samples = Vec::with_capacity(opts.samples as usize);
    for run in 0..opts.warmup + opts.samples {
        let mut sim = fresh()?;
        ensure!(
            sim.scene_seed() == seed && sim.fixed_dt() == dt,
            "scene configuration changed"
        );
        let measured = run >= opts.warmup;
        let mut run_render_ms = 0.0;
        let mem_scope = measured.then(AllocationScope::start);
        let stats = if let Some(renderer) = &mut renderer {
            sim.profile_ticks_with(ticks, |sim| {
                let start = Instant::now();
                let snap_start = Instant::now();
                let snapshot = sim.render_snapshot();
                let snapshot_ms = snap_start.elapsed().as_secs_f64() * 1000.0;
                let slot = renderer.submit_rgba_frame(
                    &snapshot,
                    &snapshot.camera,
                    opts.width,
                    opts.height,
                    Some(sim.base_dir()),
                )?;
                renderer.read_submitted_frame(slot, &mut pixels)?;
                if measured {
                    let frame_ms = start.elapsed().as_secs_f64() * 1000.0;
                    frames.push(frame_ms);
                    run_render_ms += frame_ms;
                    collector.record_measured_frame(snapshot_ms, renderer.last_frame_profile());
                }
                Ok(())
            })
        } else {
            sim.profile_ticks(ticks)
        }
        .with_context(|| format!("benchmark run {}", run + 1))?;
        let memory_sample = mem_scope.map(|scope| scope.finish(ticks));

        if let Some(diff) = reference.first_bit_diff(&sim.snapshot()) {
            bail!(
                "run {} diverged at tick {} in {}",
                run + 1,
                diff.tick,
                diff.field
            );
        }
        ensure!(
            stats.total_collisions == collisions,
            "collision count changed in run {}",
            run + 1
        );
        if measured {
            if let Some(memory_sample) = memory_sample {
                collector.record_measured_run(
                    stats.total_ms,
                    stats.script_ms,
                    stats.physics_ms,
                    run_render_ms,
                    memory_sample,
                );
            }
            samples.push(stats);
        }
    }
    let render = renderer.as_ref().map(|renderer| {
        let info = renderer.adapter_info();
        let quality = renderer.quality();
        let (internal_width, internal_height) = renderer.render_dimensions(opts.width, opts.height);
        let cache = renderer.shader_cache_diagnostics();
        json!({
            "width": opts.width, "height": opts.height, "adapter": info.name,
            "msaa_samples": renderer.sample_count(),
            "quality": {
                "preset": quality.preset.as_str(),
                "render_scale": quality.render_scale,
                "internal_width": internal_width,
                "internal_height": internal_height,
                "shadow_map_size": quality.shadow_map_size
            },
            "shader_cache": {
                "status": cache.status.as_str(),
                "pipelines": cache.pipelines_compiled,
                "pipelines_with_cache": cache.pipelines_with_cache,
                "seeded_bytes": cache.seeded_bytes,
                "captured_bytes": cache.captured_bytes,
                "initialization_ms": cache.total_compile_time_us as f64 / 1000.0
            },
            "backend": format!("{:?}", info.backend),
            "frame_ms": distribution(frames),
            "material_texture_bytes": renderer.material_texture_bytes(),
            "cpu_ms": collector.build_render_cpu_json(),
            "gpu": collector.build_render_gpu_json(renderer.gpu_timestamp_capabilities())
        })
    });
    let report = json!({
        "schema_version": 1,
        "engine_version": kardyn_core::VERSION,
        "engine_source_sha256": super::fingerprint::SOURCE,
        "host": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH,
            "debug_assertions": cfg!(debug_assertions)},
        "scene": verification.scene, "seed": seed, "fixed_dt_seconds": dt,
        "replay_sha256": replay.as_ref().map(fingerprint).transpose()?,
        "ticks_per_run": ticks, "warmup_runs": opts.warmup, "sample_count": opts.samples,
        "units": {"time": "ms", "throughput": "ticks/s"},
        "verification": verification,
        "final_snapshot_sha256": fingerprint(&reference)?,
        "samples": samples,
        "summary": {
            "total_ms": distribution(samples.iter().map(|s| s.total_ms).collect()),
            "script_ms": distribution(samples.iter().map(|s| s.script_ms).collect()),
            "physics_ms": distribution(samples.iter().map(|s| s.physics_ms).collect()),
            "ticks_per_sec": distribution(samples.iter().map(|s| s.ticks_per_sec).collect())
        },
        "profiling": collector.build_profiling_json(),
        "memory": collector.build_memory_json(),
        "render": render
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_uses_observed_values() {
        let d = distribution(vec![0.125]);
        assert_eq!(d["p99"], 0.125);
        let d = distribution((1..=100).rev().map(f64::from).collect());
        for (key, value) in [
            ("min", 1.),
            ("p50", 50.),
            ("p95", 95.),
            ("p99", 99.),
            ("max", 100.),
        ] {
            assert_eq!(d[key], value);
        }
    }
}
