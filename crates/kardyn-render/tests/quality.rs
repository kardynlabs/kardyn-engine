use kardyn_core::{
    CameraDesc, EntityId, EntitySnapshot, HudItem, LightingDesc, PhysicsMode, PointLightDesc,
    PostProcessDesc, RenderPrimitive, TextAlign, WorldSnapshot,
};
use kardyn_render::quality::{MAX_BLOOM_BLUR_PASSES, MSAA_ENV, QUALITY_ENV, RENDER_SCALE_ENV};
use kardyn_render::{AntiAliasing, HeadlessRenderer, QualityPreset, QualitySettings};
use std::fs::File;
use std::io::BufReader;
use std::process::Command;

fn make_entity(
    id: u32,
    name: &str,
    position: [f32; 3],
    primitive: RenderPrimitive,
    color: [f32; 4],
    render_size: [f32; 3],
) -> EntitySnapshot {
    EntitySnapshot {
        npc: None,
        combat: None,
        id: EntityId::new(id, 1),
        name: name.into(),
        tags: vec![],
        position,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
        heightfield: None,
        terrain: None,
        primitive: Some(primitive),
        color,
        render_size,
        mesh_path: None,
        texture_path: None,
        normal_texture_path: None,
        metallic_roughness_texture_path: None,
        normal_scale: 1.0,
        emissive: [0.0; 3],
        uv_rect: [0.0, 0.0, 1.0, 1.0],
        metallic: 0.05,
        roughness: 0.55,
        camera_space: false,
        cast_shadow: false,
        alpha_mode: None,
        alpha_cutoff: 0.5,
        double_sided: false,
        animation: None,
    }
}

fn empty_snapshot(mode: PhysicsMode, camera: CameraDesc) -> WorldSnapshot {
    WorldSnapshot {
        scene_name: "quality-gpu".into(),
        font: None,
        mode,
        tick: 1,
        elapsed_secs: 0.016,
        background: [0.02, 0.03, 0.05, 1.0],
        camera,
        lighting: LightingDesc::default(),
        post_process: PostProcessDesc::default(),
        point_lights: vec![],
        entities: vec![],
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
    }
}

#[test]
fn resolution_scaling_preserves_target_capture_dimensions_and_resamples_real_pixels() {
    let cam = CameraDesc {
        position: [0.0, 4.0, 8.5],
        target: [0.0, 0.4, 0.0],
        ..Default::default()
    };
    let mut snap = empty_snapshot(PhysicsMode::Mode3D, cam.clone());
    snap.lighting = LightingDesc {
        intensity: 0.15,
        shadows: false,
        ..Default::default()
    };
    // Wide dark floor with thin bright bars and a point light in the lower-right screen quadrant.
    snap.entities.push(make_entity(
        0,
        "floor",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Plane,
        [0.5, 0.5, 0.5, 1.0],
        [14.0, 0.1, 14.0],
    ));
    for i in 0..7u32 {
        let x = -2.4 + i as f32 * 0.45;
        snap.entities.push(make_entity(
            i + 1,
            &format!("bar_{i}"),
            [x, 1.0, 0.0],
            RenderPrimitive::Box,
            if i % 2 == 0 {
                [0.95, 0.92, 0.85, 1.0]
            } else {
                [0.12, 0.25, 0.88, 1.0]
            },
            [0.09, 1.4, 0.09],
        ));
    }
    // Point light positioned to illuminate the right-hand side of the floor (exercises cluster_scale).
    snap.point_lights.push(PointLightDesc {
        name: "right_lamp".into(),
        position: [2.8, 0.9, 1.8],
        color: [1.0, 0.35, 0.08],
        intensity: 26.0,
        range: 6.5,
        direction: None,
        cone_deg: None,
        shadow_caster: false,
    });
    snap.hud.push(HudItem::Text {
        x: 0.04,
        y: 0.05,
        text: "SCALE 123".into(),
        scale: 1.4,
        color: [0.1, 1.0, 0.2, 1.0],
        align: TextAlign::Left,
    });

    let target_w = 256u32;
    let target_h = 192u32;

    let mut r_native = HeadlessRenderer::with_quality(
        QualityPreset::High
            .settings()
            .with_anti_aliasing(AntiAliasing::Off),
    )
    .unwrap();
    let mut r_quarter = HeadlessRenderer::with_quality(
        QualityPreset::High
            .settings()
            .with_anti_aliasing(AntiAliasing::Off)
            .with_render_scale(0.25),
    )
    .unwrap();
    let mut r_half = HeadlessRenderer::with_quality(
        QualityPreset::High
            .settings()
            .with_anti_aliasing(AntiAliasing::Off)
            .with_render_scale(0.5),
    )
    .unwrap();
    let mut r_super = HeadlessRenderer::with_quality(
        QualityPreset::High
            .settings()
            .with_anti_aliasing(AntiAliasing::Off)
            .with_render_scale(1.5),
    )
    .unwrap();

    assert_eq!(r_native.render_dimensions(target_w, target_h), (256, 192));
    assert_eq!(r_quarter.render_dimensions(target_w, target_h), (64, 48));
    assert_eq!(r_half.render_dimensions(target_w, target_h), (128, 96));
    assert_eq!(r_super.render_dimensions(target_w, target_h), (384, 288));

    // Check both LDR (!use_post) and HDR (use_post) paths.
    for hdr_enabled in [false, true] {
        snap.post_process = if hdr_enabled {
            PostProcessDesc {
                tonemap: true,
                exposure: 1.0,
                bloom_intensity: 0.35,
                bloom_threshold: 0.9,
                ssao_intensity: 0.6,
                ssao_radius: 0.7,
                ..Default::default()
            }
        } else {
            PostProcessDesc::default()
        };

        let px_native = r_native
            .render_to_rgba(&snap, &cam, target_w, target_h, None)
            .unwrap();
        let px_quarter = r_quarter
            .render_to_rgba(&snap, &cam, target_w, target_h, None)
            .unwrap();
        let px_half = r_half
            .render_to_rgba(&snap, &cam, target_w, target_h, None)
            .unwrap();
        let px_super = r_super
            .render_to_rgba(&snap, &cam, target_w, target_h, None)
            .unwrap();

        for px in [&px_native, &px_quarter, &px_half, &px_super] {
            assert_eq!(px.len(), (target_w * target_h * 4) as usize);
        }

        // Quarter-scale rendering and bilinear resampling must visibly differ on thin bars vs native.
        let diff_quarter = px_native
            .as_chunks::<4>()
            .0
            .iter()
            .zip(px_quarter.as_chunks::<4>().0.iter())
            .filter(|(a, b)| {
                a[0].abs_diff(b[0]) > 15 || a[1].abs_diff(b[1]) > 15 || a[2].abs_diff(b[2]) > 15
            })
            .count();
        assert!(
            diff_quarter > 250,
            "0.25x render scale must visibly change fine detail vs 1.0x (hdr={hdr_enabled}, diff={diff_quarter})"
        );

        // Clustered point light in the lower-right quadrant must illuminate identically across scales.
        // Without the render-space cluster_scale fix, 0.5x would index the left half of the cluster grid
        // and leave the lower-right quadrant unlit.
        let mut unlit_snap = snap.clone();
        unlit_snap.point_lights.clear();
        let px_unlit_half = r_half
            .render_to_rgba(&unlit_snap, &cam, target_w, target_h, None)
            .unwrap();
        let px_unlit_native = r_native
            .render_to_rgba(&unlit_snap, &cam, target_w, target_h, None)
            .unwrap();
        let px_unlit_super = r_super
            .render_to_rgba(&unlit_snap, &cam, target_w, target_h, None)
            .unwrap();
        let right_quad_lit_delta = |lit: &[u8], unlit: &[u8]| -> usize {
            let mut count = 0;
            for y in (target_h / 2)..target_h {
                for x in (target_w / 2)..target_w {
                    let i = ((y * target_w + x) * 4) as usize;
                    if lit[i] > unlit[i].saturating_add(25) {
                        count += 1;
                    }
                }
            }
            count
        };
        let lit_native = right_quad_lit_delta(&px_native, &px_unlit_native);
        let lit_half = right_quad_lit_delta(&px_half, &px_unlit_half);
        let lit_super = right_quad_lit_delta(&px_super, &px_unlit_super);
        assert!(
            lit_native > 400 && lit_half > 400 && lit_super > 400,
            "point light cluster mapping must illuminate lower-right quadrant across scales (hdr={hdr_enabled}, native={lit_native}, half={lit_half}, super={lit_super})"
        );

        // HUD text is composited at native target dimensions regardless of internal render_scale.
        let hud_green = |px: &[u8]| -> usize {
            let mut count = 0;
            for y in 0..40 {
                for x in 0..target_w {
                    let i = ((y * target_w + x) * 4) as usize;
                    if px[i + 1] > 190 && px[i] < 90 && px[i + 2] < 100 {
                        count += 1;
                    }
                }
            }
            count
        };
        let g_native = hud_green(&px_native);
        let g_half = hud_green(&px_half);
        assert!(
            g_native > 60 && g_half.abs_diff(g_native) <= g_native / 4 + 10,
            "HUD text should stay crisp at native resolution (hdr={hdr_enabled}, native={g_native}, half={g_half})"
        );
    }

    // PNG capture preserves exact target dimensions even when internal render scale is 0.5x.
    let png_path = std::env::temp_dir().join(format!(
        "kardyn-quality-scaled-capture-{}.png",
        std::process::id()
    ));
    r_half
        .render_to_png(&snap, &cam, target_w, target_h, None, &png_path)
        .unwrap();
    let decoder = png::Decoder::new(BufReader::new(File::open(&png_path).unwrap()));
    let reader = decoder.read_info().unwrap();
    assert_eq!(reader.info().width, target_w);
    assert_eq!(reader.info().height, target_h);
    let _ = std::fs::remove_file(&png_path);

    // 2D mode also renders and resamples to exact target dimensions.
    let cam_2d = CameraDesc::default();
    let mut snap_2d = empty_snapshot(PhysicsMode::Mode2D, cam_2d.clone());
    snap_2d.entities.push(make_entity(
        10,
        "ball",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Circle,
        [0.95, 0.35, 0.2, 1.0],
        [1.2, 1.2, 1.2],
    ));
    let px_2d = r_half
        .render_to_rgba(&snap_2d, &cam_2d, target_w, target_h, None)
        .unwrap();
    assert_eq!(px_2d.len(), (target_w * target_h * 4) as usize);
    let coral = px_2d
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 180 && p[0] > p[2].saturating_add(60))
        .count();
    assert!(
        coral > 200,
        "scaled 2D render must show visible sprite pixels"
    );
}

#[test]
fn quality_presets_gate_bloom_and_ssao_and_msaa_smooths_diagonal_edges() {
    let cam = CameraDesc {
        position: [0.0, 1.8, 6.2],
        target: [0.0, 0.8, 0.0],
        ..Default::default()
    };
    let mut snap = empty_snapshot(PhysicsMode::Mode3D, cam.clone());
    snap.background = [0.0, 0.0, 0.0, 1.0];
    snap.lighting = LightingDesc {
        intensity: 1.0,
        shadows: false,
        ..Default::default()
    };
    let floor = make_entity(
        0,
        "floor",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Plane,
        [0.75, 0.75, 0.75, 1.0],
        [12.0, 0.1, 12.0],
    );
    let wall = make_entity(
        1,
        "wall",
        [0.0, 1.2, -1.6],
        RenderPrimitive::Box,
        [0.85, 0.85, 0.88, 1.0],
        [3.0, 1.4, 0.25],
    );
    let mut orb = make_entity(
        2,
        "orb",
        [0.0, 1.5, 0.4],
        RenderPrimitive::Sphere,
        [1.0, 0.5, 0.1, 1.0],
        [0.45, 0.45, 0.45],
    );
    orb.emissive = [4.5, 2.2, 0.4];
    snap.entities = vec![floor, wall, orb];
    snap.post_process = PostProcessDesc {
        tonemap: true,
        exposure: 1.0,
        bloom_intensity: 0.9,
        bloom_threshold: 0.8,
        ssao_intensity: 1.4,
        ssao_radius: 0.85,
        ..Default::default()
    };

    // Pin scale to 1.0 to isolate preset post-processing gating (bloom + SSAO).
    let mut r_high =
        HeadlessRenderer::with_quality(QualityPreset::High.settings().with_render_scale(1.0))
            .unwrap();
    let mut r_low =
        HeadlessRenderer::with_quality(QualityPreset::Low.settings().with_render_scale(1.0))
            .unwrap();
    let px_high = r_high.render_to_rgba(&snap, &cam, 200, 140, None).unwrap();
    let px_low = r_low.render_to_rgba(&snap, &cam, 200, 140, None).unwrap();

    // Bloom on High brightens pixels around the orb relative to Low (where bloom is disabled).
    let brighter_on_high = px_high
        .as_chunks::<4>()
        .0
        .iter()
        .zip(px_low.as_chunks::<4>().0.iter())
        .filter(|(h, l)| h[0] > l[0].saturating_add(16))
        .count();
    // SSAO on High darkens floor/wall crevice pixels relative to Low (where SSAO is disabled).
    let darker_on_high = px_high
        .as_chunks::<4>()
        .0
        .iter()
        .zip(px_low.as_chunks::<4>().0.iter())
        .filter(|(h, l)| l[0] > h[0].saturating_add(12))
        .count();
    assert!(
        brighter_on_high > 80,
        "High preset should render bloom glow disabled by Low (got {brighter_on_high})"
    );
    assert!(
        darker_on_high > 80,
        "High preset should render SSAO darkening disabled by Low (got {darker_on_high})"
    );

    // 4x MSAA produces intermediate anti-aliased edge shades on a high-contrast diagonal silhouette.
    let edge_cam = CameraDesc {
        position: [0.0, 0.0, 6.0],
        target: [0.0, 0.0, 0.0],
        ..Default::default()
    };
    let mut edge_snap = empty_snapshot(PhysicsMode::Mode2D, edge_cam.clone());
    edge_snap.background = [0.0, 0.0, 0.0, 1.0];
    let mut tilted = make_entity(
        3,
        "tilted",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [2.4, 2.4, 0.1],
    );
    tilted.rotation = [0.0, 0.0, 0.30, 0.9539392];
    edge_snap.entities.push(tilted);

    let mut r_msaa4 = HeadlessRenderer::with_quality(
        QualityPreset::High
            .settings()
            .with_anti_aliasing(AntiAliasing::Msaa4x),
    )
    .unwrap();
    let mut r_msaa1 = HeadlessRenderer::with_quality(
        QualityPreset::High
            .settings()
            .with_anti_aliasing(AntiAliasing::Off),
    )
    .unwrap();
    assert_eq!(r_msaa4.sample_count(), 4);
    assert_eq!(r_msaa1.sample_count(), 1);

    let px_4x = r_msaa4
        .render_to_rgba(&edge_snap, &edge_cam, 160, 160, None)
        .unwrap();
    let px_1x = r_msaa1
        .render_to_rgba(&edge_snap, &edge_cam, 160, 160, None)
        .unwrap();

    let intermediate = |px: &[u8]| -> usize {
        px.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 10 && p[0] < 245)
            .count()
    };
    let edge_4x = intermediate(&px_4x);
    let edge_1x = intermediate(&px_1x);
    assert!(
        edge_4x > edge_1x + 40,
        "4x MSAA should produce anti-aliased edge shades vs 1x (4x={edge_4x}, 1x={edge_1x})"
    );
}

#[test]
fn env_overrides_apply_to_headless_renderer_new_in_subprocess() {
    let exe = std::env::current_exe().unwrap();

    let run_probe = |envs: &[(&str, &str)], remove: &[&str]| -> String {
        let mut cmd = Command::new(&exe);
        cmd.arg("--exact")
            .arg("env_override_child_probe")
            .arg("--ignored")
            .arg("--nocapture")
            .env("KARDYN_TELEMETRY", "0");
        for key in remove {
            cmd.env_remove(key);
        }
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("spawn quality env probe");
        assert!(
            out.status.success(),
            "probe failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let all_keys = [QUALITY_ENV, RENDER_SCALE_ENV, MSAA_ENV];

    let default_out = run_probe(&[], &all_keys);
    assert!(
        default_out.contains(
            "QUALITY_PROBE preset=high msaa=4 scale=1.00 shadow=2048 render=160x120 len=76800"
        ),
        "unexpected default probe output:\n{default_out}"
    );

    let legacy_msaa_out = run_probe(&[(MSAA_ENV, "1")], &all_keys);
    assert!(
        legacy_msaa_out.contains(
            "QUALITY_PROBE preset=high msaa=1 scale=1.00 shadow=2048 render=160x120 len=76800"
        ),
        "unexpected legacy KARDYN_MSAA=1 probe output:\n{legacy_msaa_out}"
    );

    let custom_out = run_probe(
        &[
            (QUALITY_ENV, "low"),
            (RENDER_SCALE_ENV, "0.75"),
            (MSAA_ENV, "4"),
        ],
        &all_keys,
    );
    assert!(
        custom_out.contains(
            "QUALITY_PROBE preset=low msaa=4 scale=0.75 shadow=512 render=120x90 len=76800"
        ),
        "unexpected combined override probe output:\n{custom_out}"
    );
}

#[test]
#[ignore = "subprocess probe invoked by env_overrides_apply_to_headless_renderer_new_in_subprocess"]
fn env_override_child_probe() {
    let mut renderer = HeadlessRenderer::new().unwrap();
    let q = renderer.quality();
    let (rw, rh) = renderer.render_dimensions(160, 120);
    let cam = CameraDesc::default();
    let snap = empty_snapshot(PhysicsMode::Mode3D, cam.clone());
    let pixels = renderer
        .render_to_rgba(&snap, &cam, 160, 120, None)
        .unwrap();
    let info = renderer.adapter_info();
    println!(
        "QUALITY_PROBE preset={} msaa={} scale={:.2} shadow={} render={}x{} len={} adapter={:?} backend={:?} device_type={:?}",
        q.preset,
        renderer.sample_count(),
        q.render_scale,
        q.shadow_map_size,
        rw,
        rh,
        pixels.len(),
        info.name,
        info.backend,
        info.device_type,
    );
    assert_eq!(QualitySettings::from_env(), q);
}

#[test]
fn manual_bloom_blur_passes_are_clamped_and_preserve_gpu_timestamps() {
    let manual = QualitySettings {
        bloom: true,
        bloom_blur_passes: 20,
        ..QualityPreset::High.settings()
    };
    let mut renderer = HeadlessRenderer::with_quality(manual).unwrap();
    assert_eq!(renderer.quality().bloom_blur_passes, MAX_BLOOM_BLUR_PASSES);

    let cam = CameraDesc {
        position: [0.0, 2.2, 6.0],
        target: [0.0, 0.6, 0.0],
        ..Default::default()
    };
    let mut snap = empty_snapshot(PhysicsMode::Mode3D, cam.clone());
    snap.lighting = LightingDesc {
        intensity: 1.0,
        shadows: true,
        ..Default::default()
    };
    let mut cube = make_entity(
        1,
        "cube",
        [0.0, 0.6, 0.0],
        RenderPrimitive::Box,
        [0.9, 0.5, 0.2, 1.0],
        [1.0, 1.0, 1.0],
    );
    cube.cast_shadow = true;
    cube.emissive = [2.0, 0.8, 0.2];
    snap.entities.push(cube);
    snap.point_lights.push(PointLightDesc {
        name: "spot".into(),
        position: [0.0, 4.0, 0.5],
        color: [1.0, 0.9, 0.7],
        intensity: 12.0,
        range: 12.0,
        direction: Some([0.0, -1.0, 0.0]),
        cone_deg: Some(45.0),
        shadow_caster: true,
    });
    snap.post_process = PostProcessDesc {
        tonemap: true,
        exposure: 1.0,
        bloom_intensity: 0.6,
        bloom_threshold: 0.8,
        ssao_intensity: 0.8,
        ssao_radius: 0.75,
        ..Default::default()
    };

    renderer.set_profiling_enabled(true);
    let pixels = renderer
        .render_to_rgba(&snap, &cam, 160, 120, None)
        .unwrap();
    assert_eq!(pixels.len(), 160 * 120 * 4);

    if renderer.gpu_timestamp_capabilities().supported {
        let gpu = renderer
            .last_frame_profile()
            .and_then(|p| p.gpu.as_ref())
            .expect("GPU timestamps collected");
        assert!(
            gpu.passes.iter().any(|p| p.name == "post_composite_hud"),
            "trailing post_composite_hud pass must not be truncated: {:?}",
            gpu.passes
        );
        assert_eq!(
            gpu.passes
                .iter()
                .filter(|p| p.name == "bloom_blur_h")
                .count(),
            MAX_BLOOM_BLUR_PASSES as usize
        );
        assert_eq!(
            gpu.passes
                .iter()
                .filter(|p| p.name == "bloom_blur_v")
                .count(),
            MAX_BLOOM_BLUR_PASSES as usize
        );
    }
}
