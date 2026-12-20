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
