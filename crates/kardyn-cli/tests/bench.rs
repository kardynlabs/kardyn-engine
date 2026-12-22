use serde_json::Value;
use std::process::{Command, Output};

fn bench(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .env("KARDYN_TELEMETRY", "0")
        .arg("bench")
        .args(args)
        .output()
        .unwrap()
}

fn report(args: &[&str]) -> Value {
    let output = bench(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check_distribution(summary: &Value, count: u64) {
    assert_eq!(summary["count"], count);
    let values = ["min", "p50", "p95", "p99", "max"].map(|key| summary[key].as_f64().unwrap());
    assert!(values[0] >= 0.0 && values.windows(2).all(|pair| pair[0] <= pair[1]));
}

#[test]
fn samples_restart_replay_and_exclude_warmups() {
    let args = [
        "examples/platformer-2d/scene.toml",
        "--replay",
        "examples/platformer-2d/replay.json",
        "--seed",
        "7",
        "--warmup",
        "2",
        "--samples",
        "3",
    ];
    let a = report(&args);
    assert_eq!(a["schema_version"], 1);
    assert_eq!(a["engine_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(a["scene"], "platformer-2d");
    assert_eq!(a["seed"], 7);
    assert_eq!(a["warmup_runs"], 2);
    assert_eq!(a["sample_count"], 3);
    assert_eq!(a["ticks_per_run"], 210);
    assert_eq!(a["units"]["time"], "ms");
    assert_eq!(a["units"]["throughput"], "ticks/s");
    assert_eq!(a["verification"]["deterministic"], true);
    assert_eq!(a["verification"]["ticks_checked"], 210);
    assert_eq!(a["render"], Value::Null);
    let samples = a["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 3);
    for sample in samples {
        assert_eq!(sample["ticks"], 210);
        assert_eq!(sample["audio_events"], 5);
        assert_eq!(sample["total_collisions"], samples[0]["total_collisions"]);
    }
    for key in ["total_ms", "physics_ms", "script_ms", "ticks_per_sec"] {
        check_distribution(&a["summary"][key], 3);
        let mut raw: Vec<_> = samples.iter().map(|s| s[key].as_f64().unwrap()).collect();
        raw.sort_by(f64::total_cmp);
        assert_eq!(a["summary"][key]["p50"].as_f64(), Some(raw[1]));
    }
    let b = report(&args[..5]);
    for key in [
        "replay_sha256",
        "final_snapshot_sha256",
        "engine_source_sha256",
    ] {
        assert_eq!(a[key].as_str().unwrap().len(), 64);
        assert_eq!(a[key], b[key]);
    }
}

#[test]
fn rendered_percentiles_count_only_measured_frames() {
    let args = [
        "examples/bounce-2d/scene.toml",
        "--ticks",
        "3",
        "--samples",
        "2",
        "--warmup",
        "1",
        "--render",
        "--width",
        "128",
        "--height",
        "96",
    ];
    let a = report(&args);
    let b = report(&args[..7]);
    assert_eq!(a["final_snapshot_sha256"], b["final_snapshot_sha256"]);
    assert_eq!(a["replay_sha256"], Value::Null);
    assert_eq!(a["render"]["width"], 128);
    assert_eq!(a["render"]["height"], 96);
    assert!(a["render"]["backend"].is_string());
    check_distribution(&a["render"]["frame_ms"], 6);
}

#[test]
fn invalid_workloads_have_no_partial_report() {
    for options in [
        &["--ticks", "0"][..],
        &["--samples", "0"],
        &["--seed", "0"],
        &["--width", "64"],
        &["--render", "--height", "4097"],
        &["--render", "--samples", "2", "--ticks", "500001"],
        &["--replay", "examples/relay-3d/replay.json"],
    ] {
        let output = bench(&[&["examples/platformer-2d/scene.toml"], options].concat());
        assert!(!output.status.success(), "{options:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn verification_is_strict_and_does_not_touch_saved_games() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    std::fs::write(&path, "[scene]\nname='memory'\nmode='2d'\n[[scripts]]\npath='script.ts'\n[[entities]]\nname='player'").unwrap();
    std::fs::write(dir.path().join("script.ts"), r#"
        export function onInit(w) { w.assert(!w.loadSlot("test"), "loaded player save"); w.saveSlot("test"); }
        export function onFixedUpdate(w) { w.assert(w.tick < 3, "stop at three"); }
    "#).unwrap();
    let saves = dir.path().join(".kardyn-saves");
    std::fs::create_dir(&saves).unwrap();
    let save = saves.join("test.json");
    std::fs::write(&save, r#"{"a":"keep"}"#).unwrap();
    let scene = path.to_str().unwrap();
    let a = report(&[scene, "--ticks", "2", "--samples", "1", "--warmup", "0"]);
    assert_eq!(a["warmup_runs"], 0);
    let failed = bench(&[scene, "--ticks", "3"]);
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("stop at three"));
    assert_eq!(std::fs::read_to_string(save).unwrap(), r#"{"a":"keep"}"#);
}

#[test]
fn all_examples_replay_deterministically_against_the_reference_workloads() {
    use std::collections::BTreeSet;
    use std::path::Path;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let baseline: std::collections::BTreeMap<String, Value> =
        serde_json::from_str(include_str!("../../../docs/benchmarks/example-states.json")).unwrap();
    let examples: BTreeSet<_> = std::fs::read_dir(&root)
        .unwrap()
        .map(Result::unwrap)
        .filter(|e| e.path().join("scene.toml").is_file())
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    assert_eq!(
        examples,
        baseline.keys().cloned().collect(),
        "review the example set and update the replay references"
    );
    for (name, reference) in baseline {
        let scene = format!("examples/{name}/scene.toml");
        let input = format!("examples/{name}/replay.json");
        let mut args = vec![&*scene, "--warmup", "0", "--samples", "1"];
        if root.join(&name).join("replay.json").is_file() {
            args.extend(["--replay", &input]);
        }
        let result = report(&args);
        assert_eq!(result["verification"]["deterministic"], true, "{name}");
        assert_eq!(
            result["verification"]["ticks_checked"], reference["ticks_per_run"],
            "{name}"
        );
        assert_eq!(
            result["replay_sha256"], reference["replay_sha256"],
            "{name}"
        );
        // Native physics can differ between platforms. Compare every tick locally
        // everywhere and pin the cross-build digest on the reference CI target.
        if cfg!(all(
            target_os = "linux",
            target_arch = "x86_64",
            debug_assertions
        )) {
            assert_eq!(
                result["final_snapshot_sha256"], reference["final_snapshot_sha256"],
                "{name}"
            );
        }
    }
}

fn check_signed_distribution(summary: &Value, count: u64) {
    assert_eq!(summary["count"], count);
    let values = ["min", "p50", "p95", "p99", "max"].map(|key| summary[key].as_f64().unwrap());
    assert!(values.iter().all(|v| v.is_finite()) && values.windows(2).all(|p| p[0] <= p[1]));
}

#[test]
fn bench_reports_measured_memory_and_simulation_profiling_with_explicit_coverage() {
    let rep = report(&[
        "examples/platformer-2d/scene.toml",
        "--replay",
        "examples/platformer-2d/replay.json",
        "--ticks",
        "20",
        "--warmup",
        "1",
        "--samples",
        "2",
    ]);

    // Existing v1 required keys and top-level units remain unchanged.
    assert_eq!(rep["schema_version"], 1);
    assert_eq!(rep["units"]["time"], "ms");
    assert_eq!(rep["units"]["throughput"], "ticks/s");
    assert_eq!(rep["render"], Value::Null);

    // Simulation CPU profiling breakdown.
    let prof = &rep["profiling"];
    assert_eq!(prof["units"]["time"], "ms");
    assert!(prof["coverage"]["cpu_simulation"].is_string());
    assert!(prof["coverage"]["cpu_render"].is_string());
    assert!(prof["coverage"]["gpu_render"].is_string());
    for key in ["total", "script", "physics", "other", "render_observer"] {
        check_distribution(&prof["simulation_ms"][key], 2);
    }
    assert_eq!(prof["simulation_ms"]["render_observer"]["max"], 0.0);

    // Measured memory allocation tracking with units and explicit exclusions.
    let mem = &rep["memory"];
    assert_eq!(mem["units"]["size"], "bytes");
    assert_eq!(mem["units"]["count"], "allocations");
    assert_eq!(mem["units"]["rate"], "bytes/tick");
    assert!(mem["coverage"]["rust_heap"].is_string());
    assert!(mem["coverage"]["process_rss"].is_string());
    let excluded = mem["coverage"]["excluded"].as_array().unwrap();
    assert!(!excluded.is_empty());

    let samples = mem["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 2);
    for s in samples {
        let allocated = s["allocated_bytes"].as_u64().unwrap();
        let deallocated = s["deallocated_bytes"].as_u64().unwrap();
        let net = s["net_bytes"].as_i64().unwrap();
        let live_start = s["live_bytes_start"].as_u64().unwrap();
        let live_end = s["live_bytes_end"].as_u64().unwrap();
        let peak_live = s["peak_live_bytes"].as_u64().unwrap();
        let peak_delta = s["peak_delta_bytes"].as_u64().unwrap();
        assert!(
            allocated > 0,
            "expected real Rust heap allocations during stepping"
        );
        assert!(s["alloc_calls"].as_u64().unwrap() > 0);
        assert_eq!(
            i128::from(live_end) - i128::from(live_start),
            i128::from(net)
        );
        assert_eq!(
            i128::from(allocated) - i128::from(deallocated),
            i128::from(net)
        );
        assert!(peak_live >= live_start);
        assert!(peak_live >= live_end);
        assert_eq!(peak_delta, peak_live - live_start);
        let rate = s["allocated_bytes_per_tick"].as_f64().unwrap();
        assert!((rate - allocated as f64 / 20.0).abs() < 1e-6);
        if cfg!(target_os = "linux") {
            let rss_end = s["process_rss_bytes_end"].as_u64().unwrap();
            let peak_rss = s["process_peak_rss_bytes"].as_u64().unwrap();
            assert!(rss_end > 0);
            assert!(peak_rss >= rss_end);
        }
    }

    for key in [
        "alloc_calls",
        "dealloc_calls",
        "realloc_calls",
        "allocated_bytes",
        "deallocated_bytes",
        "peak_live_bytes",
        "peak_delta_bytes",
        "allocated_bytes_per_tick",
    ] {
        check_distribution(&mem["summary"][key], 2);
    }
    check_signed_distribution(&mem["summary"]["net_bytes"], 2);
    if cfg!(target_os = "linux") {
        check_distribution(&mem["summary"]["process_rss_bytes_end"], 2);
    }
}

#[test]
fn rendered_bench_reports_cpu_phases_gpu_timestamps_and_opt_out_absence() {
    let base_args = [
        "examples/fps-3d/scene.toml",
        "--replay",
        "examples/fps-3d/replay.json",
        "--ticks",
        "4",
        "--warmup",
        "1",
        "--samples",
        "2",
        "--render",
        "--width",
        "160",
        "--height",
        "96",
    ];
    let rep = report(&base_args);
    let render = &rep["render"];
    assert!(render["material_texture_bytes"].as_u64().is_some());

    let cpu = &render["cpu_ms"];
    assert_eq!(cpu["units"]["time"], "ms");
    assert!(cpu["coverage"].is_string());
    for phase in [
        "snapshot",
        "prepare",
        "scene_build",
        "upload",
        "encode",
        "submit",
        "total_submit",
        "readback_wait",
    ] {
        check_distribution(&cpu[phase], 8);
    }

    let gpu = &render["gpu"];
    assert_eq!(gpu["source"], "wgpu_timestamp_query");
    assert_eq!(gpu["units"]["time"], "ms");
    assert_eq!(gpu["units"]["timestamp_period"], "ns/tick");
    assert!(gpu["coverage"]["measured"].is_string());
    assert!(!gpu["coverage"]["excluded"].as_array().unwrap().is_empty());

    let supported = gpu["supported"].as_bool().unwrap();
    let available = gpu["available"].as_bool().unwrap();
    if supported {
        assert!(available);
        assert_eq!(gpu["reason"], Value::Null);
        assert!(gpu["timestamp_period_ns"].as_f64().unwrap() > 0.0);
        assert_eq!(gpu["frames_measured"], 8);
        check_distribution(&gpu["total_pass_ms"], 8);
        check_distribution(&gpu["span_ms"], 8);
        let passes = gpu["passes_ms"].as_object().unwrap();
        assert!(!passes.is_empty());
        assert!(passes.contains_key("hdr_main") || passes.contains_key("main"));
        for (_, dist) in passes {
            let count = dist["count"].as_u64().unwrap();
            assert!((1..=8).contains(&count));
            check_distribution(dist, count);
        }
    } else {
        assert!(!available);
        assert!(gpu["reason"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(gpu["timestamp_period_ns"], Value::Null);
        assert_eq!(gpu["frames_measured"], 0);
        assert_eq!(gpu["total_pass_ms"], Value::Null);
        assert_eq!(gpu["span_ms"], Value::Null);
        assert!(gpu["passes_ms"].as_object().unwrap().is_empty());
    }

    // Opt-out disables GPU timestamps gracefully while preserving CPU render timings.
    let mut no_gpu_args = base_args.to_vec();
    no_gpu_args.push("--no-gpu-timestamps");
    let no_gpu = report(&no_gpu_args);
    assert_eq!(
        no_gpu["final_snapshot_sha256"],
        rep["final_snapshot_sha256"]
    );
    assert_eq!(no_gpu["render"]["gpu"]["available"], false);
    assert_eq!(no_gpu["render"]["gpu"]["frames_measured"], 0);
    assert_eq!(no_gpu["render"]["gpu"]["total_pass_ms"], Value::Null);
    assert_eq!(no_gpu["render"]["gpu"]["span_ms"], Value::Null);
    assert!(
        no_gpu["render"]["gpu"]["passes_ms"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    assert!(no_gpu["render"]["gpu"]["reason"].is_string());
    check_distribution(&no_gpu["render"]["cpu_ms"]["total_submit"], 8);

    // --no-gpu-timestamps requires --render.
    let invalid = bench(&[
        "examples/bounce-2d/scene.toml",
        "--ticks",
        "2",
        "--no-gpu-timestamps",
    ]);
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
}

#[test]
fn bench_schema_is_valid_json_and_preserves_existing_report_compatibility() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../docs/benchmarks/bench.schema.json")).unwrap();
    assert_eq!(schema["properties"]["schema_version"]["const"], 1);
    assert_eq!(schema["properties"]["units"]["const"]["time"], "ms");
    assert_eq!(
        schema["properties"]["units"]["const"]["throughput"],
        "ticks/s"
    );

    // New top-level sections must remain optional so historical v1 reports stay valid.
    let required: Vec<&str> = schema["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(!required.contains(&"profiling"));
    assert!(!required.contains(&"memory"));

    let render_required: Vec<&str> = schema["properties"]["render"]["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(!render_required.contains(&"cpu_ms"));
    assert!(!render_required.contains(&"gpu"));
    assert!(!render_required.contains(&"material_texture_bytes"));

    for historical in [
        include_str!("../../../docs/benchmarks/fps-3d-sim.json"),
        include_str!("../../../docs/benchmarks/fps-3d-render.json"),
        include_str!("../../../docs/benchmarks/relay-3d-sim.json"),
        include_str!("../../../docs/benchmarks/relay-3d-render.json"),
    ] {
        let doc: Value = serde_json::from_str(historical).unwrap();
        assert_eq!(doc["schema_version"], 1);
        for key in &required {
            assert!(doc.get(*key).is_some(), "missing required key {key}");
        }
        if let Some(render) = doc["render"].as_object() {
            for key in &render_required {
                assert!(
                    render.contains_key(*key),
                    "missing render required key {key}"
                );
            }
        }
    }
}

#[test]
fn rendered_bench_keeps_observer_time_separate_from_simulation_breakdown() {
    let base_args = [
        "examples/fps-3d/scene.toml",
        "--replay",
        "examples/fps-3d/replay.json",
        "--ticks",
        "4",
        "--warmup",
        "1",
        "--samples",
        "1",
    ];
    let headless = report(&base_args);
    let mut rendered_args = base_args.to_vec();
    rendered_args.extend(["--render", "--width", "128", "--height", "96"]);
    let rendered = report(&rendered_args);

    assert_eq!(
        rendered["final_snapshot_sha256"],
        headless["final_snapshot_sha256"]
    );

    // Headless has zero observer time and simulation_ms.total equals sample.total_ms.
    let h_sample = &headless["samples"][0];
    let h_sim = &headless["profiling"]["simulation_ms"];
    assert_eq!(h_sim["render_observer"]["p50"].as_f64().unwrap(), 0.0);
    assert!(
        (h_sim["total"]["p50"].as_f64().unwrap() - h_sample["total_ms"].as_f64().unwrap()).abs()
            < 1e-9
    );

    // Rendered observer time covers at least the sum of frame_ms (snapshot through readback)
    // plus snapshot teardown and profile recording, and never exceeds sample.total_ms.
    let r_sample = &rendered["samples"][0];
    let r_sim = &rendered["profiling"]["simulation_ms"];
    let sample_total = r_sample["total_ms"].as_f64().unwrap();
    let sample_script = r_sample["script_ms"].as_f64().unwrap();
    let sample_physics = r_sample["physics_ms"].as_f64().unwrap();
    let sim_total = r_sim["total"]["p50"].as_f64().unwrap();
    let sim_script = r_sim["script"]["p50"].as_f64().unwrap();
    let sim_physics = r_sim["physics"]["p50"].as_f64().unwrap();
    let sim_other = r_sim["other"]["p50"].as_f64().unwrap();
    let observer = r_sim["render_observer"]["p50"].as_f64().unwrap();

    let ticks = 4usize;
    let frame_dist = &rendered["render"]["frame_ms"];
    assert_eq!(frame_dist["count"], ticks);
    let frame_min = frame_dist["min"].as_f64().unwrap();
    let frame_max = frame_dist["max"].as_f64().unwrap();
    let snap_min = rendered["render"]["cpu_ms"]["snapshot"]["min"]
        .as_f64()
        .unwrap();

    assert!(observer > 0.0);
    assert!(observer <= sample_total + 1e-6);
    // Exact lower bound on sum(frame_ms): one frame reached max and the other (ticks - 1) >= min.
    let min_frame_sum = frame_max + frame_min * (ticks - 1) as f64;
    assert!(
        observer + 1e-9 >= min_frame_sum,
        "observer ({observer}) must cover at least frame_ms sum lower bound ({min_frame_sum})"
    );
    assert!(
        frame_min + 1e-9 >= snap_min,
        "min frame_ms ({frame_min}) must be at least min snapshot ({snap_min})"
    );
    assert!((sim_total - (sample_total - observer).max(0.0)).abs() < 1e-9);
    assert!((sim_script - sample_script).abs() < 1e-9);
    assert!((sim_physics - sample_physics).abs() < 1e-9);
    assert!((sim_other - (sim_total - sim_script - sim_physics).max(0.0)).abs() < 1e-9);
}
