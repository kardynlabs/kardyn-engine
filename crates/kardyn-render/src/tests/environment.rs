use super::*;
use kardyn_core::ReflectionProbe;

#[test]
fn environment_independent_lighting_yaw_and_local_projection_render_on_gpu() {
    let dir = std::env::temp_dir().join(format!("kardyn-environment-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Facing -Z the background is blue. A flat mirror reflects the red +Z wall.
    // Off-axis walls are green so parallax is visible even on a single pixel.
    let mut pixels = Vec::with_capacity(128 * 64 * 4);
    for _ in 0..64 {
        for x in 0..128 {
            pixels.extend_from_slice(&match x {
                24..40 => [8, 8, 245, 255],
                88..104 => [245, 8, 8, 255],
                _ => [8, 245, 8, 255],
            });
        }
    }
    let mut encoder = png::Encoder::new(
        BufWriter::new(File::create(dir.join("room.png")).unwrap()),
        128,
        64,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();

    let mut renderer = HeadlessRenderer::new().unwrap();
    let mut mirror = make_entity(
        EntityId::new(0, 1),
        "panel",
        [0.; 3],
        RenderPrimitive::Box,
        [1.; 4],
        [1.5, 1.5, 0.25],
    );
    mirror.metallic = 1.;
    mirror.roughness = 0.04;
    let cam = CameraDesc {
        position: [0., 0., 5.],
        target: [0.; 3],
        up: [0., 1., 0.],
        fov_deg: 48.,
        ..Default::default()
    };
    let mut snap = WorldSnapshot {
        scene_name: "environment".into(),
        font: None,
        mode: PhysicsMode::Mode3D,
        tick: 1,
        elapsed_secs: 0.016,
        background: [0., 0., 0., 1.],
        camera: cam.clone(),
        lighting: LightingDesc {
            intensity: 0.,
            shadows: false,
            skybox: Some("room.png".into()),
            ibl_diffuse: 0.,
            ..Default::default()
        },
        post_process: Default::default(),
        point_lights: vec![],
        entities: vec![mirror],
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
        persistent_entities: vec![],
        logs: vec![],
    };
    let mut render = |scene: &WorldSnapshot| {
        let image = renderer
            .render_to_rgba(scene, &cam, 128, 96, Some(&dir))
            .unwrap();
        let pixel = |y| image.as_chunks::<4>().0[y * 128 + 64];
        (pixel(48usize), pixel(4))
    };
    let (red, blue) = render(&snap);
    assert!(
        red[0] > 160 && red[1] < 50 && blue[2] > 160,
        "{red:?} {blue:?}"
    );
    snap.lighting.environment_yaw_deg = 180.;
    let (rotated, sky) = render(&snap);
    assert!(
        rotated[2] > 160 && rotated[0] < 50 && sky[0] > 160,
        "{rotated:?} {sky:?}"
    );
    snap.lighting.environment_yaw_deg = 360.;
    assert_eq!(render(&snap), (red, blue));
    snap.lighting.ibl_specular = 0.;
    let dark = render(&snap).0;
    assert!(dark[..3].iter().all(|&v| v < 20), "{dark:?}");
    snap.lighting.ibl_diffuse = 1.;
    let diffuse = render(&snap).0;
    assert!(diffuse[0] > dark[0] + 60, "{diffuse:?}");
    snap.lighting.ibl_diffuse = 0.;
    snap.lighting.ibl_specular = 1.;
    let probe = |x| {
        Some(ReflectionProbe {
            center: [x, 0., 0.],
            half_extents: [3., 3., 1.2],
            fade: 0.2,
        })
    };
    snap.lighting.reflection_probe = probe(-1.75);
    let (green, unchanged_sky) = render(&snap);
    assert!(green[1] > 160 && green[0] < 50, "{green:?}");
    assert_eq!(blue, unchanged_sky);
    snap.entities[0].roughness = 1.;
    let rough = render(&snap).0;
    snap.lighting.reflection_probe = None;
    assert_eq!(rough, render(&snap).0);
    assert!(rough[0] < red[0], "{rough:?}");
    snap.entities[0].roughness = 0.04;
    snap.lighting.reflection_probe = probe(-2.96);
    let edge = render(&snap).0;
    assert!(edge[0] > 160 && edge[1] < green[1] / 2, "{edge:?}");
    snap.lighting.reflection_probe = probe(-5.);
    assert_eq!(render(&snap), (red, blue));
    snap.lighting.reflection_probe = None;
    snap.lighting.skybox = None;
    snap.lighting.ibl_specular = 0.;
    assert_eq!(render(&snap).0, dark);
    snap.lighting.ibl_specular = 1.;
    assert!(render(&snap).0[0] > 80);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn planar_reflection_renders_visible_geometry_only_on_the_floor() {
    let mut renderer = HeadlessRenderer::new().unwrap();
    // Box dimensions are half extents. Keep the top surface exactly at y = 0.
    let floor = make_entity(
        EntityId::new(0, 1),
        "surface",
        [0., -0.1, 0.],
        RenderPrimitive::Box,
        [0., 0., 0., 1.],
        [6., 0.1, 6.],
    );
    let cube = make_entity(
        EntityId::new(1, 1),
        "cube",
        [0., 1., 0.],
        RenderPrimitive::Box,
        [1., 0., 0., 1.],
        [0.5; 3],
    );
    let cam = CameraDesc {
        position: [0., 2., 5.],
        target: [0.; 3],
        up: [0., 1., 0.],
        fov_deg: 48.,
        ..Default::default()
    };
    let mut snap = WorldSnapshot {
        scene_name: "environment".into(),
        font: None,
        mode: PhysicsMode::Mode3D,
        tick: 1,
        elapsed_secs: 0.016,
        background: [0., 0., 0., 1.],
        camera: cam.clone(),
        lighting: LightingDesc {
            shadows: false,
            ..Default::default()
        },
        post_process: Default::default(),
        point_lights: vec![],
        entities: vec![floor, cube],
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
        persistent_entities: vec![],
        logs: vec![],
    };
    snap.post_process.tonemap = true;
    let mut render = |scene: &WorldSnapshot, width| {
        renderer
            .render_to_rgba(scene, &cam, width, 96, None)
            .unwrap()
    };
    let before = render(&snap, 128);
    let plane = kardyn_core::PlanarReflection {
        center: [0.; 3],
        half_extents: [6., 0.12, 6.],
        strength: 1.,
        ripple: 0.,
        water: false,
    };
    snap.lighting.planar_reflection = Some(plane);
    let enabled = render(&snap, 128);
    let red = |buf: &[u8]| {
        buf.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > p[1].saturating_add(40))
            .count()
    };
    let boundary = 48 * 128 * 4;
    assert_eq!(red(&enabled[..boundary]), red(&before[..boundary]));
    assert!(red(&enabled[boundary..]) > red(&before[boundary..]) + 40);
    snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
        water: true,
        ..plane
    });
    let water = render(&snap, 128);
    assert_ne!(&enabled[boundary..], &water[boundary..]);
    assert_eq!(render(&snap, 96).len(), 96 * 96 * 4);
    snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
        strength: 0.,
        ..plane
    });
    assert_eq!(render(&snap, 128), before);
    snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
        center: [100., 0., 0.],
        ..plane
    });
    assert_eq!(render(&snap, 128), before);

    // Switching a mirror on without post-processing must not switch the rest
    // of the scene to HDR compositing or change the background transfer curve.
    snap.post_process.tonemap = false;
    snap.background = [0.12, 0.18, 0.3, 1.];
    snap.lighting.planar_reflection = None;
    let direct = render(&snap, 128);
    snap.lighting.planar_reflection = Some(plane);
    let mirrored = render(&snap, 128);
    assert_eq!(&mirrored[..4], &direct[..4]);
    assert!(red(&mirrored[boundary..]) > red(&direct[boundary..]) + 40);

    // The object lies above the top edge but its virtual image is in view.
    snap.entities[1].position = [0., 3.5, -1.];
    let high = render(&snap, 128);
    assert_eq!(red(&high[..boundary]), 0);
    assert!(red(&high[boundary..]) > 20);
    // A submerged object between the virtual eye and the receiver must be clipped.
    snap.entities[1].position[1] = -1.;
    assert_eq!(red(&render(&snap, 128)), 0);

    // A low object outside the receiver box can still reflect inside it.
    // Increasing the receiver tolerance must not crop the object.
    snap.entities[1].position[1] = 0.35;
    snap.entities[1].render_size = [0.75, 0.3, 0.5];
    let bounded = kardyn_core::PlanarReflection {
        center: [0., 0., 2.],
        half_extents: [6., 0.01, 2.4],
        ..plane
    };
    snap.lighting.planar_reflection = Some(bounded);
    let narrow = render(&snap, 128);
    assert!(red(&narrow[boundary..]) > 20);
    snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
        half_extents: [6., 0.8, 2.4],
        ..bounded
    });
    assert_eq!(render(&snap, 128), narrow);

    // Looking down at water over a dark background should retain its base tint.
    snap.entities.truncate(1);
    snap.entities[0].color = [0., 0.8, 0., 1.];
    snap.background = [0., 0., 0., 1.];
    snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
        water: true,
        ..plane
    });
    let tinted = render(&snap, 128);
    assert!(tinted[(80 * 128 + 64) * 4 + 1] > 80);
    snap.lighting.planar_reflection = None;
    let no_mirror = render(&snap, 128);
    snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
        half_extents: [6., 2., 6.],
        ..plane
    });
    assert_eq!(render(&snap, 128), no_mirror);
}

#[test]
fn planar_reflection_capture_bounds_handle_clipping_ripples_and_culling() {
    let cam = CameraDesc {
        position: [0.0, 2.0, 5.0],
        target: [0.0, 2.2, -5.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 45.0,
        ..Default::default()
    };
    let view_proj = build_view_proj(PhysicsMode::Mode3D, &cam, 16.0 / 9.0);
    let inv_view_proj = view_proj.inverse();
    let flip = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
    let mirror_vp = flip * view_proj * flip;

    // A floor strictly below eye level projects into the lower half of the main view
    // and therefore into the upper portion of the Y-flipped capture target.
    let still = kardyn_core::PlanarReflection {
        center: [0.0, 0.0, -6.0],
        half_extents: [6.0, 0.05, 8.0],
        strength: 1.0,
        ripple: 0.0,
        water: false,
    };
    let cap = compute_planar_capture(
        still,
        Vec3::from_array(cam.position),
        view_proj,
        inv_view_proj,
        mirror_vp,
        (640, 360),
    )
    .expect("visible floor should produce a capture region");
    assert_eq!(cap.scissor[1], 0);
    assert!(
        cap.scissor[3] < 240,
        "scissor height {} should trim unused lower capture rows",
        cap.scissor[3]
    );
    // An object above the floor that reflects into the visible floor band is kept,
    // while a submerged object or one behind the camera is culled.
    assert!(cap.intersects_aabb(Vec3::new(0.0, 1.5, -10.0), Vec3::splat(0.5)));
    assert!(!cap.intersects_aabb(Vec3::new(0.0, -1.0, -10.0), Vec3::splat(0.5)));
    assert!(!cap.intersects_aabb(Vec3::new(0.0, 2.0, 25.0), Vec3::splat(0.5)));
    assert!(!cap.needs_clip(Vec3::new(0.0, 1.5, -10.0), Vec3::splat(0.5)));
    assert!(cap.needs_clip(Vec3::new(0.0, 0.1, -10.0), Vec3::splat(0.5)));

    // When looking downward at the floor, an object above the top edge of the main
    // frustum can still reflect onto the visible floor and must pass capture culling.
    let down_cam = CameraDesc {
        position: [0.0, 2.0, 5.0],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 48.0,
        ..Default::default()
    };
    let down_vp = build_view_proj(PhysicsMode::Mode3D, &down_cam, 128.0 / 96.0);
    let down_mvp = flip * down_vp * flip;
    let down_cap = compute_planar_capture(
        kardyn_core::PlanarReflection {
            center: [0.0, 0.0, 0.0],
            half_extents: [6.0, 0.12, 6.0],
            ..still
        },
        Vec3::from_array(down_cam.position),
        down_vp,
        down_vp.inverse(),
        down_mvp,
        (64, 48),
    )
    .expect("floor below downward camera should be visible");
    let main_frustum = Frustum::from_view_proj(down_vp);
    let high_pos = Vec3::new(0.0, 3.5, -1.0);
    assert!(!main_frustum.intersects_aabb(high_pos, Vec3::splat(0.5)));
    assert!(down_cap.intersects_aabb(high_pos, Vec3::splat(0.5)));

    // Ripples must expand the conservative scissor rect so perturbed UVs stay covered,
    // regardless of ripple sign.
    let rippled = compute_planar_capture(
        kardyn_core::PlanarReflection {
            ripple: 0.02,
            ..still
        },
        Vec3::from_array(cam.position),
        view_proj,
        inv_view_proj,
        mirror_vp,
        (640, 360),
    )
    .unwrap();
    assert!(rippled.scissor[3] > cap.scissor[3]);
    let neg_rippled = compute_planar_capture(
        kardyn_core::PlanarReflection {
            ripple: -0.02,
            ..still
        },
        Vec3::from_array(cam.position),
        view_proj,
        inv_view_proj,
        mirror_vp,
        (640, 360),
    )
    .unwrap();
    assert_eq!(neg_rippled.scissor, rippled.scissor);

    // Non-finite reflection parameters and negative receiver extents are rejected cleanly.
    for invalid in [
        kardyn_core::PlanarReflection {
            ripple: f32::NAN,
            ..still
        },
        kardyn_core::PlanarReflection {
            strength: f32::NAN,
            ..still
        },
        kardyn_core::PlanarReflection {
            half_extents: [6.0, -0.1, 8.0],
            ..still
        },
    ] {
        assert!(
            compute_planar_capture(
                invalid,
                Vec3::from_array(cam.position),
                view_proj,
                inv_view_proj,
                mirror_vp,
                (640, 360),
            )
            .is_none()
        );
    }

    // A receiver straddling the camera near plane must clip cleanly without dropping out.
    let near_straddle = compute_planar_capture(
        kardyn_core::PlanarReflection {
            center: [0.0, 0.0, 4.9],
            half_extents: [8.0, 0.05, 8.0],
            ..still
        },
        Vec3::from_array(cam.position),
        view_proj,
        inv_view_proj,
        mirror_vp,
        (640, 360),
    );
    assert!(near_straddle.is_some());

    // A huge receiver behind the frustum corner must be rejected even if individual planes pass.
    let off_corner = compute_planar_capture(
        kardyn_core::PlanarReflection {
            center: [40.0, 0.0, 4.0],
            half_extents: [10.0, 0.05, 10.0],
            ..still
        },
        Vec3::from_array(cam.position),
        view_proj,
        inv_view_proj,
        mirror_vp,
        (640, 360),
    );
    assert!(off_corner.is_none());
}

#[test]
fn planar_reflection_preserves_quality_modes_ripples_occlusion_and_profiler_pass() {
    let floor = make_entity(
        EntityId::new(0, 1),
        "floor",
        [0.0, -0.1, 0.0],
        RenderPrimitive::Box,
        [0.02, 0.02, 0.02, 1.0],
        [6.0, 0.1, 6.0],
    );
    let cube = make_entity(
        EntityId::new(1, 1),
        "cube",
        [0.0, 1.0, -3.0],
        RenderPrimitive::Box,
        [1.0, 0.0, 0.0, 1.0],
        [0.8, 0.8, 0.8],
    );
    let mut fg = make_entity(
        EntityId::new(2, 1),
        "viewmodel",
        [0.0, 0.38, -1.2],
        RenderPrimitive::Box,
        [0.0, 1.0, 0.0, 1.0],
        [0.12, 0.12, 0.12],
    );
    fg.camera_space = true;
    // Grazing camera angle so water Fresnel reflectivity is strong across the floor.
    let cam = CameraDesc {
        position: [0.0, 0.85, 5.5],
        target: [0.0, 0.4, -2.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 48.0,
        ..Default::default()
    };
    let plane = kardyn_core::PlanarReflection {
        center: [0.0, 0.0, 0.0],
        half_extents: [6.0, 0.1, 6.0],
        strength: 1.0,
        ripple: 0.015,
        water: true,
    };
    let mut snap = WorldSnapshot {
        scene_name: "reflection-regression".into(),
        font: None,
        mode: PhysicsMode::Mode3D,
        tick: 1,
        elapsed_secs: 0.5,
        background: [0.0, 0.0, 0.0, 1.0],
        camera: cam.clone(),
        lighting: LightingDesc {
            shadows: false,
            planar_reflection: Some(plane),
            ..Default::default()
        },
        post_process: Default::default(),
        point_lights: vec![],
        entities: vec![floor, cube, fg],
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
        persistent_entities: vec![],
        logs: vec![],
    };
    let red_count = |buf: &[u8]| {
        buf.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > p[1].saturating_add(40) && p[0] > p[2].saturating_add(40))
            .count()
    };
    let green_count = |buf: &[u8]| {
        buf.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] > p[0].saturating_add(40) && p[1] > p[2].saturating_add(40))
            .count()
    };

    // Exercise High (4x MSAA, 1.0x), Medium (1x MSAA, 0.75x) and Low (1x MSAA, 0.5x)
    // in both post-processed HDR and direct LDR paths, verifying profiler reporting.
    for preset in [
        QualityPreset::High,
        QualityPreset::Medium,
        QualityPreset::Low,
    ] {
        let mut renderer = HeadlessRenderer::with_quality(preset.settings()).unwrap();
        renderer.set_profiling_enabled(true);
        for tonemap in [true, false] {
            snap.post_process.tonemap = tonemap;
            snap.lighting.planar_reflection = Some(plane);
            let with_refl = renderer
                .render_to_rgba(&snap, &cam, 240, 160, None)
                .unwrap();
            let half = 80 * 240 * 4;
            assert!(
                red_count(&with_refl[half..]) > 40,
                "expected reflected red pixels for {preset:?} tonemap={tonemap}"
            );
            assert!(
                green_count(&with_refl[..half]) > 20,
                "camera_space viewmodel should render in upper main view"
            );
            assert_eq!(
                green_count(&with_refl[half..]),
                0,
                "camera_space viewmodel must not appear in planar reflection"
            );
            if renderer.gpu_timestamp_capabilities().supported {
                let gpu = renderer
                    .last_frame_profile()
                    .and_then(|p| p.gpu.as_ref())
                    .expect("GPU profile");
                let cap_pass = gpu
                    .passes
                    .iter()
                    .find(|p| p.name == "planar_reflection")
                    .expect("planar_reflection pass timestamp missing");
                assert!(cap_pass.duration_ms >= 0.0 && cap_pass.duration_ms.is_finite());
                assert!(gpu.total_pass_ms >= cap_pass.duration_ms);
            }

            // Disabling or moving the receiver offscreen must omit the capture pass.
            snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
                center: [100.0, 0.0, 0.0],
                ..plane
            });
            let _ = renderer
                .render_to_rgba(&snap, &cam, 240, 160, None)
                .unwrap();
            if renderer.gpu_timestamp_capabilities().supported {
                let gpu = renderer
                    .last_frame_profile()
                    .and_then(|p| p.gpu.as_ref())
                    .expect("GPU profile");
                assert!(
                    !gpu.passes.iter().any(|p| p.name == "planar_reflection"),
                    "offscreen receiver should skip planar_reflection pass"
                );
            }
        }
    }

    // Main-pass box occlusion culling stays active while an occluded object still reflects.
    let mut renderer = HeadlessRenderer::new().unwrap();
    let steep_cam = CameraDesc {
        position: [0.0, 2.0, 5.0],
        target: [0.0, 0.2, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 48.0,
        ..Default::default()
    };
    snap.camera = steep_cam.clone();
    snap.post_process.tonemap = true;
    snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
        ripple: 0.0,
        water: false,
        ..plane
    });
    // Place a tall blue wall between the camera and the upper cube so the main view
    // hides the cube, while the virtual eye under y = 0 sees it above the wall's base.
    let mut wall = make_entity(
        EntityId::new(3, 1),
        "occluder",
        [0.0, 2.3, 2.5],
        RenderPrimitive::Box,
        [0.0, 0.0, 0.6, 1.0],
        [2.5, 1.1, 0.1],
    );
    wall.cast_shadow = false;
    snap.entities = vec![
        snap.entities[0].clone(),
        make_entity(
            EntityId::new(1, 1),
            "hidden_cube",
            [0.0, 2.3, -0.5],
            RenderPrimitive::Box,
            [1.0, 0.0, 0.0, 1.0],
            [0.45, 0.45, 0.45],
        ),
        wall,
    ];
    let occluded = renderer
        .render_to_rgba(&snap, &steep_cam, 240, 160, None)
        .unwrap();
    assert!(
        renderer.instance_stats().occluded_sections > 0,
        "main pass should retain box occlusion culling with planar reflections enabled"
    );
    let half = 80 * 240 * 4;
    assert_eq!(red_count(&occluded[..half]), 0);
    assert!(
        red_count(&occluded[half..]) > 20,
        "object occluded from main eye must still reflect on the floor"
    );

    // Skinned meshes reflect when above the plane and cull cleanly when parked underground.
    let anim_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/animated-3d");
    let mut arm = make_entity(
        EntityId::new(4, 1),
        "arm",
        [0.0, 0.2, 0.0],
        RenderPrimitive::Mesh,
        [1.0, 0.1, 0.1, 1.0],
        [1.0, 1.0, 1.0],
    );
    arm.mesh_path = Some("assets/robot_arm.gltf".into());
    arm.animation = Some(AnimationState {
        clip: Some("wave".into()),
        time: 0.25,
        playing: true,
        looping: true,
        ..Default::default()
    });
    snap.entities = vec![snap.entities[0].clone(), arm];
    let skinned_above = renderer
        .render_to_rgba(&snap, &steep_cam, 160, 120, Some(&anim_root))
        .unwrap();
    let half_small = 60 * 160 * 4;
    assert!(
        red_count(&skinned_above[half_small..]) > 20,
        "skinned mesh above plane should appear in reflection"
    );
    snap.entities[1].position[1] = -40.0;
    let skinned_below = renderer
        .render_to_rgba(&snap, &steep_cam, 160, 120, Some(&anim_root))
        .unwrap();
    assert_eq!(
        red_count(&skinned_below),
        0,
        "skinned mesh below plane should be culled from main and reflection"
    );
}

#[test]
fn planar_reflection_invalidates_mirror_env_on_skybox_eviction_and_resize() {
    let dir = std::env::temp_dir().join(format!(
        "kardyn-mirror-env-invalidate-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sky_path = dir.join("sky.png");
    write_solid_png(&sky_path, 64, 32, [240, 20, 20, 255]);

    let floor = make_entity(
        EntityId::new(0, 1),
        "floor",
        [0.0, -0.1, 0.0],
        RenderPrimitive::Box,
        [0.02, 0.02, 0.02, 1.0],
        [6.0, 0.1, 6.0],
    );
    let cam = CameraDesc {
        position: [0.0, 2.0, 5.0],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 48.0,
        ..Default::default()
    };
    let plane = kardyn_core::PlanarReflection {
        center: [0.0, 0.0, 0.0],
        half_extents: [6.0, 0.12, 6.0],
        strength: 1.0,
        ripple: 0.0,
        water: false,
    };
    let mut snap = WorldSnapshot {
        scene_name: "mirror-env-invalidate".into(),
        font: None,
        mode: PhysicsMode::Mode3D,
        tick: 1,
        elapsed_secs: 0.016,
        background: [0.0, 0.0, 0.0, 1.0],
        camera: cam.clone(),
        lighting: LightingDesc {
            intensity: 0.0,
            shadows: false,
            skybox: Some("sky.png".into()),
            planar_reflection: Some(plane),
            ..Default::default()
        },
        post_process: kardyn_core::PostProcessDesc {
            tonemap: true,
            ..Default::default()
        },
        point_lights: vec![],
        entities: vec![floor],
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
        persistent_entities: vec![],
        logs: vec![],
    };
    let red_count = |buf: &[u8]| {
        buf.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > p[1].saturating_add(40) && p[0] > p[2].saturating_add(40))
            .count()
    };
    let blue_count = |buf: &[u8]| {
        buf.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[2] > p[0].saturating_add(40) && p[2] > p[1].saturating_add(40))
            .count()
    };

    let mut renderer = HeadlessRenderer::new().unwrap();
    let red_px = renderer
        .render_to_rgba(&snap, &cam, 128, 96, Some(&dir))
        .unwrap();
    assert!(renderer.core.mirror.is_some());
    let half = 48 * 128 * 4;
    assert!(red_count(&red_px[half..]) > 100);
    assert_eq!(blue_count(&red_px[half..]), 0);

    // Invalidating the skybox must drop cached mirror bind groups immediately so the
    // evicted environment texture is released and cannot be reused after a reload.
    assert!(renderer.invalidate_asset(&sky_path));
    assert!(renderer.core.mirror.is_none());

    write_solid_png(&sky_path, 64, 32, [20, 20, 240, 255]);
    let blue_px = renderer
        .render_to_rgba(&snap, &cam, 128, 96, Some(&dir))
        .unwrap();
    assert!(renderer.core.mirror.is_some());
    assert!(blue_count(&blue_px[half..]) > 100);
    assert_eq!(red_count(&blue_px[half..]), 0);

    // Resizing when reflections are disabled must release stale-sized mirror targets.
    snap.lighting.planar_reflection = None;
    let _ = renderer
        .render_to_rgba(&snap, &cam, 160, 120, Some(&dir))
        .unwrap();
    assert!(renderer.core.mirror.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}
