use serde_json::Value;
use std::{fs, path::Path, process::Command};

const ID: &str = "a61c7340-d84b-4b28-9f1f-1ffcb1cf7ae2";
const SCENE: &str = "[scene]\nname='compat'\nmode='2d'\n";

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("scene.toml"), SCENE).unwrap();
    fs::write(root.join("kardyn.project"), format!("{ID}\r\n")).unwrap();
    fs::create_dir(root.join(".kardyn-saves")).unwrap();
    fs::write(root.join(".kardyn-saves/slot.json"), "preserve").unwrap();
    dir
}

fn cli(root: &Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .env("KARDYN_TELEMETRY", "0")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), success, "{args:?} {output:?}");
    String::from_utf8(if success {
        output.stdout
    } else {
        output.stderr
    })
    .unwrap()
}

#[test]
fn migration_is_explicit_preserves_identity_and_is_idempotent() {
    let fixture = project();
    let root = fixture.path();
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let original = read("kardyn.project");
    let preview = cli(root, &["upgrade", "--json"], true);
    assert_eq!(
        serde_json::from_str::<Value>(&preview).unwrap()["status"],
        "preview"
    );
    assert_eq!(read("kardyn.project"), original);
    assert!(!root.join("kardyn.project.bak").exists());
    let upgrade = cli(root, &["upgrade", "scene.toml", "--apply", "--json"], true);
    let report: Value = serde_json::from_str(&upgrade).unwrap();
    assert_eq!(report["status"], "upgraded");
    assert_eq!(report["from_version"], 0);
    assert_eq!(report["to_version"], 1);
    let upgraded = read("kardyn.project");
    assert_eq!(
        serde_json::from_str::<Value>(&upgraded).unwrap(),
        serde_json::json!({"schema_version":1, "project_id": ID})
    );
    assert_eq!(cli(root, &["project-id"], true).trim(), ID);
    let graph = cli(root, &["validate", ".", "--json"], true);
    assert_eq!(
        serde_json::from_str::<Value>(&graph).unwrap()["project_id"],
        ID
    );
    assert!(cli(root, &["upgrade", ".", "--apply"], true).contains("Already"));
    assert_eq!(read("kardyn.project"), upgraded);
    assert_eq!(read("kardyn.project.bak"), original);
    assert_eq!(read("scene.toml"), SCENE);
    assert_eq!(read(".kardyn-saves/slot.json"), "preserve");
}

#[test]
fn existing_backup_and_invalid_dependencies_prevent_writes() {
    let fixture = project();
    let root = fixture.path();
    let path = root.join("kardyn.project");
    let backup = root.join("kardyn.project.bak");
    let original = fs::read(&path).unwrap();
    fs::write(&backup, "old backup").unwrap();
    assert!(cli(root, &["upgrade", "--apply"], false).contains("kardyn.project.bak"));
    assert_eq!(fs::read(&backup).unwrap(), b"old backup");
    fs::remove_file(&backup).unwrap();
    fs::write(
        root.join("scene.toml"),
        format!("{SCENE}[[scripts]]\npath='missing.ts'"),
    )
    .unwrap();
    cli(root, &["upgrade", "--apply"], false);
    assert_eq!(fs::read(path).unwrap(), original);
    assert!(!backup.exists());
}

#[test]
fn future_formats_are_rejected_before_gameplay_and_migration() {
    let fixture = project();
    let root = fixture.path();
    let path = root.join("kardyn.project");
    let scene = root.join("scene.toml");
    fs::write(&scene, format!("{SCENE}schema_version = 1")).unwrap();
    cli(root, &["validate", "."], true);
    fs::write(&scene, format!("{SCENE}schema_version = 2")).unwrap();
    for args in [
        &["upgrade", "--apply"][..],
        &["run", "scene.toml", "--ticks", "1"],
        &["validate", "."],
    ] {
        assert!(cli(root, args, false).contains("unsupported scene schema_version"));
    }
    fs::write(&scene, SCENE).unwrap();
    for value in [
        format!(r#"{{"schema_version":2,"project_id":"{ID}"}}"#),
        format!(r#"{{"schema_version":1,"project_id":"{ID}","extra":true}}"#),
        r#"{"schema_version":1,"project_id":"00000000-0000-0000-0000-000000000000"}"#.into(),
    ] {
        fs::write(&path, &value).unwrap();
        for args in [
            &["upgrade", "--apply"][..],
            &["run", "scene.toml", "--ticks", "1"],
            &["validate", "."],
            &["export", "--web", ".", "--out", "web"],
        ] {
            cli(root, args, false);
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), value);
    }
    assert!(!root.join("kardyn.project.bak").exists());
    assert!(!root.join("web").exists());
    assert_eq!(
        fs::read(root.join(".kardyn-saves/slot.json")).unwrap(),
        b"preserve"
    );
}

#[test]
fn exported_progress_survives_metadata_upgrade() {
    let fixture = project();
    let root = fixture.path();
    fs::write(
        root.join("scene.toml"),
        format!("{SCENE}[[scripts]]\npath='save.ts'"),
    )
    .unwrap();
    fs::write(
        root.join("save.ts"),
        r#"
export function onInit(world) {
    if (world.loadSlot("progress") && world.state.get("level") === 7) {
        world.log("resumed level seven");
    } else {
        world.state.set("level", 7);
        if (!world.saveSlot("progress")) throw Error("save failed");
        world.log("saved level seven");
    }
}
"#,
    )
    .unwrap();
    let launch = |out: &str| {
        cli(root, &["export", "--native", ".", "--out", out], true);
        let output = Command::new(
            root.join(out)
                .join(format!("game{}", std::env::consts::EXE_SUFFIX)),
        )
        .args(["--headless", "--ticks", "1"])
        .env("KARDYN_GAME_DATA_HOME", root.join("data"))
        .env("KARDYN_TELEMETRY", "0")
        .current_dir(root)
        .output()
        .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(launch("before").contains("saved level seven"));
    cli(root, &["upgrade", "--apply"], true);
    assert!(launch("after").contains("resumed level seven"));
}

#[test]
fn upgrade_does_not_assign_a_new_identity_to_a_project_without_one() {
    let fixture = project();
    let root = fixture.path();
    let path = root.join("kardyn.project");
    fs::remove_file(&path).unwrap();
    assert!(cli(root, &["upgrade", "--apply"], false).contains("expected kardyn.project"));
    assert!(!path.exists());
    assert!(!root.join("kardyn.project.bak").exists());
}

#[cfg(unix)]
#[test]
fn upgrade_rejects_symlinks_including_the_backup() {
    use std::os::unix::fs::symlink;
    let fixture = project();
    let root = fixture.path();
    let path = root.join("kardyn.project");
    let backup = root.join("kardyn.project.bak");
    let elsewhere = root.join("external");
    fs::rename(&path, &elsewhere).unwrap();
    symlink(&elsewhere, &path).unwrap();
    cli(root, &["upgrade", "--apply"], false);
    assert!(path.is_symlink());
    fs::remove_file(&path).unwrap();
    fs::rename(&elsewhere, &path).unwrap();
    symlink(&elsewhere, &backup).unwrap();
    cli(root, &["upgrade", "--apply"], false);
    assert!(backup.is_symlink());
    assert!(!elsewhere.exists());
    assert_eq!(fs::read_to_string(&path).unwrap().trim(), ID);
}

#[test]
fn json_entry_and_linked_scenes_check_versions_before_migrating() {
    let fixture = project();
    let root = fixture.path();
    let entry = root.join("start.json");
    fs::write(
        &entry,
        r#"{"scene":{"name":"Entry","mode":"2d","schema_version":1,"scenes":["scene.toml"]}}"#,
    )
    .unwrap();
    cli(root, &["upgrade", "start.json"], true);
    fs::write(
        root.join("scene.toml"),
        format!("{SCENE}schema_version = 3"),
    )
    .unwrap();
    assert!(
        cli(root, &["upgrade", "start.json", "--apply"], false)
            .contains("unsupported scene schema_version 3")
    );
    for version in ["0", "null", "1.5", "\"1\"", "2"] {
        fs::write(
            &entry,
            format!(r#"{{"scene":{{"name":"Entry","mode":"2d","schema_version":{version}}}}}"#),
        )
        .unwrap();
        cli(root, &["upgrade", "start.json", "--apply"], false);
    }
    assert!(!root.join("kardyn.project.bak").exists());
    assert_eq!(
        fs::read_to_string(root.join("kardyn.project"))
            .unwrap()
            .trim(),
        ID
    );
}

#[cfg(unix)]
#[test]
fn native_export_must_not_replace_the_only_metadata_backup() {
    let fixture = project();
    let root = fixture.path();
    cli(root, &["upgrade", "--apply"], true);
    let backup = root.join("kardyn.project.bak");
    let original = fs::read(&backup).unwrap();
    let error = cli(
        root,
        &[
            "export",
            "--native",
            ".",
            "--out",
            ".",
            "--name",
            "kardyn.project.bak",
            "--force",
        ],
        false,
    );
    assert!(error.contains("would overwrite a project file"), "{error}");
    assert_eq!(fs::read(backup).unwrap(), original);
}

// GitHub's desktop jobs run this against the matching published binary.
// Keep local cargo test runs offline unless a baseline is explicitly provided.
#[cfg(all(
    target_arch = "x86_64",
    any(target_os = "windows", target_os = "linux")
))]
#[test]
fn published_game_and_saves_survive_a_native_upgrade() {
    check_baseline("0.29.0", "KARDYN_UPGRADE_BASELINE");
    check_baseline("1.0.0-beta", "KARDYN_UPGRADE_BETA");
    check_baseline("1.0.0-rc", "KARDYN_UPGRADE_RC");
}

#[cfg(all(
    target_arch = "x86_64",
    any(target_os = "windows", target_os = "linux")
))]
fn check_baseline(version: &str, variable: &str) {
    let baseline = std::env::var_os(variable);
    if baseline.is_none() && std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let mut cmd = Command::new(python);
    cmd.arg(root.join("scripts/check-upgrade.py"))
        .arg("--baseline-version")
        .arg(version)
        .arg("--candidate")
        .arg(env!("CARGO_BIN_EXE_kardyn"))
        .arg("--negative");
    if let Some(path) = baseline {
        cmd.arg("--baseline").arg(path);
    } else {
        cmd.arg("--published");
    }
    assert!(
        cmd.status()
            .expect("run published upgrade checks")
            .success()
    );
}
