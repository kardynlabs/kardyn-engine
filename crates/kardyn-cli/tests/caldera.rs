use std::path::Path;
use std::process::Command;

fn cli(cwd: &Path, args: &[&str]) -> Vec<u8> {
    let result = Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .env("KARDYN_TELEMETRY", "0")
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn caldera_package_preserves_terrain_environment_and_emitter_simulation() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary-3d");
    let temp = tempfile::tempdir().unwrap();
    let bundle = temp.path().join("export");
    cli(
        &source,
        &["package", "caldera.toml", "--out", bundle.to_str().unwrap()],
    );
    assert!(bundle.join("assets/twilight_skybox.png").is_file());
    assert!(bundle.join("caldera.ts").is_file());

    let args = ["inspect", "caldera.toml", "--ticks", "60"];
    let initial = cli(&source, &args);
    let exported = cli(&bundle, &args);
    assert_eq!(
        std::str::from_utf8(&initial).unwrap(),
        std::str::from_utf8(&exported).unwrap()
    );
    let state: serde_json::Value = serde_json::from_slice(&exported).unwrap();
    assert_eq!(state["scene_name"], "caldera");
    assert!(state["lighting"]["reflection_probe"].is_object());
    assert_eq!(
        state["entities"][0]["terrain"]["heights"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert!(state["particles"].as_array().unwrap().len() >= 100);
    cli(&bundle, &["test", "--headless", "caldera.toml"]);
}
