use kardyn_core::{
    AnimationState, CameraDesc, EntityId, EntitySnapshot, LightingDesc, PhysicsMode,
    RenderPrimitive, TileVisualQuad, WorldSnapshot,
};
use kardyn_render::{
    AssetCache, AssetStreamState, AssetStreamer, HeadlessRenderer, StreamAssetKind, StreamConfig,
    StreamPrefetcher, StreamStatus, StreamSubmit, WindowHost,
};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(1);
        let dir = std::env::temp_dir().join(format!(
            "kardyn-stream-int-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_png(path: &Path, w: u32, h: u32, rgba: [u8; 4]) {
    let file = File::create(path).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        data.extend_from_slice(&rgba);
    }
    writer.write_image_data(&data).unwrap();
}

fn bc7_ktx2_fixture(width: u32, srgb: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; 336];
    bytes[..12].copy_from_slice(b"\xabKTX 20\xbb\r\n\x1a\n");
    for (i, word) in [
        if srgb { 146u32 } else { 145 },
        1,
        width,
        8,
        0,
        0,
        1,
        4,
        0,
        176,
        44,
    ]
    .into_iter()
    .enumerate()
    {
        bytes[12 + i * 4..16 + i * 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes[176..196].copy_from_slice(&[
        44,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        2,
        0,
        40,
        0,
        134,
        1,
        if srgb { 2 } else { 1 },
        0,
        3,
        3,
        0,
        0,
    ]);
    bytes[196] = 16;
    bytes[206] = 127;
    bytes[216..220].fill(255);
    for (i, offset) in [272, 256, 240, 224].into_iter().enumerate() {
        let size = if i == 0 { 64 } else { 16 };
        let index = ktx2::LevelIndex {
            byte_offset: offset as u64,
            byte_length: size as u64,
            uncompressed_byte_length: size as u64,
        };
        bytes[80 + 24 * i..104 + 24 * i].copy_from_slice(&index.as_bytes());
        let red = (i as u128 + 1) * 16;
        let block = 64u128 | red << 7 | red << 14 | 127 << 49 | 127 << 56;
        for chunk in bytes[offset..offset + size].as_chunks_mut::<16>().0 {
            chunk.copy_from_slice(&block.to_le_bytes());
        }
    }
    bytes
}

fn write_triangle_gltf(
    dir: &Path,
    stem: &str,
    x_offset: f32,
    color: [f32; 4],
) -> (PathBuf, PathBuf) {
    let bin_name = format!("{stem}.bin");
    let bin_path = dir.join(&bin_name);
    let gltf_path = dir.join(format!("{stem}.gltf"));
    let positions: [[f32; 3]; 3] = [
        [x_offset - 1.2, -1.2, 0.0],
        [x_offset + 1.2, -1.2, 0.0],
        [x_offset, 1.4, 0.0],
    ];
    let normals: [[f32; 3]; 3] = [[0.0, 0.0, 1.0]; 3];
    let indices: [u16; 3] = [0, 1, 2];

    let mut bin = Vec::new();
    for p in positions {
        for v in p {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let norm_off = bin.len();
    for n in normals {
        for v in n {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let idx_off = bin.len();
    for i in indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    std::fs::write(&bin_path, &bin).unwrap();

    let min_x = x_offset - 1.2;
    let max_x = x_offset + 1.2;
    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "materials": [{{
    "doubleSided": true,
    "pbrMetallicRoughness": {{
      "baseColorFactor": [{}, {}, {}, {}],
      "metallicFactor": 0.0,
      "roughnessFactor": 0.9
    }}
  }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1 }},
      "indices": 2,
      "material": 0,
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "{bin_name}", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": {norm_off}, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": {idx_off}, "byteLength": 6 }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [{min_x}, -1.2, 0.0], "max": [{max_x}, 1.4, 0.0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR" }}
  ]
}}"#,
        color[0],
        color[1],
        color[2],
        color[3],
        bin.len()
    );
    std::fs::write(&gltf_path, json).unwrap();
    (gltf_path, bin_path)
}

fn base_entity(id: EntityId, name: &str, pos: [f32; 3], prim: RenderPrimitive) -> EntitySnapshot {
    EntitySnapshot {
        npc: None,
        combat: None,
        id,
        name: name.into(),
        tags: vec![],
        position: pos,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
        heightfield: None,
        terrain: None,
        primitive: Some(prim),
        color: [1.0; 4],
        render_size: [1.0; 3],
        mesh_path: None,
        texture_path: None,
        normal_texture_path: None,
        metallic_roughness_texture_path: None,
        normal_scale: 1.0,
        emissive: [0.0; 3],
        uv_rect: [0.0, 0.0, 1.0, 1.0],
        metallic: 0.0,
        roughness: 0.5,
        camera_space: false,
        cast_shadow: false,
        alpha_mode: None,
        alpha_cutoff: 0.5,
        double_sided: false,
        animation: None,
    }
}

fn base_snapshot(
    mode: PhysicsMode,
    cam: CameraDesc,
    entities: Vec<EntitySnapshot>,
) -> WorldSnapshot {
    WorldSnapshot {
        scene_name: "streaming-integration".into(),
        font: None,
        mode,
        tick: 1,
        elapsed_secs: 0.45,
        background: [0.05, 0.07, 0.12, 1.0],
        camera: cam,
        lighting: LightingDesc::default(),
        post_process: Default::default(),
        point_lights: vec![],
        entities,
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
fn headless_default_is_synchronous_and_deterministic_for_skinned_gltf() {
    let foundry_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/foundry-3d");
    let cam = CameraDesc {
        position: [0.0, 2.2, 5.5],
        target: [0.0, 1.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 48.0,
        ..Default::default()
    };
    let mut arm = base_entity(
        EntityId::new(1, 1),
        "arm",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Mesh,
    );
    arm.mesh_path = Some("assets/robot_arm.gltf".into());
    arm.animation = Some(AnimationState {
        clip: Some("wave".into()),
        playing: true,
        looping: true,
        speed: 1.0,
        time: 0.45,
        ..Default::default()
    });
    let snap = base_snapshot(PhysicsMode::Mode3D, cam.clone(), vec![arm]);

    let mut r1 = HeadlessRenderer::new().expect("headless renderer");
    let mut r2 = HeadlessRenderer::new().expect("headless renderer");
    assert!(!r1.is_streaming_enabled());
    assert!(r1.streaming_status().is_none());

    let px1 = r1
        .render_to_rgba(&snap, &cam, 140, 100, Some(&foundry_root))
        .unwrap();
    let px2 = r2
        .render_to_rgba(&snap, &cam, 140, 100, Some(&foundry_root))
        .unwrap();
    assert_eq!(px1, px2);
}

#[test]
fn public_prefetch_api_warms_3d_skinned_mesh_and_2d_tiles_from_background_thread() {
    let foundry_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/foundry-3d");
    let dir = TempDir::new("prefetch");
    let tile_png = dir.path().join("tile.png");
    write_png(&tile_png, 8, 8, [60, 210, 120, 255]);

    let cam_3d = CameraDesc {
        position: [0.0, 2.2, 5.5],
        target: [0.0, 1.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 48.0,
        ..Default::default()
    };
    let mut arm = base_entity(
        EntityId::new(1, 1),
        "arm",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Mesh,
    );
    arm.mesh_path = Some("assets/robot_arm.gltf".into());
    arm.animation = Some(AnimationState {
        clip: Some("wave".into()),
        playing: true,
        looping: true,
        speed: 1.0,
        time: 0.45,
        ..Default::default()
    });
    let snap_3d = base_snapshot(PhysicsMode::Mode3D, cam_3d.clone(), vec![arm]);

    let mut sync_renderer = HeadlessRenderer::new().expect("headless renderer");
    let expected_3d = sync_renderer
        .render_to_rgba(&snap_3d, &cam_3d, 140, 100, Some(&foundry_root))
        .unwrap();

    // Prefetch 3D snapshot from a separate thread using StreamPrefetcher.
    let mut streamed = HeadlessRenderer::new().expect("headless renderer");
    streamed
        .enable_streaming(StreamConfig::default().with_max_workers(2))
        .unwrap();
    let prefetcher = streamed.streaming_prefetcher().unwrap();
    let snap_clone = snap_3d.clone();
    let root_clone = foundry_root.clone();
    let report =
        thread::spawn(move || prefetcher.prefetch_snapshot(&snap_clone, Some(&root_clone)))
            .join()
            .unwrap();
    assert_eq!(report.queued, 1);

    let done = streamed.wait_for_streaming(Duration::from_secs(10));
    assert!(!done.timed_out);
    assert_eq!(done.meshes_committed, 1);

    // Frame 1 immediately renders the prefetched skinned mesh with zero in-flight work.
    let actual_3d = streamed
        .render_to_rgba(&snap_3d, &cam_3d, 140, 100, Some(&foundry_root))
        .unwrap();
    assert_eq!(actual_3d, expected_3d);
    assert_eq!(streamed.streaming_status().unwrap().in_flight, 0);

    // Also verify 2D tilemap texture streaming and prefetch.
    let cam_2d = CameraDesc {
        position: [0.0, 0.0, 5.0],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        ortho_height: 4.0,
        ..Default::default()
    };
    let mut snap_2d = base_snapshot(PhysicsMode::Mode2D, cam_2d.clone(), vec![]);
    snap_2d.tile_visuals.push(TileVisualQuad {
        position: [0.0, 0.0],
        half_size: 1.5,
        color: [1.0; 4],
        texture_path: Some("tile.png".into()),
        uv_rect: [0.0, 0.0, 1.0, 1.0],
    });
    let expected_2d = sync_renderer
        .render_to_rgba(&snap_2d, &cam_2d, 96, 96, Some(dir.path()))
        .unwrap();
    let p2d = streamed.prefetch_snapshot(&snap_2d, Some(dir.path()));
    assert_eq!(p2d.queued, 1);
    let done_2d = streamed.wait_for_streaming(Duration::from_secs(5));
    assert_eq!(done_2d.textures_committed, 1);
    let actual_2d = streamed
        .render_to_rgba(&snap_2d, &cam_2d, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(actual_2d, expected_2d);
}

#[test]
fn standalone_asset_streamer_populates_and_invalidates_asset_cache() {
    let dir = TempDir::new("standalone");
    let tex = dir.path().join("sprite.png");
    write_png(&tex, 8, 8, [250, 180, 30, 255]);
    let gltf = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/foundry-3d/assets/robot_arm.gltf");

    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(StreamConfig::default().with_max_workers(2)).unwrap();

    assert_eq!(streamer.prefetch_texture(&tex), StreamSubmit::Queued);
    assert_eq!(streamer.prefetch_mesh(&gltf), StreamSubmit::Queued);
    assert_eq!(
        streamer.prefetch_texture(&tex),
        StreamSubmit::AlreadyInFlight
    );

    let done = streamer.wait_idle(&mut cache, Duration::from_secs(10));
    assert!(!done.timed_out);
    assert_eq!(done.textures_committed, 1);
    assert_eq!(done.meshes_committed, 1);

    assert!(matches!(
        streamer.asset_state(StreamAssetKind::Texture, &tex),
        AssetStreamState::Ready { .. }
    ));
    assert!(matches!(
        streamer.asset_state(StreamAssetKind::Mesh, &gltf),
        AssetStreamState::Ready { .. }
    ));

    // Reuse the existing AssetCache directly.
    let (_, img) = cache.load_png(&tex).unwrap();
    assert_eq!(&img.pixels[0..4], &[250, 180, 30, 255]);
    let (_, mesh) = cache.load_gltf(&gltf).unwrap();
    assert!(mesh.supports_gpu_skinning());

    // Invalidation removes from AssetCache and allows clean re-streaming.
    assert!(streamer.invalidate_path(&mut cache, &tex));
    assert_eq!(
        streamer.asset_state(StreamAssetKind::Texture, &tex),
        AssetStreamState::NotTracked
    );
    assert_eq!(streamer.prefetch_texture(&tex), StreamSubmit::Queued);
    let reload = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(reload.textures_committed, 1);
}

#[test]
fn public_api_streams_png_bc7_skybox_and_gltf_with_hot_reload_and_error_recovery() {
    let dir = TempDir::new("full_cycle");
    let wall_png = dir.path().join("wall.png");
    let sky_png = dir.path().join("sky.png");
    let bc7_path = dir.path().join("panel.ktx2");
    write_png(&wall_png, 16, 16, [235, 30, 30, 255]);
    write_png(&sky_png, 64, 32, [205, 65, 220, 255]);
    std::fs::write(&bc7_path, bc7_ktx2_fixture(8, true)).unwrap();
    let (gltf_path, bin_path) =
        write_triangle_gltf(dir.path(), "prop", -1.4, [0.15, 0.9, 0.25, 1.0]);

    let cam = CameraDesc {
        position: [0.0, 0.2, 5.2],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut box_png = base_entity(
        EntityId::new(1, 1),
        "wall",
        [1.5, 0.0, 0.0],
        RenderPrimitive::Box,
    );
    box_png.render_size = [1.3, 1.3, 1.3];
    box_png.texture_path = Some("wall.png".into());

    let mut box_bc7 = base_entity(
        EntityId::new(2, 1),
        "panel",
        [0.0, -1.2, 0.0],
        RenderPrimitive::Box,
    );
    box_bc7.texture_path = Some("panel.ktx2".into());

    let mut prop = base_entity(
        EntityId::new(3, 1),
        "prop",
        [0.0, 0.2, 0.0],
        RenderPrimitive::Mesh,
    );
    prop.mesh_path = Some("prop.gltf".into());

    let mut snap = base_snapshot(
        PhysicsMode::Mode3D,
        cam.clone(),
        vec![box_png, box_bc7, prop],
    );
    snap.lighting.skybox = Some("sky.png".into());

    let mut sync = HeadlessRenderer::new().expect("headless renderer");
    let expected = sync
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();

    let mut streamed = HeadlessRenderer::new().expect("headless renderer");
    streamed
        .enable_streaming(
            StreamConfig::default()
                .with_max_workers(2)
                .with_max_in_flight(16),
        )
        .unwrap();
    let pre = streamed.prefetch_snapshot(&snap, Some(dir.path()));
    assert_eq!(pre.queued, 4);
    let done = streamed.wait_for_streaming(Duration::from_secs(10));
    assert!(!done.timed_out);
    assert_eq!(done.textures_committed, 3);
    assert_eq!(done.meshes_committed, 1);

    let px1 = streamed
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    assert_eq!(px1, expected);

    // Hot reload PNG + external glTF .bin and verify GPU caches update cleanly.
    thread::sleep(Duration::from_millis(25));
    write_png(&wall_png, 24, 24, [25, 50, 240, 255]);
    let mut bin = std::fs::read(&bin_path).unwrap();
    let moved: [[f32; 3]; 3] = [[-0.5, 0.5, 0.0], [0.7, 0.5, 0.0], [0.1, 1.9, 0.0]];
    for (vi, p) in moved.iter().enumerate() {
        for (ci, v) in p.iter().enumerate() {
            let off = (vi * 3 + ci) * 4;
            bin[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    std::fs::write(&bin_path, &bin).unwrap();

    let reload = streamed.check_asset_hot_reload();
    assert_eq!(reload.queued, 2);
    let done_reload = streamed.wait_for_streaming(Duration::from_secs(10));
    assert_eq!(done_reload.textures_committed, 1);
    assert_eq!(done_reload.meshes_committed, 1);
    assert_eq!(streamed.streaming_status().unwrap().total_reloads, 2);

    let expected_updated = sync
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    let px2 = streamed
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    assert_eq!(px2, expected_updated);
    assert_ne!(px2, px1);

    // Invalidation + corrupt file error handling + recovery.
    assert!(streamed.invalidate_asset(&wall_png));
    assert_eq!(
        streamed.asset_stream_state(StreamAssetKind::Texture, &wall_png),
        AssetStreamState::NotTracked
    );
    std::fs::write(&wall_png, b"not a valid png").unwrap();
    let _ = streamed
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    let err_done = streamed.wait_for_streaming(Duration::from_secs(5));
    assert_eq!(err_done.failed, 1);
    assert!(matches!(
        streamed.asset_stream_state(StreamAssetKind::Texture, &wall_png),
        AssetStreamState::Failed {
            has_fallback: false,
            attempts: 1,
            ..
        }
    ));

    // Restoring valid PNG clears error automatically on next frame.
    thread::sleep(Duration::from_millis(25));
    write_png(&wall_png, 16, 16, [25, 50, 240, 255]);
    let _ = streamed
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    let recovered = streamed.wait_for_streaming(Duration::from_secs(5));
    assert_eq!(recovered.textures_committed, 1);
    assert!(streamed.streaming_status().unwrap().errors.is_empty());

    // Disable returns to synchronous mode cleanly.
    streamed.invalidate_all_assets();
    streamed.disable_streaming();
    assert!(!streamed.is_streaming_enabled());
    assert!(streamed.streaming_status().is_none());
    let _ = gltf_path;
}

struct DefaultHost;

impl WindowHost for DefaultHost {
    fn fixed_dt(&self) -> f32 {
        1.0 / 60.0
    }
    fn step_tick(&mut self, _: &BTreeSet<String>) -> anyhow::Result<()> {
        Ok(())
    }
    fn check_hot_reload(&mut self) -> anyhow::Result<bool> {
        Ok(false)
    }
    fn snapshot(&self) -> WorldSnapshot {
        base_snapshot(PhysicsMode::Mode3D, CameraDesc::default(), vec![])
    }
    fn on_reset(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
    fn on_exit(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}

struct OptInStreamingHost {
    updates: usize,
}

impl WindowHost for OptInStreamingHost {
    fn fixed_dt(&self) -> f32 {
        1.0 / 60.0
    }
    fn step_tick(&mut self, _: &BTreeSet<String>) -> anyhow::Result<()> {
        Ok(())
    }
    fn check_hot_reload(&mut self) -> anyhow::Result<bool> {
        Ok(false)
    }
    fn snapshot(&self) -> WorldSnapshot {
        base_snapshot(PhysicsMode::Mode3D, CameraDesc::default(), vec![])
    }
    fn streaming_config(&self) -> Option<StreamConfig> {
        Some(StreamConfig::default().with_max_workers(2))
    }
    fn on_streaming_update(&mut self, _status: &StreamStatus, _prefetcher: &StreamPrefetcher) {
        self.updates += 1;
    }
    fn on_reset(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
    fn on_exit(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}

#[test]
fn window_host_streaming_is_opt_in_by_default() {
    let default_host = DefaultHost;
    assert!(default_host.streaming_config().is_none());

    let mut opt_in = OptInStreamingHost { updates: 0 };
    assert_eq!(opt_in.streaming_config().unwrap().max_workers, 2);
    let streamer = AssetStreamer::new(StreamConfig::default().with_max_workers(1)).unwrap();
    let status = streamer.status();
    let prefetcher = streamer.prefetcher();
    opt_in.on_streaming_update(&status, &prefetcher);
    assert_eq!(opt_in.updates, 1);
}

#[test]
fn bc7_reload_color_space_mismatch_keeps_fallback_and_recovers_on_slot_rebind() {
    let dir = TempDir::new("bc7_rebind");
    let tex_path = dir.path().join("surface.ktx2");
    std::fs::write(&tex_path, bc7_ktx2_fixture(8, true)).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&tex_path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_010))
        .unwrap();

    let cam = CameraDesc {
        position: [0.0, 0.0, 4.2],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut albedo_ent = base_entity(
        EntityId::new(1, 1),
        "surface_albedo",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
    );
    albedo_ent.render_size = [1.6, 1.6, 1.6];
    albedo_ent.texture_path = Some("surface.ktx2".into());
    let albedo_snap = base_snapshot(PhysicsMode::Mode3D, cam.clone(), vec![albedo_ent]);

    let mut sync = HeadlessRenderer::new().expect("headless renderer");
    let expected_srgb = sync
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();

    let mut streamed = HeadlessRenderer::new().expect("headless renderer");
    streamed
        .enable_streaming(StreamConfig::default().with_max_workers(2))
        .unwrap();
    assert_eq!(streamed.prefetch_texture(&tex_path), StreamSubmit::Queued);
    let init = streamed.wait_for_streaming(Duration::from_secs(5));
    assert!(!init.timed_out);
    assert_eq!(init.textures_committed, 1);

    let px_initial = streamed
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(px_initial, expected_srgb);

    // Hot-reload surface.ktx2 to linear BC7 while still bound to sRGB albedo.
    std::fs::write(&tex_path, bc7_ktx2_fixture(8, false)).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&tex_path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_020))
        .unwrap();

    let reload = streamed.check_asset_hot_reload();
    assert_eq!(reload.queued, 1);
    assert_eq!(reload.deduplicated, 0);
    let reload_done = streamed.wait_for_streaming(Duration::from_secs(5));
    assert!(!reload_done.timed_out);
    assert_eq!(reload_done.textures_committed, 1);

    // Render fails GPU upload for albedo but keeps prior sRGB pixels and reports has_fallback.
    let px_fallback = streamed
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(px_fallback, expected_srgb);

    let st_failed = streamed.streaming_status().unwrap();
    assert_eq!(st_failed.cached_textures, 1);
    assert_eq!(st_failed.total_completed, 1);
    assert_eq!(st_failed.total_reloads, 0);
    assert_eq!(st_failed.total_failed, 1);
    assert_eq!(st_failed.errors.len(), 1);
    assert!(st_failed.errors[0].has_fallback);
    assert_eq!(st_failed.errors[0].attempts, 1);
    assert!(matches!(
        streamed.asset_stream_state(StreamAssetKind::Texture, &tex_path),
        AssetStreamState::Failed {
            has_fallback: true,
            attempts: 1,
            ..
        }
    ));

    // Repeated frames and hot-reload checks do not spam failures or duplicate submissions.
    for _ in 0..3 {
        let px_repeat = streamed
            .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
            .unwrap();
        assert_eq!(px_repeat, expected_srgb);
    }
    let repeat_check = streamed.check_asset_hot_reload();
    assert_eq!(repeat_check.queued, 0);
    assert_eq!(repeat_check.deduplicated, 0);
    assert_eq!(repeat_check.already_failed, 1);
    let st_after_repeat = streamed.streaming_status().unwrap();
    assert_eq!(st_after_repeat.total_failed, 1);
    assert_eq!(st_after_repeat.total_deduplicated, 0);
    assert_eq!(st_after_repeat.errors[0].attempts, 1);

    // Move surface.ktx2 to a linear normal map slot with NO disk edit: error clears and matches sync.
    let mut normal_ent = base_entity(
        EntityId::new(1, 1),
        "surface_normal",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
    );
    normal_ent.render_size = [1.6, 1.6, 1.6];
    normal_ent.normal_texture_path = Some("surface.ktx2".into());
    let normal_snap = base_snapshot(PhysicsMode::Mode3D, cam.clone(), vec![normal_ent]);

    let expected_linear = sync
        .render_to_rgba(&normal_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let px_rebound = streamed
        .render_to_rgba(&normal_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(px_rebound, expected_linear);

    let st_recovered = streamed.streaming_status().unwrap();
    assert!(st_recovered.errors.is_empty());
    assert_eq!(st_recovered.cached_textures, 1);
    assert_eq!(st_recovered.total_completed, 2);
    assert_eq!(st_recovered.total_reloads, 1);
    assert!(matches!(
        streamed.asset_stream_state(StreamAssetKind::Texture, &tex_path),
        AssetStreamState::Ready { .. }
    ));
}
