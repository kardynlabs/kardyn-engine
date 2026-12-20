use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kardyn"));
    c.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .env("KARDYN_TELEMETRY", "0");
    c
}
fn run(src: &Path, out: &Path) -> Output {
    cli()
        .arg("import")
        .arg(src)
        .arg("--out")
        .arg(out)
        .output()
        .unwrap()
}
fn import(src: &Path, out: &Path) -> Value {
    let r = run(src, out);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    serde_json::from_slice(&r.stdout).unwrap()
}
fn reject(src: &Path, out: &Path, reason: &str) {
    let r = run(src, out);
    assert!(!r.status.success() && r.stdout.is_empty());
    let err = String::from_utf8_lossy(&r.stderr);
    assert!(err.contains(reason), "{err}");
}
fn verify(root: &Path) {
    let r = cli()
        .args(["test", "--headless"])
        .arg(root.join("scene.toml"))
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stdout).contains("deterministic=true"));
}
#[test]
fn real_blender_and_sculta_exports_are_portable_and_repeatable() {
    for (file, generator) in [
        ("fps-3d/assets/bolt.glb", "Blender"),
        ("animated-3d/assets/cad_pedestal.glb", "sculta-core"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(file);
        let out = dir.path().join("scene");
        let first = import(&src, &out);
        assert!(first["generator"].as_str().unwrap().contains(generator));
        assert_eq!(first["changed"], true);
        assert_eq!(first["collision_helpers"], 0);
        if generator == "Blender" {
            assert_eq!(first["images"], 9);
        }
        let scene = out.join("scene.toml");
        let before = fs::read(&scene).unwrap();
        assert_eq!(import(&src, &out)["changed"], false);
        assert_eq!(fs::read(&scene).unwrap(), before);
        let moved = dir.path().join("moved");
        fs::rename(&out, &moved).unwrap();
        let asset = moved.join(first["mesh"].as_str().unwrap());
        assert_eq!(fs::read(&asset).unwrap(), fs::read(&src).unwrap());
        let decoded = kardyn_render::assets::decode_gltf_file(&asset).unwrap();
        assert!(!decoded.sections.is_empty());
        if generator == "Blender" {
            assert!(
                decoded
                    .sections
                    .iter()
                    .any(|s| s.embedded_texture.is_some())
            );
        }
        verify(&moved);
    }
}

fn fixture(root: &Path) -> PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/animated-3d/assets");
    let src = root.join("source");
    fs::create_dir_all(src.join("maps")).unwrap();
    for file in ["robot_arm.bin", "panel_normal.png", "panel_mr.png"] {
        fs::copy(base.join(file), src.join(file)).unwrap();
    }
    fs::copy(
        base.join("panel_albedo.png"),
        src.join("maps/panel color.png"),
    )
    .unwrap();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(base.join("robot_arm.gltf")).unwrap()).unwrap();
    doc["images"][0]["uri"] = json!("maps/panel%20color.png");
    doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"UCX_arm","mesh":0,"translation":[0,2,0]}));
    doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"translation":[2,0,0],"children":[0,1,4]}));
    doc["scenes"][0]["nodes"] = json!([5]);
    let path = src.join("arm.gltf");
    fs::write(&path, doc.to_string()).unwrap();
    path
}

#[test]
fn reimport_preserves_user_edits_and_updates_both_paths() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path());
    let out = dir.path().join("out");
    let scene = out.join("scene.toml");
    let a = import(&src, &out);
    assert_eq!(a["collision_helpers"], 1);
    assert_eq!(a["external_files"], 4);
    assert_eq!(a["animations"], json!(["wave", "salute"]));
    let old = a["mesh"].as_str().unwrap();
    assert_eq!(fs::read(out.join(old)).unwrap(), fs::read(&src).unwrap());
    verify(&out);
    let edit = fs::read_to_string(&scene)
        .unwrap()
        .replace(
            "position = [0.0, 0.0, 0.0]",
            "position = [3.0, 1.0, 2.0] # keep",
        )
        .replace('\n', "\r\n")
        + "\r\n[[entities]]\r\nname='mine'\r\n";
    assert!(edit.contains("# keep"));
    fs::write(&scene, &edit).unwrap();
    let original = fs::read_to_string(&src).unwrap();
    fs::write(&src, original.replace("[2,0,0]", "[4,0,0]")).unwrap();
    let b = import(&src, &out);
    let new = b["mesh"].as_str().unwrap();
    assert_ne!(old, new);
    assert_eq!(fs::read_to_string(&scene).unwrap(), edit.replace(old, new));
    assert_eq!(fs::read_to_string(out.join(old)).unwrap(), original);
    let tex = out.join(new).parent().unwrap().join("maps/panel color.png");
    let keep = fs::read(&scene).unwrap();
    fs::write(&tex, b"local edit").unwrap();
    reject(&src, &out, "local asset edits");
    assert_eq!(fs::read(&scene).unwrap(), keep);
    assert_eq!(fs::read(&tex).unwrap(), b"local edit");
    fs::copy(src.parent().unwrap().join("maps/panel color.png"), &tex).unwrap();
    fs::rename(src.parent().unwrap(), dir.path().join("offline")).unwrap();
    verify(&out);
    let package = dir.path().join("bundle");
    let r = cli()
        .arg("package")
        .arg(&scene)
        .arg("--verify")
        .arg("--out")
        .arg(&package)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(package.join(new).is_file() && !package.join(old).exists());
    verify(&package);
}

#[test]
fn failures_leave_the_scene_alone() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path());
    let out = dir.path().join("target");
    let scene = out.join("scene.toml");
    let original = fs::read_to_string(&src).unwrap();
    for uri in [
        "%2e%2e/escape.png",
        "file:///tmp/test.png",
        "https://example.org/test.png",
        "C:%5cfoo.png",
        "/tmp/out.png",
    ] {
        fs::write(&src, original.replace("maps/panel%20color.png", uri)).unwrap();
        reject(&src, &out, "local relative");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }
    fs::write(
        &src,
        original.replace("maps/panel%20color.png", "missing.png"),
    )
    .unwrap();
    reject(&src, &out, "missing.png");
    fs::write(&src, &original).unwrap();
    fs::write(&scene, "user text").unwrap();
    reject(&src, &out, "destination");
    assert_eq!(fs::read_to_string(&scene).unwrap(), "user text");
    fs::remove_file(&scene).unwrap();
    import(&src, &out);
    let edited =
        fs::read_to_string(&scene)
            .unwrap()
            .replacen("mesh = \"assets/", "mesh = \"mine/", 1);
    fs::write(&scene, &edited).unwrap();
    reject(&src, &out, "edited render");
    assert_eq!(fs::read_to_string(&scene).unwrap(), edited);
}

#[cfg(unix)]
#[test]
fn a_symlink_cannot_pull_in_an_external_texture() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path());
    let image = src.parent().unwrap().join("maps/panel color.png");
    let outside = dir.path().join("other.png");
    fs::rename(&image, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &image).unwrap();
    let out = dir.path().join("target");
    reject(&src, &out, "outside source");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
}
