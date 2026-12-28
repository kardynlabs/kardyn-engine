use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(dir: &Path, args: &[&str], ok: bool) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(dir)
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), ok, "{args:?}: {output:?}");
    output
}

fn json(dir: &Path, args: &[&str], ok: bool) -> Value {
    serde_json::from_slice(&invoke(dir, args, ok).stdout).unwrap()
}

#[test]
fn project_issues_survive_graph_failure_and_do_not_edit_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let check = ["doctor", "--json"];
    let missing = json(dir, &check, false);
    assert_eq!(missing["findings"][0]["code"], "entry.unavailable");
    assert_eq!(missing["sdk"], "unchecked");
    fs::write(
        dir.join("scene.toml"),
        "[scene]\nname='test'\n[[scripts]]\npath='missing.ts'",
    )
    .unwrap();
    fs::write(dir.join("kardyn.project"), "broken").unwrap();
    let report = json(dir, &check, false);
    let codes: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["project.invalid", "sdk.review", "graph.invalid"]);
    assert_eq!(report["ok"], false);
    assert!(report["target_validation"].is_null());
    assert_eq!(
        fs::read_to_string(dir.join("kardyn.project")).unwrap(),
        "broken"
    );
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn sdk_and_upgrade_checks_leave_custom_files_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("game");
    invoke(
        tmp.path(),
        &["init", "game", "--template", "signal-drift"],
        true,
    );
    let types = dir.join("sdk/kardyn.d.ts");
    let sdk = invoke(&dir, &["sdk"], true).stdout;
    assert_eq!(sdk, fs::read(&types).unwrap());
    let project = dir.join("kardyn.project");
    let id = fs::read(&project).unwrap();
    let before = json(&dir, &["doctor", "--target", "web", "--json"], true);
    assert_eq!(before["schema_version"], 1);
    assert_eq!(before["sdk"], "current");
    assert_eq!(before["findings"][0]["code"], "project.legacy");
    assert_eq!(before["target_validation"]["compatible"], true);
    assert_eq!(before["scenes"], 3);
    let preview = json(&dir, &["upgrade", "--json", "--check"], false);
    assert_eq!(preview["status"], "preview");
    invoke(&dir, &["upgrade", "--check", "--apply"], false);
    assert_eq!(fs::read(&project).unwrap(), id);
    assert!(!dir.join("kardyn.project.bak").exists());
    fs::write(&types, "export type Custom = string;").unwrap();
    invoke(&dir, &["upgrade", "--apply"], true);
    let current = json(&dir, &["upgrade", "--json", "--check"], true);
    assert_eq!(current["project_id"], preview["project_id"]);
    assert_eq!(fs::read(dir.join("kardyn.project.bak")).unwrap(), id);
    let after = json(&dir, &["doctor", "--json"], true);
    assert_eq!(after["sdk"], "different");
    assert_eq!(after["project"]["schema_version"], 1);
    assert_eq!(after["findings"][0]["severity"], "warning");
    assert_eq!(
        fs::read_to_string(&types).unwrap(),
        "export type Custom = string;"
    );
}

#[test]
fn desktop_project_keeps_web_debug_locations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let desktop = json(&root, &["doctor", "--json"], true);
    assert_eq!(desktop["ok"], true);
    let web = json(&root, &["doctor", "--target", "web", "--json"], false);
    let validation = json(
        &root,
        &["validate", ".", "--target", "web", "--json"],
        false,
    );
    assert_eq!(web["target_validation"], validation["target_validation"]);
    assert_eq!(web["ok"], false);
    assert!(web["target_validation"]["error_count"].as_u64().unwrap() > 0);
    let text = invoke(&root, &["doctor", "--target", "web"], false);
    assert!(String::from_utf8_lossy(&text.stdout).contains("world.setTrail"));
}

#[test]
fn streamed_replay_matches_individual_filtered_inspections() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let base = [
        "inspect",
        "scene.toml",
        "--replay",
        "replay.json",
        "--entity",
        "courier",
        "--ticks",
    ];
    let output = invoke(&dir, &[&base[..], &["65", "--every", "30"]].concat(), true);
    let checkpoints: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(checkpoints.len(), 4);
    for (sample, tick) in checkpoints.iter().zip([0, 30, 60, 65]) {
        let expected = json(
            &dir,
            &[&base[..], &[tick.to_string().as_str()]].concat(),
            true,
        );
        assert_eq!(sample["elapsed_ticks"], tick);
        assert_eq!(sample["snapshot"], expected);
    }
}

#[test]
fn trace_requires_a_positive_interval_and_finite_endpoint() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/signal-drift");
    invoke(&dir, &["inspect", "scene.toml", "--every", "1"], false);
    invoke(
        &dir,
        &["inspect", "scene.toml", "--ticks", "12", "--every", "0"],
        false,
    );
    let start = json(
        &dir,
        &["inspect", "scene.toml", "--ticks", "0", "--every", "1"],
        true,
    );
    assert_eq!(start["elapsed_ticks"], 0);
    assert_eq!(
        start["snapshot"],
        json(&dir, &["inspect", "scene.toml"], true)
    );
}

#[test]
fn trace_continues_through_signal_drift_scene_changes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/signal-drift");
    let args = [
        "inspect",
        "scene.toml",
        "--replay",
        "replay.json",
        "--compact",
        "--ticks",
        "420",
    ];
    let result = invoke(&dir, &[&args[..], &["--every", "150"]].concat(), true);
    let checkpoints: Vec<Value> = std::str::from_utf8(&result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(checkpoints.len(), 4);
    for (sample, tick) in checkpoints.iter().zip([0, 150, 300, 420]) {
        assert_eq!(sample["elapsed_ticks"], tick);
        assert_eq!(sample["snapshot"]["tick"], tick);
    }
    assert_ne!(
        checkpoints[0]["snapshot"]["entities"],
        checkpoints[1]["snapshot"]["entities"]
    );
    assert_eq!(checkpoints[3]["snapshot"], json(&dir, &args, true));
}
