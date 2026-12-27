//! Integration and unit tests for the continuous 2D/3D engine soak example.

#[path = "../examples/scene_soak.rs"]
#[allow(dead_code)]
mod soak;

use soak::{
    ModeMemorySummary, SeriesMemorySummary, SoakModeArg, SoakOptions, evaluate_mode_thresholds,
    linear_slope_per_10k_ticks, parse_proc_status, run_soak, summarize_memory_series,
};
use std::collections::BTreeSet;

fn base_options(ticks: u64, warmup_ticks: u64) -> SoakOptions {
    SoakOptions {
        mode: SoakModeArg::Both,
        ticks,
        warmup_ticks,
        sample_interval: 30,
        scene_period: 40,
        max_rss_growth_kib: None,
        max_rss_slope_kib_per_10k: None,
        max_rust_heap_growth_kib: None,
        max_rust_heap_slope_kib_per_10k: None,
        json_out: None,
    }
}

#[test]
fn parses_linux_proc_status_fields() {
    let sample = "\
Name:\tsoak
VmSize:\t  512000 kB
VmHWM:\t   64200 kB
VmRSS:\t   58120 kB
RssAnon:\t   41200 kB
Threads:\t1
";
    let parsed = parse_proc_status(sample);
    assert_eq!(parsed.vm_size_bytes, Some(512_000 * 1024));
    assert_eq!(parsed.hwm_bytes, Some(64_200 * 1024));
    assert_eq!(parsed.rss_bytes, Some(58_120 * 1024));
    assert_eq!(parsed.rss_anon_bytes, Some(41_200 * 1024));

    let bad = parse_proc_status("VmRSS:\tinvalid kB\nRssAnon:\t128 B\n");
    assert_eq!(bad.rss_bytes, None);
    assert_eq!(bad.rss_anon_bytes, Some(128));
    assert_eq!(bad.hwm_bytes, None);
}

#[test]
fn linear_slope_and_memory_series_summary() {
    // Exact linear growth of +10 KiB per 1,000 ticks => +100 KiB per 10,000 ticks.
    let points = vec![
        (1000, 1_000 * 1024),
        (2000, 1_010 * 1024),
        (3000, 1_020 * 1024),
        (4000, 1_030 * 1024),
    ];
    let slope = linear_slope_per_10k_ticks(&points);
    assert!((slope - 100.0 * 1024.0).abs() < 1e-6, "got slope={slope}");

    let summary = summarize_memory_series(&points).unwrap();
    assert_eq!(summary.baseline_bytes, 1_000 * 1024);
    assert_eq!(summary.final_bytes, 1_030 * 1024);
    assert_eq!(summary.growth_bytes, 30 * 1024);
    assert!((summary.growth_kib - 30.0).abs() < 1e-9);
    assert!((summary.slope_kib_per_10k_ticks - 100.0).abs() < 1e-6);

    // Shrinking series produces negative growth and negative slope.
    let shrinking = vec![(0, 500 * 1024), (5000, 450 * 1024), (10000, 400 * 1024)];
    let shrink_summary = summarize_memory_series(&shrinking).unwrap();
    assert_eq!(shrink_summary.growth_bytes, -100 * 1024);
    assert!((shrink_summary.slope_kib_per_10k_ticks + 100.0).abs() < 1e-6);
}

#[test]
fn threshold_evaluation_flags_regressions_and_unavailable_rss() {
    let make_series = |growth_kib: f64, slope_kib: f64| SeriesMemorySummary {
        baseline_bytes: 10 * 1024 * 1024,
        final_bytes: ((10.0 * 1024.0 + growth_kib) * 1024.0) as u64,
        min_bytes: 10 * 1024 * 1024,
        peak_bytes: ((10.0 * 1024.0 + growth_kib.max(0.0)) * 1024.0) as u64,
        growth_bytes: (growth_kib * 1024.0) as i64,
        growth_kib,
        peak_growth_bytes: (growth_kib.max(0.0) * 1024.0) as i64,
        peak_growth_kib: growth_kib.max(0.0),
        slope_bytes_per_10k_ticks: slope_kib * 1024.0,
        slope_kib_per_10k_ticks: slope_kib,
    };

    let mem = ModeMemorySummary {
        process_memory_source: "linux_proc_self_status".to_owned(),
        post_warmup_samples: 10,
        process_rss: Some(make_series(512.0, 256.0)),
        process_rss_anon: Some(make_series(512.0, 256.0)),
        process_hwm_final_bytes: Some(11 * 1024 * 1024),
        rust_heap_live: make_series(128.0, 64.0),
        measured_alloc_calls: 100,
        measured_dealloc_calls: 98,
        measured_realloc_calls: 5,
        measured_allocated_bytes: 1024 * 1024,
        measured_deallocated_bytes: 896 * 1024,
        measured_allocated_bytes_per_tick: 1024.0,
    };

    let mut loose = base_options(1000, 200);
    loose.max_rss_growth_kib = Some(1024);
    loose.max_rss_slope_kib_per_10k = Some(512.0);
    loose.max_rust_heap_growth_kib = Some(256);
    loose.max_rust_heap_slope_kib_per_10k = Some(128.0);
    assert!(evaluate_mode_thresholds("2d", &mem, &loose).is_empty());

    let mut tight = base_options(1000, 200);
    tight.max_rss_growth_kib = Some(256);
    tight.max_rss_slope_kib_per_10k = Some(128.0);
    tight.max_rust_heap_growth_kib = Some(64);
    tight.max_rust_heap_slope_kib_per_10k = Some(32.0);
    let failures = evaluate_mode_thresholds("3d", &mem, &tight);
    assert_eq!(
        failures.len(),
        4,
        "expected all 4 threshold failures: {failures:?}"
    );

    let mut no_rss_mem = mem;
    no_rss_mem.process_rss = None;
    let mut rss_gate = base_options(1000, 200);
    rss_gate.max_rss_growth_kib = Some(4096);
    let unavailable = evaluate_mode_thresholds("2d", &no_rss_mem, &rss_gate);
    assert_eq!(unavailable.len(), 1);
    assert!(unavailable[0].contains("unavailable"));
}

#[test]
fn rejects_invalid_warmup_configuration() {
    let bad = base_options(100, 100);
    assert!(run_soak(&bad).is_err());
    let worse = base_options(100, 150);
    assert!(run_soak(&worse).is_err());
}

#[test]
fn bounded_2d_and_3d_soak_exercises_scene_lifecycle_and_real_memory_samples() {
    let dir = tempfile::tempdir().unwrap();
    let json_out = dir.path().join("soak-report.json");
    let mut opts = base_options(240, 60);
    opts.json_out = Some(json_out.clone());

    let report = run_soak(&opts).expect("bounded 2D/3D soak should pass");
    assert!(report.passed, "failures: {:?}", report.failures);
    assert_eq!(report.schema_version, 1);
    assert_eq!(report.modes.len(), 2);

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&json_out).unwrap()).unwrap();
    assert_eq!(saved["schema_version"], 1);
    assert_eq!(saved["passed"], true);

    for (mode_report, expected_mode) in report.modes.iter().zip(["2d", "3d"]) {
        assert_eq!(mode_report.mode, expected_mode);
        assert!(mode_report.passed);
        assert_eq!(mode_report.ticks, 240);
        assert_eq!(mode_report.warmup_ticks, 60);
        assert_eq!(mode_report.measured_ticks, 180);
        assert!(
            mode_report.lifecycle.transitions >= 6,
            "{expected_mode} expected repeated scene transitions, got {}",
            mode_report.lifecycle.transitions
        );
        assert_eq!(
            mode_report.lifecycle.persistent_visits,
            mode_report.lifecycle.transitions
        );
        assert!(mode_report.lifecycle.total_collisions > 0);
        assert!(mode_report.lifecycle.pool_acquires > 0);
        assert!(mode_report.lifecycle.pool_releases > 0);
        assert!(mode_report.lifecycle.render_snapshots_taken > 0);
        assert!(mode_report.lifecycle.drained_audio_events > 0);
        assert!(mode_report.lifecycle.max_entity_count <= 48);

        assert!(mode_report.samples.len() >= 7);
        assert_eq!(mode_report.samples[0].phase, "warmup_end");
        assert_eq!(mode_report.samples[0].tick, 60);
        assert_eq!(mode_report.samples.last().unwrap().tick, 240);

        let visited: BTreeSet<&str> = mode_report
            .samples
            .iter()
            .map(|s| s.scene_name.as_ref())
            .collect();
        let expected_a = format!("soak-{expected_mode}-stage-a");
        let expected_b = format!("soak-{expected_mode}-stage-b");
        assert!(
            visited.contains(expected_a.as_str()) && visited.contains(expected_b.as_str()),
            "{expected_mode} expected both stages visited, got {visited:?}"
        );

        assert!(mode_report.memory.measured_allocated_bytes > 0);
        assert!(mode_report.memory.rust_heap_live.baseline_bytes > 0);
        assert!(mode_report.timing.measured_ticks_per_sec > 0.0);

        if cfg!(target_os = "linux") {
            let rss = mode_report
                .memory
                .process_rss
                .as_ref()
                .expect("Linux soak must capture /proc/self/status VmRSS");
            assert!(rss.baseline_bytes > 0);
            assert!(rss.final_bytes > 0);
            let anon = mode_report
                .memory
                .process_rss_anon
                .as_ref()
                .expect("Linux soak must capture RssAnon");
            assert!(anon.baseline_bytes > 0);
        }
    }
}
