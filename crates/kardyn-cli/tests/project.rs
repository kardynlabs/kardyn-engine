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
    fs::write(root.join("entry.ts"), "import './real.js';").unwrap();
    std::os::unix::fs::symlink("real.ts", root.join("real.js")).unwrap();
    invalid(root, &["entry.ts", "./real.js", "real.ts", "alias"]);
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

#[test]
fn diagnostics_locate_direct_assets_and_declared_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (field, expected) in [
        ("font='missing.ttf'", &["scene.font", "missing.ttf"][..]),
        (
            "[[scripts]]\npath='absent.ts'",
            &["[[scripts]]", "absent.ts"],
        ),
        (
            "[[entities]]\nname='crate'\n[entities.render]\nprimitive='box'\ntexture='face.png'",
            &["entity 'crate'", "render.texture", "face.png"],
        ),
        (
            "[[entities]]\nname='block'\n[entities.body]\nbody_type='static'\n[entities.collider]\nshape='trimesh'\nmesh='block.gltf'",
            &["entity 'block'", "collider.mesh", "block.gltf"],
        ),
        (
            "[lighting]\nskybox='sky.png'",
            &["lighting.skybox", "sky.png"],
        ),
        (
            "[[audio]]\nname='ring'\npath='cue.wav'",
            &["audio 'ring'", "cue.wav"],
        ),
    ] {
        fs::write(
            root.join("scene.toml"),
            format!("[scene]\nname='test'\nmode='3d'\n{field}"),
        )
        .unwrap();
        invalid(root, &[&["scene.toml"][..], expected].concat());
    }
    fs::write(root.join("scene.toml"), "[scene]\nname='test'\nmode='2d'\n[[tilemaps]]\nname='floor'\nwidth=1\nheight=1\ntiles=[1]\ntexture='tile.png'\natlas_cols=1\natlas_rows=1").unwrap();
    invalid(
        root,
        &["scene.toml", "tilemap 'floor'", "texture", "tile.png"],
    );
}

#[test]
fn prefab_errors_and_impact_follow_effective_fields_even_with_shared_templates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("prefabs")).unwrap();
    let prefab = root.join("prefabs/box.toml");
    fs::write(
        root.join("other.json"),
        r#"{"scene":{"name":"other","mode":"2d"}}"#,
    )
    .unwrap();
    fs::write(root.join("scene.toml"), "[scene]\nname='test'\nmode='2d'\nscenes=['other.json']\n[[entities]]\nname='crate'\nprefab='prefabs/box.toml'\n[entities.render]\ncolor=[1,0,0,1]").unwrap();
    let origin = ["scene.toml", "entity 'crate'", "box.toml"];
    invalid(root, &origin);
    for bad in [
        "[invalid",
        "[entity]\nunknown=1",
        "[entity.render]\nprimitive='mesh'",
    ] {
        fs::write(&prefab, bad).unwrap();
        invalid(root, &origin);
    }
    fs::write(
        &prefab,
        "[entity.render]\nprimitive='sprite'\ntexture='box.png'",
    )
    .unwrap();
    let inherited = [
        &origin[..],
        &["render.texture", "inherited from prefab", "box.png"],
    ]
    .concat();
    invalid(root, &inherited);
    fs::write(root.join("box.png"), "broken").unwrap();
    invalid(root, &inherited);
    let png = include_bytes!("../../../examples/animated-3d/assets/panel_albedo.png");
    fs::write(root.join("box.png"), png).unwrap();
    fs::write(root.join("other.json"), r#"{"scene":{"name":"other","mode":"2d"},"entities":[{"name":"override","prefab":"prefabs/box.toml","render":{"texture":"other.png"}}]}"#).unwrap();
    invalid(
        root,
        &[
            "other.json",
            "entity 'override'",
            "render.texture",
            "other.png",
        ],
    );
    fs::write(root.join("other.png"), png).unwrap();
    let report = |file| -> Value {
        serde_json::from_str(&success(
            root,
            &["validate", ".", "--json", "--affected-by", file],
        ))
        .unwrap()
    };
    let graph = report("box.png");
    assert_eq!(
        graph["files"]["prefabs/box.toml"]["dependencies"],
        json!(["box.png"])
    );
    assert_eq!(graph["affected"], json!(["prefabs/box.toml", "scene.toml"]));
    assert_eq!(
        report("other.png")["affected"],
        json!(["other.json", "scene.toml"])
    );
    assert_eq!(
        report("prefabs/box.toml")["affected"],
        json!(["other.json", "scene.toml"])
    );
}

#[test]
fn external_mesh_errors_keep_the_mesh_and_prefab_chain() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("scene.toml"),
        "[scene]\nname='test'\nmode='3d'\n[[entities]]\nname='arm'\nprefab='arm.json'",
    )
    .unwrap();
    fs::write(
        root.join("arm.json"),
        r#"{"entity":{"render":{"primitive":"mesh","mesh":"arm.gltf"}}}"#,
    )
    .unwrap();
    let origin = [
        "scene.toml",
        "entity 'arm'",
        "render.mesh",
        "arm.json",
        "arm.gltf",
    ];
    invalid(root, &origin);
    fs::write(root.join("arm.gltf"), "bad mesh").unwrap();
    invalid(root, &origin);
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/animated-3d/assets");
    fs::copy(assets.join("robot_arm.gltf"), root.join("arm.gltf")).unwrap();
    for file in ["robot_arm.bin", "panel_albedo.png"] {
        let expected = [&origin[..], &[file]].concat();
        invalid(root, &expected);
        fs::write(root.join(file), "broken").unwrap();
        invalid(root, &expected);
        fs::copy(assets.join(file), root.join(file)).unwrap();
    }
}

#[test]
fn nested_import_failures_name_the_importer_and_original_specifier() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("scene.toml"),
        "[scene]\nname='test'\nmode='2d'\n[[scripts]]\npath='start.ts'",
    )
    .unwrap();
    fs::write(root.join("start.ts"), "import './nested';").unwrap();
    fs::write(dir.path().join("outside.ts"), "export const n = 1;").unwrap();
    for spec in ["./missing", "example-lib", "../outside.ts"] {
        fs::write(root.join("nested.ts"), format!("import '{spec}';")).unwrap();
        invalid(&root, &["scene.toml", "nested.ts", spec]);
    }
}

#[test]
fn json_entry_and_font_survive_web_export_and_directory_guards() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("game/fonts")).unwrap();
    let scene = r#"{"scene":{"name":"demo","mode":"2d","font":"fonts/ui.ttf"}}"#;
    fs::write(root.join("game/demo.json"), scene).unwrap();
    let font = root.join("game/fonts/ui.ttf");
    fs::write(&font, "broken").unwrap();
    let web = |out| {
        invoke(
            root,
            &["export", "--web", "game/demo.json", "--out", out, "--force"],
        )
    };
    let bad = web("web");
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("scene.font"));
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../kardyn-render/assets/LiberationSans-Regular.ttf"),
        &font,
    )
    .unwrap();
    assert!(web("web").status.success());
    assert_eq!(
        fs::read(root.join("web/assets/fonts/ui.ttf")).unwrap(),
        fs::read(&font).unwrap()
    );
    assert!(root.join("web/assets/demo.json").is_file());
    fs::write(root.join("file"), "keep").unwrap();
    for out in ["game", ".", "file", "game/fonts"] {
        assert!(!web(out).status.success(), "unsafe export to {out}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("web", root.join("alias")).unwrap();
        assert!(!web("alias").status.success());
        assert!(!web("alias/").status.success());
        assert!(root.join("alias").is_symlink());
    }
    assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "keep");
    assert_eq!(
        fs::read_to_string(root.join("game/demo.json")).unwrap(),
        scene
    );
    assert!(font.is_file());
    success(root, &["package", "game/demo.json", "--out", "bundle"]);
    success(root, &["verify", "bundle"]);
}

#[test]
fn forced_web_collision_does_not_publish_any_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let scene = "[scene]\nname='test'\nmode='2d'\n[[scripts]]\npath='same.ts'\n";
    fs::write(root.join("scene.toml"), scene).unwrap();
    fs::write(root.join("same.ts"), "export const a = 1;").unwrap();
    success(root, &["export", "--web", ".", "--out", "site"]);
    let before = fs::read(root.join("site/manifest.json")).unwrap();
    fs::write(root.join("same.mjs"), "export const b = 2;").unwrap();
    fs::write(
        root.join("scene.toml"),
        format!("{scene}[[scripts]]\npath='same.mjs'"),
    )
    .unwrap();
    let bad = invoke(root, &["export", "--web", ".", "--out", "site", "--force"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("collision"));
    assert_eq!(fs::read(root.join("site/manifest.json")).unwrap(), before);
    assert!(!root.join("site/assets/same.mjs").exists());
}

fn tree_digests(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, String> {
    use std::io::Read;
    let mut result = std::collections::BTreeMap::new();
    let mut buf = [0; 64 * 1024];
    for entry in walkdir::WalkDir::new(root) {
        let entry = entry.unwrap();
        if entry.file_type().is_dir() {
            continue;
        }
        let mut file = fs::File::open(entry.path()).unwrap();
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        loop {
            let len = file.read(&mut buf).unwrap();
            if len == 0 {
                break;
            }
            digest.update(&buf[..len]);
        }
        result.insert(
            entry.path().strip_prefix(root).unwrap().to_owned(),
            hex::encode(digest.finish()),
        );
    }
    result
}

#[test]
fn relay_garden_clean_checkout_and_failed_rebuilds_preserve_all_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    success(root, &["init", "relay-garden", "--template", "top-down-2d"]);
    let project = root.join("relay-garden");
    let cli = |args: &[&str]| success(&project, args);
    assert!(cli(&["validate", "."]).contains("PASS"));
    let graph: Value = serde_json::from_str(&cli(&["validate", ".", "--json"])).unwrap();
    assert_eq!(graph["schema_version"], 1);
    assert_eq!(graph["entry_scene"], "scene.toml");
    assert!(
        cli(&[
            "test",
            "--headless",
            "scene.toml",
            "--replay",
            "replay.json"
        ])
        .contains("deterministic=true")
    );
    let snapshot: Value = serde_json::from_str(&cli(&[
        "inspect",
        "scene.toml",
        "--ticks",
        "120",
        "--replay",
        "replay.json",
    ]))
    .unwrap();
    assert!(
        snapshot["hud"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Score: 2")
    );
    let bundle = [
        "package",
        "scene.toml",
        "--out",
        "../dist/bundle",
        "--replay",
        "replay.json",
        "--verify",
    ];
    let web = ["export", "--web", "scene.toml", "--out", "../dist/web"];
    let native = [
        "export",
        "--native",
        "scene.toml",
        "--out",
        "../dist/native",
        "--name",
        "relay-garden",
    ];
    cli(&bundle);
    cli(&["verify", "../dist/bundle"]);
    cli(&native);
    let dist = root.join("dist");
    let binary = dist
        .join("native")
        .join(format!("relay-garden{}", std::env::consts::EXE_SUFFIX));
    let play = || {
        let run = Command::new(&binary)
            .current_dir(&project)
            .env("KARDYN_GAME_DATA_HOME", root.join("saves"))
            .args(["--headless", "--ticks", "120", "--replay", "replay.json"])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(String::from_utf8_lossy(&run.stdout).contains("ticks=120"));
    };
    play();
    cli(&web);
    let site = dist.join("web");
    let manifest: Value =
        serde_json::from_slice(&fs::read(site.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["format"], "kardyn-web-v1");
    let mut actual = tree_digests(&site);
    actual.remove(Path::new("manifest.json"));
    for path in ["index.html", "scene.json", "assets/script.js"] {
        assert!(actual.contains_key(Path::new(path)));
    }
    for entry in manifest["files"].as_array().unwrap() {
        let path = Path::new(entry["path"].as_str().unwrap());
        assert_eq!(entry["bytes"], fs::metadata(site.join(path)).unwrap().len());
        assert_eq!(entry["sha256"], actual.remove(path).unwrap());
    }
    assert!(actual.is_empty());
    let before = tree_digests(&dist);
    for args in [&bundle[..], &native[..], &web[..]] {
        let failed = invoke(&project, args);
        assert!(!failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stderr).contains("--force"));
    }
    let entry = project.join("scene.toml");
    let valid = fs::read_to_string(&entry).unwrap();
    let script = project.join("script.ts");
    let saved = fs::read(&script).unwrap();
    let rebuild = [
        &["export", "--web", ".", "--out", "../dist/web", "--force"][..],
        &[
            "export",
            "--native",
            ".",
            "--out",
            "../dist/native",
            "--name",
            "relay-garden",
            "--force",
        ],
        &[
            "package",
            ".",
            "--out",
            "../dist/bundle",
            "--verify",
            "--replay",
            "replay.json",
            "--force",
        ],
    ];
    let check_failure = |fragments: &[&str]| {
        for args in rebuild {
            let result = invoke(&project, args);
            let error = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success(), "{args:?}");
            for fragment in fragments {
                assert!(
                    error.contains(fragment),
                    "{args:?}: missing {fragment} in {error}"
                );
            }
        }
        assert_eq!(tree_digests(&dist), before);
    };
    fs::write(&script, "import './missing';").unwrap();
    check_failure(&["script.ts", "./missing"]);
    fs::write(&script, saved).unwrap();
    fs::write(&entry, "invalid = [").unwrap();
    check_failure(&["scene.toml"]);
    fs::write(
        &entry,
        format!("{valid}\n[[entities]]\nname='crate'\nprefab='crate.toml'"),
    )
    .unwrap();
    fs::write(
        project.join("crate.toml"),
        "[entity.render]\nprimitive='sprite'\ntexture='crate.png'",
    )
    .unwrap();
    check_failure(&[
        "scene.toml",
        "entity 'crate'",
        "crate.toml",
        "crate.png",
        "render.texture",
    ]);
    fs::write(project.join("crate.png"), "broken").unwrap();
    check_failure(&["crate.png", "crate.toml", "invalid asset"]);
    play();
    cli(&["verify", "../dist/bundle"]);
    fs::write(&entry, format!("{valid}\n# revised\n")).unwrap();
    for args in rebuild {
        cli(args);
    }
    cli(&["verify", "../dist/bundle"]);
    play();
    let after = tree_digests(&dist);
    for file in [
        "web/assets/scene.toml",
        "bundle/scene.toml",
        binary.strip_prefix(&dist).unwrap().to_str().unwrap(),
    ] {
        assert_ne!(before[Path::new(file)], after[Path::new(file)]);
    }
}
