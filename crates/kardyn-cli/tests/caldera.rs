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

#[test]
fn quality_overrides_keep_simulation_and_requested_frame_size() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary-3d");
    let temp = tempfile::tempdir().unwrap();
    let capture = |quality: &str, scale: &str, samples: &str| {
        let path = temp.path().join(format!("{quality}-{scale}.png"));
        let run = |args: &[&str]| {
            let result = Command::new(env!("CARGO_BIN_EXE_kardyn"))
                .env("KARDYN_TELEMETRY", "0")
                .env("KARDYN_QUALITY", quality)
                .env("KARDYN_RENDER_SCALE", scale)
                .env("KARDYN_MSAA", samples)
                .current_dir(&source)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            result.stdout
        };
        run(&[
            "capture",
            "caldera.toml",
            "--ticks",
            "12",
            "--width",
            "321",
            "--height",
            "181",
            "--out",
            path.to_str().unwrap(),
        ]);
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&bytes[16..20], &321u32.to_be_bytes());
        assert_eq!(&bytes[20..24], &181u32.to_be_bytes());
        (run(&["inspect", "caldera.toml", "--ticks", "12"]), bytes)
    };
    let (native, full) = capture("high", "1", "4");
    let (reduced, small) = capture("high", "0.5", "4");
    let (fast, single) = capture("low", "1", "1");
    assert!(
        native == reduced && native == fast,
        "graphics settings changed the simulation"
    );
    assert!(small != full, "render scale had no effect");
    assert!(single != full, "quality overrides had no effect");
}

#[test]
fn prefetched_mesh_and_sky_match_the_synchronous_render() {
    use kardyn_render::HeadlessRenderer;
    use kardyn_runtime::{SaveStorage, Simulation, SimulationConfig};
    use std::time::Duration;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary-3d");
    let mut sim = Simulation::from_scene_file_with_storage(
        root.join("scene.toml"),
        SimulationConfig::default(),
        SaveStorage::Memory,
    )
    .unwrap();
    sim.step_ticks(10).unwrap();
    let snapshot = sim.snapshot();
    let camera = sim.camera();
    let frame = |renderer: &mut HeadlessRenderer| {
        renderer
            .render_to_rgba(&snapshot, &camera, 320, 180, Some(&root))
            .unwrap()
    };
    let reference = frame(&mut HeadlessRenderer::new().unwrap());
    let mut renderer = HeadlessRenderer::new().unwrap();
    assert!(!renderer.is_streaming_enabled());
    renderer.enable_streaming(Default::default()).unwrap();
    let queued = renderer.prefetch_snapshot(&snapshot, Some(&root));
    assert!(queued.queued > 1 && queued.deferred == 0, "{queued:?}");
    renderer.wait_for_streaming(Duration::from_secs(20));
    let status = renderer.streaming_status().unwrap();
    assert_eq!(status.in_flight, 0, "{status:?}");
    assert_eq!(status.total_failed, 0, "{status:?}");
    assert!(
        status.cached_meshes >= 2 && status.cached_textures >= 2,
        "{status:?}"
    );
    // Separate device initializations can vary at triangle edges.
    let compare = |image: Vec<u8>| {
        assert_eq!(image.len(), reference.len());
        let difference: u64 = image
            .iter()
            .zip(&reference)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        assert!(
            difference < reference.len() as u64 / 4,
            "unexpected accumulated channel difference {difference}"
        );
    };
    compare(frame(&mut renderer));
    renderer.disable_streaming();
    compare(frame(&mut renderer));
}

#[test]
fn benchmark_records_effective_render_resolution_and_pipeline_counts() {
    let output = Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary-3d"))
        .env("KARDYN_TELEMETRY", "0")
        .env("KARDYN_QUALITY", "high")
        .env("KARDYN_RENDER_SCALE", "0.5")
        .env("KARDYN_MSAA", "1")
        .args([
            "bench",
            "caldera.toml",
            "--render",
            "--ticks",
            "2",
            "--samples",
            "1",
            "--warmup",
            "0",
            "--width",
            "320",
            "--height",
            "180",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let render = &report["render"];
    assert_eq!(render["msaa_samples"], 1);
    assert_eq!(render["quality"]["preset"], "high");
    assert_eq!(render["quality"]["internal_width"], 160);
    assert_eq!(render["quality"]["internal_height"], 90);
    let cache = &render["shader_cache"];
    let pipelines = cache["pipelines"].as_u64().unwrap();
    assert!(pipelines > 0 && cache["pipelines_with_cache"].as_u64().unwrap() <= pipelines);
    assert!(cache["initialization_ms"].as_f64().unwrap() >= 0.);
}
