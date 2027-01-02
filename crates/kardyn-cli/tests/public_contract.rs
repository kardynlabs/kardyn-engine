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
        "1d0d6034a4e9b1e450a659df6eb0a5274128b81f6876928218988e2ef937f09c",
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

#[test]
fn desktop_rendering_options_are_visible_in_inspect_and_preserve_legacy_defaults() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let scene = "[scene]\nname='mirror'\nmode='3d'\n[[scripts]]\npath='camera.ts'\n";
    let plane =
        "[lighting.planar_reflection]\ncenter=[0,0,0]\nhalf_extents=[4,0.05,4]\nstrength=0.75\n";
    let inspect = || -> Value {
        serde_json::from_str(&run(root, &["inspect", "scene.toml", "--ticks", "2"], true)).unwrap()
    };
    std::fs::write(root.join("scene.toml"), scene).unwrap();
    std::fs::write(
        root.join("camera.ts"),
        "export function onFixedUpdate(w) { w.ui.panel(0,0,0.3,0.2); }",
    )
    .unwrap();
    let legacy = inspect();
    assert!(legacy["lighting"].get("planar_reflection").is_none());
    assert!(legacy["hud"][0].get("roundness").is_none());
    assert_eq!(legacy["hud"][0]["border_px"], 2.0);

    std::fs::write(root.join("scene.toml"), format!("{scene}{plane}")).unwrap();
    std::fs::write(
        root.join("camera.ts"),
        r#"
        export function onFixedUpdate(w) {
            w.setCameraFov?.(42);
            w.ui.panel(0,0,0.3,0.2,[0,0,0,1],[1,1,1,1],2,0.25);
        }
    "#,
    )
    .unwrap();
    let styled = inspect();
    assert_eq!(styled["lighting"]["planar_reflection"]["strength"], 0.75);
    assert_eq!(styled["camera"]["fov_deg"], 42.0);
    assert_eq!(styled["camera"]["position"], legacy["camera"]["position"]);
    assert_eq!(styled["hud"][0]["roundness"], 0.25);
    assert_eq!(styled, inspect());
}
