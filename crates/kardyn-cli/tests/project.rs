use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn invoke(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(dir)
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap()
}

fn success(dir: &Path, args: &[&str]) -> String {
    let out = invoke(dir, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn invalid(dir: &Path, fragments: &[&str]) {
    let out = invoke(dir, &["validate", ".", "--json"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    for fragment in fragments {
        assert!(
            stderr.contains(fragment),
            "expected '{fragment}' in {stderr}"
        );
    }
}

#[test]
fn cycles_and_transitive_imports_are_portable_and_skip_gameplay_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("rooms")).unwrap();
    fs::write(
        root.join("scene.toml"),
        r#"
[scene]
name="start"
mode="2d"
scenes=["rooms/b.json", "rooms/b.json"]
[[scripts]]
path="start.ts"
"#,
    )
    .unwrap();
    fs::write(
        root.join("rooms/b.json"),
        r#"{
        "scene":{"name":"b","mode":"3d","scenes":["../scene.toml"]},
        "scripts":[{"path":"room.ts"}]
    }"#,
    )
    .unwrap();
    fs::write(
        root.join("start.ts"),
        "export function onInit(w) { w.saveSlot('checkpoint'); }",
    )
    .unwrap();
    fs::write(
        root.join("rooms/room.ts"),
        r#"
import {n} from "./helper";
export function onInit() { throw new Error("requires previous scene " + n); }
"#,
    )
    .unwrap();
    fs::write(
        root.join("rooms/helper.ts"),
        "export {n} from '../shared.js';",
    )
    .unwrap();
    fs::write(root.join("shared.js"), "export const n = 1;").unwrap();
    let args = ["validate", ".", "--json", "--affected-by", "shared.js"];
    let first = success(root, &args);
    assert_eq!(first, success(root, &args));
    assert!(!first.contains(&*root.to_string_lossy()));
    let parsed: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["files"].as_object().unwrap().len(), 6);
    assert_eq!(
        parsed["files"]["rooms/b.json"]["dependencies"],
        json!(["rooms/room.ts", "scene.toml"])
    );
    assert_eq!(
        parsed["files"]["rooms/helper.ts"]["dependencies"],
        json!(["shared.js"])
    );
    assert_eq!(
        parsed["affected"],
        json!([
            "rooms/b.json",
            "rooms/helper.ts",
            "rooms/room.ts",
            "scene.toml"
        ])
    );
    assert!(!root.join(".kardyn-saves").exists());
    assert!(!root.join("kardyn.project").exists());

    success(root, &["package", "scene.toml", "--out", "bundle"]);
    assert_eq!(first, success(&root.join("bundle"), &args));
    fs::write(root.join("shared.js"), "export const n = 2;").unwrap();
    let second: Value = serde_json::from_str(&success(root, &args)).unwrap();
    assert_ne!(
        parsed["files"]["shared.js"]["sha256"],
        second["files"]["shared.js"]["sha256"]
    );
    assert_eq!(parsed["files"]["scene.toml"], second["files"]["scene.toml"]);
}

#[test]
fn validation_matches_package_manifest_and_exposes_mesh_dependencies() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/animated-3d");
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("bundle");
    success(
        &example,
        &["package", "scene.toml", "--out", bundle.to_str().unwrap()],
    );
    let args = [
        "validate",
        "scene.toml",
        "--json",
        "--affected-by",
        "assets/robot_arm.bin",
    ];
    let report = success(&example, &args);
    assert_eq!(report, success(&bundle, &args));
    let graph: Value = serde_json::from_str(&report).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(bundle.join("kardyn-bundle.json")).unwrap()).unwrap();
    assert_eq!(graph["total_bytes"], manifest["total_bytes"]);
    assert_eq!(
        graph["files"].as_object().unwrap().len(),
        manifest["file_count"].as_u64().unwrap() as usize
    );
    for file in manifest["files"].as_array().unwrap() {
        let node = &graph["files"][file["path"].as_str().unwrap()];
        assert_eq!(node["sha256"], file["sha256"]);
        assert_eq!(node["bytes"], file["bytes"]);
    }
    assert_eq!(
        graph["affected"],
        json!(["assets/robot_arm.gltf", "scene.toml"])
    );
    assert_eq!(
        graph["files"]["assets/panel_albedo.png"]["kinds"],
        json!(["mesh_resource", "texture"])
    );
    fs::remove_file(bundle.join("assets/robot_arm.bin")).unwrap();
    invalid(&bundle, &["robot_arm.gltf", "robot_arm.bin"]);
}

#[test]
fn diagnostics_identify_invalid_metadata_linked_scenes_and_corrupt_assets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = root.join("scene.toml");
    let scene = "[scene]\nname='start'\nmode='2d'\n";
    fs::write(&entry, scene).unwrap();
    fs::write(root.join("kardyn.project"), "bad").unwrap();
    invalid(root, &["kardyn.project", "UUID"]);
    fs::write(
        root.join("kardyn.project"),
        "ae05287f-1946-4adb-ab85-22ef37c47ea1",
    )
    .unwrap();
    fs::write(&entry, format!("{scene}scenes=['bad.toml']")).unwrap();
    invalid(root, &["scene.toml", "bad.toml"]);
    fs::write(root.join("bad.toml"), format!("{scene}fixed_dt=0")).unwrap();
    invalid(root, &["bad.toml", "scene.fixed_dt"]);
    fs::write(&entry, format!("{scene}[[scripts]]\npath='start.ts'")).unwrap();
    fs::write(root.join("start.ts"), "import './gone.ts';").unwrap();
    invalid(root, &["start.ts", "gone.ts"]);
    fs::write(
        &entry,
        format!("{scene}[[entities]]\nname='box'\nprefab='box.toml'"),
    )
    .unwrap();
    fs::write(
        root.join("box.toml"),
        "[entity.render]\nprimitive='sprite'\ntexture='bad.png'",
    )
    .unwrap();
    fs::write(root.join("bad.png"), "not a PNG").unwrap();
    invalid(root, &["bad.png"]);
    fs::write(
        &entry,
        format!("{scene}[[audio]]\nname='sound'\npath='sound.wav'"),
    )
    .unwrap();
    fs::write(root.join("sound.wav"), "not audio").unwrap();
    invalid(root, &["sound.wav"]);
}

#[test]
fn project_root_confines_linked_scenes_and_imported_modules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    fs::create_dir(&root).unwrap();
    let scene = "[scene]\nname='start'\nmode='2d'\n";
    fs::write(dir.path().join("outside.toml"), scene).unwrap();
    fs::write(
        root.join("scene.toml"),
        format!("{scene}scenes=['../outside.toml']"),
    )
    .unwrap();
    invalid(&root, &["outside.toml", "escapes scene project root"]);
    fs::write(
        root.join("scene.toml"),
        format!("{scene}[[scripts]]\npath='entry.ts'"),
    )
    .unwrap();
    fs::write(root.join("entry.ts"), "import '../outside.ts';").unwrap();
    fs::write(dir.path().join("outside.ts"), "export const test = 3;").unwrap();
    invalid(&root, &["outside.ts", "escapes scene project root"]);
}

#[cfg(unix)]
#[test]
fn nonportable_script_aliases_are_reported_before_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("scene.toml"),
        "[scene]\nname='start'\nmode='2d'\n[[scripts]]\npath='entry.ts'",
    )
    .unwrap();
    fs::write(root.join("entry.ts"), "import './alias';").unwrap();
    fs::write(root.join("real.ts"), "export const x = 1;").unwrap();
    std::os::unix::fs::symlink("real.ts", root.join("alias.ts")).unwrap();
    invalid(root, &["entry.ts", "alias", "real.ts"]);
}

#[test]
fn valid_project_id_and_index_imports_are_reported_without_creating_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let uuid = "ae05287f-1946-4adb-ab85-22ef37c47ea1";
    fs::write(root.join("kardyn.project"), uuid).unwrap();
    fs::write(
        root.join("scene.toml"),
        "[scene]\nname='game'\nmode='2d'\n[[scripts]]\npath='entry.ts'",
    )
    .unwrap();
    fs::create_dir(root.join("logic")).unwrap();
    fs::write(
        root.join("entry.ts"),
        "import './logic'; export function onInit(){ throw Error('must not run'); }",
    )
    .unwrap();
    fs::write(root.join("logic/index.mjs"), "export const x = 1;").unwrap();
    let report: Value = serde_json::from_str(&success(root, &["validate", ".", "--json"])).unwrap();
    assert_eq!(report["project_id"], uuid);
    assert_eq!(
        report["files"]["entry.ts"]["dependencies"],
        json!(["logic/index.mjs"])
    );
    let output = success(root, &["validate", ".", "--affected-by", "logic/index.mjs"]);
    assert!(output.ends_with("  entry.ts\n  scene.toml\n"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 4);
}

#[test]
fn streamed_wav_survives_packaging_and_matches_eager_offline_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let wav = include_bytes!("../../../examples/foundry-3d/assets/chime.wav");
    fs::write(root.join("chime.wav"), wav).unwrap();
    fs::write(
        root.join("start.ts"),
        "export function onInit(w) { w.playMusic('chime', 0.8, true); }",
    )
    .unwrap();
    let scene = r#"
[scene]
name="stream"
mode="2d"
[[scripts]]
path="start.ts"
[[audio]]
name="chime"
path="chime.wav"
"#;
    let entry = root.join("scene.toml");
    let export = |cwd: &Path| {
        success(
            cwd,
            &[
                "run",
                "scene.toml",
                "--ticks",
                "60",
                "--audio-out",
                "mix.wav",
            ],
        );
        fs::read(cwd.join("mix.wav")).unwrap()
    };
    fs::write(&entry, scene).unwrap();
    let eager = export(root);
    assert!(eager[44..].iter().any(|&b| b != 0));
    fs::write(&entry, format!("{scene}stream=true\n")).unwrap();
    success(root, &["validate", "."]);
    success(
        root,
        &["package", "scene.toml", "--out", "bundle", "--verify"],
    );
    let bundle = root.join("bundle");
    assert_eq!(fs::read(bundle.join("chime.wav")).unwrap(), wav);
    fs::remove_file(root.join("chime.wav")).unwrap();
    assert_eq!(export(&bundle), eager);

    // An invalid container size must be caught before live playback.
    let mut corrupt = wav.to_vec();
    corrupt[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    fs::write(root.join("chime.wav"), corrupt).unwrap();
    invalid(root, &["chime.wav"]);
}

#[test]
fn streamed_wav_rejects_renamed_vorbis_before_bundling() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("scene.toml"),
        "[scene]\nname='music'\nmode='2d'\n[[audio]]\nname='cue'\npath='cue.wav'\nstream=true\n",
    )
    .unwrap();
    fs::write(
        root.join("cue.wav"),
        include_bytes!("../../../examples/flappy-bird-3d/assets/music.ogg"),
    )
    .unwrap();
    invalid(root, &["cue.wav", "PCM"]);
    let result = invoke(root, &["package", "scene.toml", "--out", "bundle"]);
    assert!(!result.status.success());
    assert!(!root.join("bundle/kardyn-bundle.json").exists());
}

#[test]
fn shared_streamed_and_eager_clips_keep_one_audio_dependency() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("cue.wav"),
        include_bytes!("../../../examples/foundry-3d/assets/chime.wav"),
    )
    .unwrap();
    for first_stream in [true, false] {
        fs::write(
            root.join("scene.toml"),
            format!(
                "[scene]\nname='music'\nmode='2d'\n\
                 [[audio]]\nname='a'\npath='cue.wav'\nstream={first_stream}\n\
                 [[audio]]\nname='b'\npath='cue.wav'\nstream={}\n",
                !first_stream
            ),
        )
        .unwrap();
        let report: Value =
            serde_json::from_str(&success(root, &["validate", ".", "--json"])).unwrap();
        assert_eq!(report["files"]["cue.wav"]["kinds"], json!(["audio"]));
        assert_eq!(
            report["files"]["scene.toml"]["dependencies"],
            json!(["cue.wav"])
        );
    }
}
