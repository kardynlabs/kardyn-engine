//! Run real commands as a consumer would. The beta baseline is provisional.
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn run(dir: &Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(dir)
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), success, "{args:?}: {output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

fn report(dir: &Path, args: &[&str], success: bool) -> Value {
    let data: Value = serde_json::from_str(&run(dir, args, success)).unwrap();
    assert_eq!(data["schema_version"], 1, "{args:?}");
    data
}

#[test]
fn sdk_matches_the_reviewed_declarations_and_starter() {
    let tmp = tempfile::tempdir().unwrap();
    let sdk = run(tmp.path(), &["sdk"], true);
    // Include annotations, overloads and referenced types, including experimental APIs.
    // Compare with the previous declarations before accepting a new digest.
    assert_eq!(
        hex::encode(digest(&SHA256, sdk.as_bytes())),
        "ebc6b968feb17e75128e443c37a09706ab9e4337642404ca9c9d8860ad02496a",
        "review sdk/kardyn.d.ts for changes to the TypeScript contract"
    );
    assert_eq!(
        sdk,
        include_str!("../../../sdk/kardyn.d.ts").replace("\r\n", "\n")
    );
    for template in ["signal-drift", "third-person-3d"] {
        run(
            tmp.path(),
            &["init", template, "--template", template],
            true,
        );
        let path = tmp.path().join(template).join("sdk/kardyn.d.ts");
        assert_eq!(
            sdk,
            std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
        );
    }
}

#[test]
fn project_reports_and_replay_stream_keep_their_public_shapes() {
    let tmp = tempfile::tempdir().unwrap();
    run(
        tmp.path(),
        &["init", "game", "--template", "signal-drift"],
        true,
    );
    let game = tmp.path().join("game");
    let uuid = run(&game, &["project-id"], true);
    let id = uuid.trim();
    uuid::Uuid::parse_str(id).unwrap();
    // Exercise the legacy path even when a future starter writes current metadata.
    std::fs::write(game.join("kardyn.project"), id).unwrap();
    for (args, success, status, from, backup) in [
        (
            vec!["upgrade", "--check", "--json"],
            false,
            "preview",
            0,
            None,
        ),
        (
            vec!["upgrade", "--apply", "--json"],
            true,
            "upgraded",
            0,
            Some("kardyn.project.bak"),
        ),
        (
            vec!["upgrade", "--check", "--json"],
            true,
            "current",
            1,
            None,
        ),
    ] {
        let upgrade = report(&game, &args, success);
        assert_eq!(upgrade["project_id"], id);
        assert_eq!(upgrade["from_version"], from);
        assert_eq!(upgrade["to_version"], 1);
        assert_eq!(upgrade["status"], status);
        assert_eq!(upgrade.get("backup"), Some(&json!(backup)));
    }
    let doctor = report(&game, &["doctor", "--json"], true);
    assert_eq!(doctor["ok"], true);
    assert_eq!(doctor["engine_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doctor["project"]["project_id"], id);
    assert_eq!(doctor["project"]["schema_version"], 1);
    assert_eq!(doctor["sdk"], "current");
    assert_eq!(doctor["findings"], json!([]));
    let validation = report(
        &game,
        &["validate", "scene.toml", "--target", "desktop", "--json"],
        true,
    );
    assert_eq!(validation["entry_scene"], "scene.toml");
    assert_eq!(validation["project_id"], id);
    let entry = &validation["files"]["scene.toml"];
    assert!(entry["bytes"].as_u64().unwrap() > 0);
    assert_eq!(entry["sha256"].as_str().unwrap().len(), 64);
    assert!(entry["dependencies"].is_array());
    for result in [doctor, validation] {
        assert_eq!(result["target"], "desktop");
        let target = &result["target_validation"];
        assert_eq!(target["target"], "desktop");
        assert_eq!(target["compatible"], true);
        assert_eq!(target["error_count"], 0);
        assert_eq!(target["diagnostics"], json!([]));
    }
    let trace = run(
        &game,
        &[
            "inspect",
            "scene.toml",
            "--replay",
            "replay.json",
            "--ticks",
            "121",
            "--every",
            "60",
            "--compact",
        ],
        true,
    );
    let ticks: Vec<_> = trace
        .lines()
        .map(|line| {
            let row: Value = serde_json::from_str(line).unwrap();
            let state = &row["snapshot"];
            assert!(state["scene_name"].is_string());
            assert!(state["tick"].is_u64());
            assert!(state["entities"].is_array());
            assert!(state["state"].is_object());
            row["elapsed_ticks"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(ticks, [0, 60, 120, 121]);
}
