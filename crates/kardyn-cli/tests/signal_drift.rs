use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};

fn cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(cwd)
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap()
}

fn success(cwd: &Path, args: &[&str]) -> String {
    let out = cli(cwd, args);
    assert!(
        out.status.success(),
        "{args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn signal_drift_end_to_end_validate_replay_package_and_exports() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let project = repo.join("examples/signal-drift");
    let replay = project.join("replay.json");
    let temp = tempfile::tempdir().unwrap();

    // 1. Validate dependency graph and transitive consumers of shared.ts.
    let report: Value = serde_json::from_str(&success(
        &repo,
        &[
            "validate",
            project.to_str().unwrap(),
            "--json",
            "--affected-by",
            "shared.ts",
        ],
    ))
    .unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["entry_scene"], "scene.toml");
    assert_eq!(
        report["affected"],
        json!([
            "arena.toml",
            "arena.ts",
            "scene.toml",
            "summary.toml",
            "summary.ts",
            "title.ts"
        ])
    );

    // 2. Deterministic headless replay across title -> arena -> summary.
    let test_out = success(
        &repo,
        &[
            "test",
            "--headless",
            project.join("scene.toml").to_str().unwrap(),
            "--replay",
            replay.to_str().unwrap(),
        ],
    );
    assert!(test_out.contains("PASS"));
    assert!(test_out.contains("deterministic=true"));
    assert!(test_out.contains("signal-drift-summary"));

    // 3. Inspect final state on summary scene.
    let inspected: Value = serde_json::from_str(&success(
        &repo,
        &[
            "inspect",
            project.join("scene.toml").to_str().unwrap(),
            "--ticks",
            "420",
            "--replay",
            replay.to_str().unwrap(),
        ],
    ))
    .unwrap();
    let hud_texts: Vec<&str> = inspected["hud"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect();
    assert!(
        hud_texts.contains(&"SIGNAL LOCKED"),
        "expected SIGNAL LOCKED in HUD: {hud_texts:?}"
    );
    assert!(
        hud_texts
            .iter()
            .any(|text| text.starts_with("Score: ") && *text != "Score: 0"),
        "expected nonzero Score in HUD: {hud_texts:?}"
    );

    // 4. Package with determinism check and verify manifest.
    let bundle = temp.path().join("bundle");
    success(
        &repo,
        &[
            "package",
            project.to_str().unwrap(),
            "--out",
            bundle.to_str().unwrap(),
            "--replay",
            replay.to_str().unwrap(),
            "--verify",
        ],
    );
    success(&repo, &["verify", bundle.to_str().unwrap()]);

    // 5. Export standalone native binary and run the full replay headlessly.
    let native_dir = temp.path().join("native");
    success(
        &repo,
        &[
            "export",
            "--native",
            project.to_str().unwrap(),
            "--out",
            native_dir.to_str().unwrap(),
            "--name",
            "signal-drift",
        ],
    );
    let binary = native_dir.join(if cfg!(windows) {
        "signal-drift.exe"
    } else {
        "signal-drift"
    });
    let native_run = Command::new(&binary)
        .env("KARDYN_TELEMETRY", "0")
        .env("KARDYN_GAME_DATA_HOME", temp.path().join("data-home"))
        .args([
            "--headless",
            "--ticks",
            "420",
            "--replay",
            replay.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        native_run.status.success(),
        "native run failed: {}",
        String::from_utf8_lossy(&native_run.stderr)
    );

    // 6. Export browser bundle and verify all scenes and transpiled scripts are present.
    let web_dir = temp.path().join("web");
    success(
        &repo,
        &[
            "export",
            "--web",
            project.to_str().unwrap(),
            "--out",
            web_dir.to_str().unwrap(),
        ],
    );
    for expected in [
        "index.html",
        "manifest.json",
        "scene.json",
        "kardyn.js",
        "assets/scene.json",
        "assets/arena.json",
        "assets/summary.json",
        "assets/title.js",
        "assets/arena.js",
        "assets/summary.js",
        "assets/shared.js",
    ] {
        assert!(
            web_dir.join(expected).is_file(),
            "missing exported web file: {expected}"
        );
    }
}
