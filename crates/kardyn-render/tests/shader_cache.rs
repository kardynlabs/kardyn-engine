use kardyn_core::{
    CameraDesc, EntityId, EntitySnapshot, LightingDesc, PhysicsMode, RenderPrimitive, WorldSnapshot,
};
use kardyn_render::shader_cache::{
    adapter_cache_key, builtin_shader_fingerprint, clear_process_cache, invalidate_adapter_cache,
    process_cache_stats,
};
use kardyn_render::{HeadlessRenderer, QualityPreset, QualitySettings, ShaderCacheStatus};
use std::process::Command;

fn sample_scene() -> (WorldSnapshot, CameraDesc) {
    let camera = CameraDesc {
        position: [0.0, 2.2, 5.0],
        target: [0.0, 0.4, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let entity = EntitySnapshot {
        npc: None,
        combat: None,
        id: EntityId::new(1, 1),
        name: "crate".into(),
        tags: vec![],
        position: [0.0, 0.5, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
        heightfield: None,
        terrain: None,
        primitive: Some(RenderPrimitive::Box),
        color: [0.22, 0.68, 0.92, 1.0],
        render_size: [1.1, 1.1, 1.1],
        mesh_path: None,
        texture_path: None,
        normal_texture_path: None,
        metallic_roughness_texture_path: None,
        normal_scale: 1.0,
        emissive: [0.0; 3],
        uv_rect: [0.0, 0.0, 1.0, 1.0],
        metallic: 0.1,
        roughness: 0.4,
        camera_space: false,
        cast_shadow: true,
        alpha_mode: None,
        alpha_cutoff: 0.5,
        double_sided: false,
        animation: None,
    };
    let snapshot = WorldSnapshot {
        scene_name: "shader-cache-integration".into(),
        font: None,
        mode: PhysicsMode::Mode3D,
        tick: 1,
        elapsed_secs: 0.016,
        background: [0.05, 0.07, 0.11, 1.0],
        camera: camera.clone(),
        lighting: LightingDesc {
            shadows: true,
            intensity: 1.4,
            ..Default::default()
        },
        post_process: Default::default(),
        point_lights: vec![],
        entities: vec![entity],
        tile_visuals: vec![],
        particles: vec![],
        trails: vec![],
        debug_lines: vec![],
        hud: vec![],
        collisions: vec![],
        audio_events: vec![],
        state: Default::default(),
        inventories: Default::default(),
        impacts: Default::default(),
        components: Default::default(),
        events: Default::default(),
        persistent_entities: Vec::new(),
        logs: vec![],
    };
    (snapshot, camera)
}

#[test]
fn public_pipeline_cache_lifecycle_reuse_and_invalidation() {
    clear_process_cache();
    let (snap, cam) = sample_scene();

    // 1. Cold start populates the process-local cache on supported adapters.
    let mut cold = HeadlessRenderer::new().expect("cold headless renderer");
    let d_cold = cold.shader_cache_diagnostics().clone();
    println!("cold: {}", d_cold.summary());
    assert_eq!(d_cold.shader_fingerprint, builtin_shader_fingerprint());
    assert_eq!(d_cold.adapter_key, adapter_cache_key(cold.adapter_info()));
    assert!(d_cold.shader_modules_compiled >= 9);
    assert!(d_cold.pipelines_compiled >= 30);
    let px_cold = cold
        .render_to_rgba(&snap, &cam, 128, 96, None)
        .expect("cold frame");

    // 2. Full device reinitialization reuses the process-local pipeline cache.
    let mut warm = HeadlessRenderer::new().expect("warm headless renderer");
    let d_warm = warm.shader_cache_diagnostics().clone();
    println!("warm: {}", d_warm.summary());
    let px_warm = warm
        .render_to_rgba(&snap, &cam, 128, 96, None)
        .expect("warm frame");
    assert_eq!(px_cold, px_warm);

    if d_cold.adapter_key.is_some() && d_cold.feature_enabled {
        let key = d_cold.adapter_key.as_deref().unwrap();
        assert_eq!(d_cold.status, ShaderCacheStatus::ColdMiss);
        assert_eq!(d_cold.pipelines_with_cache, d_cold.pipelines_compiled);
        assert_eq!(d_cold.seeded_bytes, 0);
        assert!(d_cold.captured_bytes > 0);
        assert!(d_cold.updated_process_cache);

        assert_eq!(d_warm.status, ShaderCacheStatus::WarmHit);
        assert_eq!(d_warm.pipelines_with_cache, d_warm.pipelines_compiled);
        assert_eq!(d_warm.seeded_bytes, d_cold.captured_bytes);
        assert!(d_warm.captured_bytes > 0);

        // 3. Reinitializing with a different MSAA quality preset still hits the same adapter cache.
        let low = HeadlessRenderer::with_quality(QualitySettings::from_preset(QualityPreset::Low))
            .expect("low preset headless renderer");
        let d_low = low.shader_cache_diagnostics().clone();
        println!("low-preset warm: {}", d_low.summary());
        assert_eq!(d_low.status, ShaderCacheStatus::WarmHit);
        assert!(d_low.seeded_bytes > 0);

        // 4. Explicit per-adapter invalidation forces a cold rebuild.
        assert!(invalidate_adapter_cache(key));
        assert!(!invalidate_adapter_cache(key));
        assert_eq!(process_cache_stats().entries, 0);

        let after_inv = HeadlessRenderer::new().expect("post-invalidation renderer");
        let d_inv = after_inv.shader_cache_diagnostics().clone();
        println!("after-invalidate: {}", d_inv.summary());
        assert_eq!(d_inv.status, ShaderCacheStatus::ColdMiss);
        assert_eq!(d_inv.seeded_bytes, 0);
        assert!(d_inv.captured_bytes > 0);
        assert_eq!(process_cache_stats().entries, 1);

        // 5. Clearing the entire process cache forces a cold rebuild again.
        assert_eq!(clear_process_cache(), 1);
        assert_eq!(process_cache_stats().entries, 0);
        let after_clear = HeadlessRenderer::new().expect("post-clear renderer");
        assert_eq!(
            after_clear.shader_cache_diagnostics().status,
            ShaderCacheStatus::ColdMiss
        );
    } else {
        assert!(d_cold.status.is_fallback());
        assert!(d_warm.status.is_fallback());
        assert_eq!(d_cold.pipelines_with_cache, 0);
        assert_eq!(d_warm.pipelines_with_cache, 0);
    }
}

#[test]
#[ignore = "subprocess probe invoked by env_disable_forces_safe_fallback_in_subprocess"]
fn env_disable_child_probe() {
    let renderer = HeadlessRenderer::new().expect("env-disabled headless renderer");
    let diag = renderer.shader_cache_diagnostics();
    println!("env-disabled: {}", diag.summary());
    assert_eq!(diag.status, ShaderCacheStatus::FallbackDisabledByEnv);
    assert!(diag.status.is_fallback());
    assert_eq!(diag.pipelines_with_cache, 0);
    assert!(diag.pipelines_compiled >= 30);
    assert_eq!(diag.seeded_bytes, 0);
    assert_eq!(diag.captured_bytes, 0);
    assert!(!diag.updated_process_cache);
    assert_eq!(process_cache_stats().entries, 0);
}

#[test]
fn env_disable_forces_safe_fallback_in_subprocess() {
    let exe = std::env::current_exe().expect("test binary path");
    let output = Command::new(exe)
        .args([
            "--exact",
            "env_disable_child_probe",
            "--ignored",
            "--nocapture",
        ])
        .env("KARDYN_TELEMETRY", "0")
        .env("KARDYN_SHADER_CACHE", "0")
        .output()
        .expect("spawn env disable child probe");
    assert!(
        output.status.success(),
        "env disable probe failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("status=fallback-disabled-by-env"),
        "expected fallback status in child output, got:\n{stdout}"
    );
}
