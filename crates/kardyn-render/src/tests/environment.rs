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
