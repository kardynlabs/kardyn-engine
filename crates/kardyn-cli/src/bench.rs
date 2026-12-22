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

fn observe_rendered_tick<T, S>(
    state: &mut T,
    measured: bool,
    mut now_ns: impl FnMut() -> u128,
    create_snapshot: impl FnOnce() -> S,
    render_and_readback: impl FnOnce(&mut T, &S) -> Result<()>,
    record_measured: impl FnOnce(&mut T, f64, f64),
) -> Result<u128> {
    let start_ns = if measured { now_ns() } else { 0 };
    let snapshot = create_snapshot();
    let snapshot_ns = if measured {
        now_ns().saturating_sub(start_ns)
    } else {
        0
    };
    render_and_readback(state, &snapshot)?;
    let frame_ns = if measured {
        now_ns().saturating_sub(start_ns)
    } else {
        0
    };
    drop(snapshot);
    if measured {
        record_measured(
            state,
            snapshot_ns as f64 / 1_000_000.0,
            frame_ns as f64 / 1_000_000.0,
        );
        return Ok(now_ns().saturating_sub(start_ns));
    }
    Ok(0)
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
        let mut run_render_ns = 0u128;
        let run_clock = Instant::now();
        let mem_scope = measured.then(AllocationScope::start);
        let stats = if let Some(renderer) = &mut renderer {
            sim.profile_ticks_with(ticks, |sim| {
                let observer_ns = observe_rendered_tick(
                    renderer,
                    measured,
                    || run_clock.elapsed().as_nanos(),
                    || sim.render_snapshot(),
                    |renderer, snapshot| {
                        let slot = renderer.submit_rgba_frame(
                            snapshot,
                            &snapshot.camera,
                            opts.width,
                            opts.height,
                            Some(sim.base_dir()),
                        )?;
                        renderer.read_submitted_frame(slot, &mut pixels)?;
                        Ok(())
                    },
                    |renderer, snapshot_ms, frame_ms| {
                        frames.push(frame_ms);
                        collector.record_measured_frame(snapshot_ms, renderer.last_frame_profile());
                    },
                )?;
                run_render_ns += observer_ns;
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
                    run_render_ns as f64 / 1_000_000.0,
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
    use crate::bench_memory::MemoryRunSample;
    use kardyn_render::{CpuFrameTimings, FrameProfile};
    use std::cell::{Cell, RefCell};

    struct DropTimedSnapshot<'a> {
        clock_ns: &'a Cell<u128>,
        drop_cost_ns: u128,
        events: &'a RefCell<Vec<&'static str>>,
    }

    impl Drop for DropTimedSnapshot<'_> {
        fn drop(&mut self) {
            self.events.borrow_mut().push("drop_snapshot");
            self.clock_ns.set(self.clock_ns.get() + self.drop_cost_ns);
        }
    }

    fn zero_memory_sample() -> MemoryRunSample {
        MemoryRunSample {
            alloc_calls: 0,
            dealloc_calls: 0,
            realloc_calls: 0,
            allocated_bytes: 0,
            deallocated_bytes: 0,
            net_bytes: 0,
            live_bytes_start: 0,
            live_bytes_end: 0,
            peak_live_bytes: 0,
            peak_delta_bytes: 0,
            allocated_bytes_per_tick: 0.0,
            process_rss_bytes_start: None,
            process_rss_bytes_end: None,
            process_peak_rss_bytes: None,
        }
    }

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

    #[test]
    fn rendered_observer_includes_snapshot_drop_and_profile_recording_without_inflating_frame_ms() {
        let clock_ns = Cell::new(0u128);
        let events = RefCell::new(Vec::new());
        let ticks = 3usize;
        let sim_script_ns = 400_000u128;
        let sim_physics_ns = 1_100_000u128;
        let sim_other_ns = 50_000u128;
        let snapshot_create_ns = 200_000u128;
        let render_readback_ns = 1_300_000u128;
        let snapshot_drop_ns = 2_500_000u128;
        let profile_record_ns = 300_000u128;

        let mut frames = Vec::with_capacity(ticks);
        let mut collector = BenchProfileCollector::new(1, ticks, true, false);
        let mut last_profile: Option<FrameProfile> = None;
        let mut run_render_ns = 0u128;

        let run_start_ns = clock_ns.get();
        for _ in 0..ticks {
            // Simulate one tick before the render observer runs.
            clock_ns.set(clock_ns.get() + sim_script_ns + sim_physics_ns + sim_other_ns);
            let observer_ns = observe_rendered_tick(
                &mut last_profile,
                true,
                || clock_ns.get(),
                || {
                    events.borrow_mut().push("create_snapshot");
                    clock_ns.set(clock_ns.get() + snapshot_create_ns);
                    DropTimedSnapshot {
                        clock_ns: &clock_ns,
                        drop_cost_ns: snapshot_drop_ns,
                        events: &events,
                    }
                },
                |state, _snapshot| {
                    events.borrow_mut().push("render_and_readback");
                    clock_ns.set(clock_ns.get() + render_readback_ns);
                    *state = Some(FrameProfile {
                        cpu: CpuFrameTimings {
                            prepare_ms: 0.1,
                            scene_build_ms: 0.2,
                            upload_ms: 0.2,
                            encode_ms: 0.3,
                            submit_ms: 0.1,
                            readback_wait_ms: 0.4,
                        },
                        gpu: None,
                        gpu_unavailable_reason: None,
                    });
                    Ok(())
                },
                |state, snapshot_ms, frame_ms| {
                    events.borrow_mut().push("record_measured");
                    frames.push(frame_ms);
                    collector.record_measured_frame(snapshot_ms, state.as_ref());
                    clock_ns.set(clock_ns.get() + profile_record_ns);
                },
            )
            .unwrap();
            run_render_ns += observer_ns;
        }
        let total_ms = (clock_ns.get() - run_start_ns) as f64 / 1_000_000.0;
        let script_ms = (sim_script_ns * ticks as u128) as f64 / 1_000_000.0;
        let physics_ms = (sim_physics_ns * ticks as u128) as f64 / 1_000_000.0;
        collector.record_measured_run(
            total_ms,
            script_ms,
            physics_ms,
            run_render_ns as f64 / 1_000_000.0,
            zero_memory_sample(),
        );

        let expected_per_tick = [
            "create_snapshot",
            "render_and_readback",
            "drop_snapshot",
            "record_measured",
        ];
        assert_eq!(
            *events.borrow(),
            expected_per_tick.repeat(ticks),
            "snapshot must drop after frame_ms capture and before observer end"
        );

        // frame_ms keeps the v1 definition: snapshot creation through RGBA readback only.
        assert_eq!(frames.len(), ticks);
        for &frame_ms in &frames {
            assert!((frame_ms - 1.5).abs() < 1e-9, "got frame_ms={frame_ms}");
        }

        // render_observer covers the full callback including snapshot drop and profile recording,
        // so simulation_ms.{total,other} match pure simulation with zero observer leakage.
        let prof = collector.build_profiling_json();
        let sim = &prof["simulation_ms"];
        assert!((sim["render_observer"]["p50"].as_f64().unwrap() - 12.9).abs() < 1e-9);
        assert!((sim["total"]["p50"].as_f64().unwrap() - 4.65).abs() < 1e-9);
        assert!((sim["script"]["p50"].as_f64().unwrap() - 1.2).abs() < 1e-9);
        assert!((sim["physics"]["p50"].as_f64().unwrap() - 3.3).abs() < 1e-9);
        assert!((sim["other"]["p50"].as_f64().unwrap() - 0.15).abs() < 1e-9);

        let cpu = collector.build_render_cpu_json();
        assert!((cpu["snapshot"]["p50"].as_f64().unwrap() - 0.2).abs() < 1e-9);
        assert!((cpu["total_submit"]["p50"].as_f64().unwrap() - 0.9).abs() < 1e-9);
        assert!((cpu["readback_wait"]["p50"].as_f64().unwrap() - 0.4).abs() < 1e-9);
    }

    #[test]
    fn warmup_and_error_paths_drop_snapshot_without_recording_measured_data() {
        let clock_ns = Cell::new(0u128);
        let clock_reads = Cell::new(0usize);
        let events = RefCell::new(Vec::new());
        let mut recorded = 0usize;
        let mut state = ();

        let warmup_ns = observe_rendered_tick(
            &mut state,
            false,
            || {
                clock_reads.set(clock_reads.get() + 1);
                clock_ns.get()
            },
            || {
                events.borrow_mut().push("create_snapshot");
                DropTimedSnapshot {
                    clock_ns: &clock_ns,
                    drop_cost_ns: 100,
                    events: &events,
                }
            },
            |_, _| {
                events.borrow_mut().push("render_and_readback");
                Ok(())
            },
            |_, _, _| recorded += 1,
        )
        .unwrap();
        assert_eq!(warmup_ns, 0);
        assert_eq!(clock_reads.get(), 0);
        assert_eq!(recorded, 0);
        assert_eq!(
            *events.borrow(),
            vec!["create_snapshot", "render_and_readback", "drop_snapshot"]
        );

        events.borrow_mut().clear();
        let err = observe_rendered_tick(
            &mut state,
            true,
            || clock_ns.get(),
            || {
                events.borrow_mut().push("create_snapshot");
                DropTimedSnapshot {
                    clock_ns: &clock_ns,
                    drop_cost_ns: 100,
                    events: &events,
                }
            },
            |_, _| bail!("simulated render failure"),
            |_, _, _| recorded += 1,
        );
        assert!(err.is_err());
        assert_eq!(recorded, 0);
        assert_eq!(*events.borrow(), vec!["create_snapshot", "drop_snapshot"]);
    }
}
