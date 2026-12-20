use std::fs;
use std::path::Path;
use std::process::Command;

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("scene.toml"),
        r#"
[scene]
mode = "2d"
name = "fixture"
[[entities]]
name = "box"
[[scripts]]
path = "start.ts"
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("start.ts"),
        r#"
export function onInit(w) {
    const loaded = w.loadSlot("progress");
    w.log(loaded && w.state.get("checkpoint") === 42 ? "resume" : "fresh");
    w.state.set("checkpoint", 42);
    w.log(w.saveSlot("progress") ? "saved" : "failed");
    w.log(w.loadSlot("progress") ? "loaded" : "empty");
}
"#,
    )
    .unwrap();
    dir
}

fn cli(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kardyn"));
    cmd.current_dir(dir).env("KARDYN_TELEMETRY", "0");
    cmd
}

fn success(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{command:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn tools_neither_read_nor_replace_player_progress() {
    let dir = fixture();
    let root = dir.path();
    let slot = root.join(".kardyn-saves/progress.json");
    fs::create_dir(slot.parent().unwrap()).unwrap();
    let original = r#"{"progress":"keep"}"#;
    fs::write(&slot, original).unwrap();
    for args in [
        &["inspect", "scene.toml"][..],
        &["profile", "scene.toml", "--ticks", "1"],
        &["package", "--verify", "scene.toml", "--out", "bundle"],
        &["export", "--native", "scene.toml", "--out", "native"],
    ] {
        let output = success(cli(root).args(args));
        if args[0] == "inspect" {
            assert!(
                output.contains("fresh") && output.contains("loaded"),
                "{output}"
            );
        }
        assert_eq!(fs::read_to_string(&slot).unwrap(), original, "{args:?}");
    }
}

#[test]
fn failed_save_does_not_create_an_in_memory_slot() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join(".kardyn-saves/progress.json");
    fs::create_dir_all(&path).unwrap();
    let output = success(cli(root).args(["run", "scene.toml", "--ticks", "1"]));
    assert!(
        output.contains("[script] failed") && output.contains("[script] empty"),
        "{output}"
    );
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn exported_game_keeps_progress_across_cache_replacement_and_rebuilds() {
    let dir = fixture();
    let root = dir.path();
    let id = "a61c7340-d84b-4b28-9f1f-1ffcb1cf7ae2";
    fs::write(root.join("kardyn.project"), id).unwrap();
    let cache = root.join("cache");
    fs::create_dir(&cache).unwrap();
    let launch = |game: &str| {
        success(
            Command::new(root.join(format!("{game}{}", std::env::consts::EXE_SUFFIX)))
                .current_dir(root)
                .env("TMPDIR", &cache)
                .env("TMP", &cache)
                .env("TEMP", &cache)
                .env("KARDYN_GAME_DATA_HOME", root.join("data"))
                .env("KARDYN_TELEMETRY", "0")
                .args(["--headless", "--ticks", "1"]),
        )
    };
    success(cli(root).args(["export", "--native", "scene.toml", "--out", "first"]));
    assert!(launch("first/game").contains("[script] fresh"));
    assert!(
        root.join("data/kardyn/games")
            .join(id)
            .join("saves/progress.json")
            .is_file()
    );
    assert!(launch("first/game").contains("[script] resume"));
    assert!(fs::read_dir(&cache).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("kardyn-app-")
    }));
    fs::remove_dir_all(&cache).unwrap();
    fs::create_dir(&cache).unwrap();
    assert!(launch("first/game").contains("[script] resume"));
    let script = root.join("start.ts");
    fs::write(
        &script,
        fs::read_to_string(&script).unwrap() + "\n// second build\n",
    )
    .unwrap();
    success(cli(root).args(["export", "--native", "scene.toml", "--out", "second"]));
    assert!(launch("second/game").contains("[script] resume"));
    fs::write(
        root.join("kardyn.project"),
        uuid::Uuid::new_v4().to_string(),
    )
    .unwrap();
    success(cli(root).args(["export", "--native", "scene.toml", "--out", "other"]));
    assert!(launch("other/game").contains("[script] fresh"));
    assert!(launch("first/game").contains("[script] resume"));
}

#[test]
fn force_preserves_previous_package_on_invalid_asset_and_source_overlap() {
    let dir = fixture();
    let root = dir.path();
    let old = root.join("previous");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("original.txt"), "original").unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    for (texture, expected) in [
        ("folder", "regular asset"),
        ("previous/original.txt", "source asset"),
    ] {
        fs::write(
            root.join("scene.toml"),
            format!(
                r#"
[scene]
mode = "2d"
name = "fixture"
[[entities]]
name = "box"
[entities.render]
primitive = "sprite"
texture = "{texture}"
"#
            ),
        )
        .unwrap();
        let out = cli(root)
            .args(["package", "scene.toml", "--out", "previous", "--force"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && error.contains(expected), "{error}");
        assert_eq!(
            fs::read_to_string(old.join("original.txt")).unwrap(),
            "original"
        );
    }
}
