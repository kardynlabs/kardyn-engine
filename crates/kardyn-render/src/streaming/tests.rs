use super::*;
use kardyn_core::{
    CameraDesc, EntityId, EntitySnapshot, LightingDesc, PhysicsMode, RenderPrimitive,
};
use std::fs::File;
use std::io::BufWriter;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "kardyn-stream-test-{name}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_solid_png(path: &Path, width: u32, height: u32, rgba: [u8; 4]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let file = File::create(path).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(file), width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let mut buf = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        buf.extend_from_slice(&rgba);
    }
    writer.write_image_data(&buf).unwrap();
}

/// Four-mip 8x8 BC7 KTX2 fixture matching `compressed::tests::fixture`.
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

/// Write a valid single-triangle glTF referencing an external `.bin` buffer.
fn write_triangle_gltf(
    dir: &Path,
    stem: &str,
    x_offset: f32,
    base_color: [f32; 4],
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
        base_color[0],
        base_color[1],
        base_color[2],
        base_color[3],
        bin.len()
    );
    std::fs::write(&gltf_path, json).unwrap();
    (gltf_path, bin_path)
}

fn make_entity(
    id: EntityId,
    name: &str,
    position: [f32; 3],
    primitive: RenderPrimitive,
    color: [f32; 4],
    render_size: [f32; 3],
) -> EntitySnapshot {
    EntitySnapshot {
        npc: None,
        combat: None,
        id,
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
        metallic: 0.0,
        roughness: 0.6,
        camera_space: false,
        cast_shadow: false,
        alpha_mode: None,
        alpha_cutoff: 0.5,
        double_sided: false,
        animation: None,
    }
}

fn make_snapshot(name: &str, camera: CameraDesc, entities: Vec<EntitySnapshot>) -> WorldSnapshot {
    WorldSnapshot {
        scene_name: name.into(),
        font: None,
        mode: PhysicsMode::Mode3D,
        tick: 1,
        elapsed_secs: 0.016,
        background: [0.04, 0.05, 0.08, 1.0],
        camera,
        lighting: LightingDesc {
            direction: [0.2, 0.7, 0.8],
            intensity: 1.4,
            shadows: false,
            ..Default::default()
        },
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

/// Controllable gate used by whitebox tests to pause and release worker threads deterministically.
struct WorkerGate {
    state: Mutex<(bool, usize)>,
    cv: Condvar,
}

impl WorkerGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new((false, 0)),
            cv: Condvar::new(),
        })
    }

    fn wait_in_worker(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.1 += 1;
        self.cv.notify_all();
        while !guard.0 {
            guard = self.cv.wait(guard).unwrap();
        }
    }

    fn wait_until_entered(&self, count: usize, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut guard = self.state.lock().unwrap();
        while guard.1 < count {
            let now = Instant::now();
            assert!(
                now < deadline,
                "timed out waiting for {count} workers to enter gate (saw {})",
                guard.1
            );
            let (g, _) = self
                .cv
                .wait_timeout(guard, deadline.saturating_duration_since(now))
                .unwrap();
            guard = g;
        }
    }

    fn release(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.0 = true;
        self.cv.notify_all();
    }
}

#[test]
fn bounded_workers_run_off_thread_without_exceeding_max_workers() {
    let dir = TempDirGuard::new("workers");
    let mut paths = Vec::new();
    for i in 0..8u8 {
        let p = dir.path().join(format!("tex_{i}.png"));
        write_solid_png(&p, 8, 8, [i * 25, 180, 90, 255]);
        paths.push(p);
    }

    let main_tid = thread::current().id();
    let live = Arc::new(AtomicUsize::new(0));
    let max_seen = Arc::new(AtomicUsize::new(0));
    let off_thread_calls = Arc::new(AtomicUsize::new(0));
    let gate = WorkerGate::new();

    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(
        StreamConfig::default()
            .with_max_workers(2)
            .with_max_in_flight(16),
    )
    .unwrap();

    let live_c = Arc::clone(&live);
    let max_c = Arc::clone(&max_seen);
    let calls_c = Arc::clone(&off_thread_calls);
    let gate_c = Arc::clone(&gate);
    streamer.set_test_decode_hook(Some(Arc::new(move |_path, _kind| {
        assert_ne!(thread::current().id(), main_tid);
        let cur = live_c.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(cur <= 2, "exceeded max_workers=2 with {cur} live workers");
        max_c.fetch_max(cur, Ordering::SeqCst);
        let idx = calls_c.fetch_add(1, Ordering::SeqCst);
        if idx < 2 {
            gate_c.wait_in_worker();
        }
        live_c.fetch_sub(1, Ordering::SeqCst);
    })));

    for p in &paths {
        assert_eq!(streamer.prefetch_texture(p), StreamSubmit::Queued);
    }

    // Both workers must become active concurrently, and never more than 2.
    gate.wait_until_entered(2, Duration::from_secs(5));
    let mid_status = streamer.status();
    assert_eq!(mid_status.active_workers, 2);
    assert_eq!(mid_status.peak_active_workers, 2);
    assert_eq!(mid_status.queued, 6);

    gate.release();
    let report = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!report.timed_out);
    assert_eq!(report.textures_committed, 8);
    assert_eq!(report.failed, 0);
    assert_eq!(max_seen.load(Ordering::SeqCst), 2);
    assert_eq!(off_thread_calls.load(Ordering::SeqCst), 8);

    // Every committed texture hits AssetCache directly with matching pixels.
    for (i, p) in paths.iter().enumerate() {
        let (_, img) = cache.load_png(p).unwrap();
        assert_eq!(img.width, 8);
        assert_eq!(img.pixels[0], (i as u8) * 25);
    }
}

#[test]
fn bounded_in_flight_defers_excess_requests_and_drains_cleanly() {
    let dir = TempDirGuard::new("backpressure");
    let mut paths = Vec::new();
    for i in 0..5u8 {
        let p = dir.path().join(format!("item_{i}.png"));
        write_solid_png(&p, 4, 4, [20 + i * 40, 200, 50, 255]);
        paths.push(p);
    }

    let gate = WorkerGate::new();
    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(
        StreamConfig::default()
            .with_max_workers(1)
            .with_max_in_flight(2),
    )
    .unwrap();
    let gate_c = Arc::clone(&gate);
    streamer.set_test_decode_hook(Some(Arc::new(move |_, _| {
        gate_c.wait_in_worker();
    })));

    assert_eq!(streamer.prefetch_texture(&paths[0]), StreamSubmit::Queued);
    assert_eq!(streamer.prefetch_texture(&paths[1]), StreamSubmit::Queued);
    assert_eq!(streamer.prefetch_texture(&paths[2]), StreamSubmit::Deferred);
    assert_eq!(streamer.prefetch_texture(&paths[3]), StreamSubmit::Deferred);
    assert_eq!(streamer.prefetch_texture(&paths[4]), StreamSubmit::Deferred);

    gate.wait_until_entered(1, Duration::from_secs(5));
    let status = streamer.status();
    assert_eq!(status.in_flight, 2);
    assert_eq!(status.total_deferred, 3);

    gate.release();
    let first = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!first.timed_out);
    assert_eq!(first.textures_committed, 2);

    // Now slots are open; submit remaining 3 in bounded batches.
    assert_eq!(streamer.prefetch_texture(&paths[2]), StreamSubmit::Queued);
    assert_eq!(streamer.prefetch_texture(&paths[3]), StreamSubmit::Queued);
    assert_eq!(streamer.prefetch_texture(&paths[4]), StreamSubmit::Deferred);
    let second = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(second.textures_committed, 2);

    assert_eq!(streamer.prefetch_texture(&paths[4]), StreamSubmit::Queued);
    let third = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(third.textures_committed, 1);

    let final_status = streamer.status_with_cache(&cache);
    assert_eq!(final_status.cached_textures, 5);
    assert_eq!(final_status.in_flight, 0);
}

#[test]
fn deduplicates_equivalent_paths_and_cross_thread_prefetches() {
    let dir = TempDirGuard::new("dedup");
    let sub = dir.path().join("nested");
    std::fs::create_dir_all(&sub).unwrap();
    let canonical_target = sub.join("brick.png");
    write_solid_png(&canonical_target, 8, 8, [190, 70, 40, 255]);

    let alias_dot = sub.join(".").join("brick.png");
    let alias_parent = sub.join("..").join("nested").join("brick.png");

    let gate = WorkerGate::new();
    let decode_calls = Arc::new(AtomicUsize::new(0));
    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(
        StreamConfig::default()
            .with_max_workers(2)
            .with_max_in_flight(8),
    )
    .unwrap();
    let gate_c = Arc::clone(&gate);
    let calls_c = Arc::clone(&decode_calls);
    streamer.set_test_decode_hook(Some(Arc::new(move |_, _| {
        calls_c.fetch_add(1, Ordering::SeqCst);
        gate_c.wait_in_worker();
    })));

    assert_eq!(
        streamer.prefetch_texture(&canonical_target),
        StreamSubmit::Queued
    );
    gate.wait_until_entered(1, Duration::from_secs(5));

    assert_eq!(
        streamer.prefetch_texture(&alias_dot),
        StreamSubmit::AlreadyInFlight
    );
    assert_eq!(
        streamer.prefetch_texture(&alias_parent),
        StreamSubmit::AlreadyInFlight
    );

    let prefetcher = streamer.prefetcher();
    let path_for_thread = alias_parent.clone();
    let bg_submit = thread::spawn(move || prefetcher.prefetch_texture(&path_for_thread))
        .join()
        .unwrap();
    assert_eq!(bg_submit, StreamSubmit::AlreadyInFlight);

    gate.release();
    let report = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(report.textures_committed, 1);
    assert_eq!(decode_calls.load(Ordering::SeqCst), 1);

    let status = streamer.status_with_cache(&cache);
    assert_eq!(status.total_deduplicated, 3);
    assert_eq!(
        streamer.prefetch_texture(&alias_dot),
        StreamSubmit::AlreadyReady
    );
    assert_eq!(decode_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn atomic_handoff_respects_commit_budget_and_discards_invalidated_in_flight_loads() {
    let dir = TempDirGuard::new("invalidation");
    let p1 = dir.path().join("a.png");
    let p2 = dir.path().join("b.png");
    write_solid_png(&p1, 4, 4, [240, 20, 20, 255]);
    write_solid_png(&p2, 4, 4, [20, 20, 240, 255]);

    // 1. Bounded commit pacing per poll().
    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(
        StreamConfig::default()
            .with_max_workers(2)
            .with_max_commits_per_poll(Some(1)),
    )
    .unwrap();
    assert_eq!(streamer.prefetch_texture(&p1), StreamSubmit::Queued);
    assert_eq!(streamer.prefetch_texture(&p2), StreamSubmit::Queued);

    // Wait until both workers have completed into `ready` without draining via wait_idle.
    let deadline = Instant::now() + Duration::from_secs(5);
    while streamer.status().ready_to_commit < 2 {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for ready queue"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let poll1 = streamer.poll(&mut cache);
    assert_eq!(poll1.textures_committed, 1);
    assert_eq!(poll1.remaining_ready, 1);
    let poll2 = streamer.poll(&mut cache);
    assert_eq!(poll2.textures_committed, 1);
    assert_eq!(poll2.remaining_ready, 0);

    // 2. In-flight invalidation discards stale worker completion instead of reviving old data.
    let live = dir.path().join("live.png");
    write_solid_png(&live, 4, 4, [255, 0, 0, 255]);
    let gate = WorkerGate::new();
    let gate_c = Arc::clone(&gate);
    streamer.set_test_decode_hook(Some(Arc::new(move |_, _| {
        gate_c.wait_in_worker();
    })));

    assert_eq!(streamer.prefetch_texture(&live), StreamSubmit::Queued);
    gate.wait_until_entered(1, Duration::from_secs(5));
    assert!(streamer.invalidate_path(&mut cache, &live));

    // Release the invalidated worker: its completion must be discarded cleanly.
    gate.release();
    let after_inv = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(after_inv.textures_committed, 0);
    assert!(cache.get_cached_png(&normalize_path(&live)).is_none());
    let st = streamer.status_with_cache(&cache);
    assert!(st.total_stale_discarded >= 1);
    assert_eq!(
        streamer.asset_state(StreamAssetKind::Texture, &live),
        AssetStreamState::NotTracked
    );

    // Rewriting and requesting after invalidation loads the fresh version cleanly.
    streamer.set_test_decode_hook(None);
    write_solid_png(&live, 4, 4, [10, 250, 20, 255]);
    assert_eq!(streamer.prefetch_texture(&live), StreamSubmit::Queued);
    let fresh = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(fresh.textures_committed, 1);
    let (_, img) = cache.load_png(&live).unwrap();
    assert_eq!(&img.pixels[0..4], &[10, 250, 20, 255]);

    // 3. invalidate_all clears cache and bumps epoch so in-flight jobs cannot repopulate it.
    let gate2 = WorkerGate::new();
    let gate2_c = Arc::clone(&gate2);
    streamer.set_test_decode_hook(Some(Arc::new(move |_, _| {
        gate2_c.wait_in_worker();
    })));
    let p3 = dir.path().join("c.png");
    write_solid_png(&p3, 4, 4, [120, 120, 120, 255]);
    assert_eq!(streamer.prefetch_texture(&p3), StreamSubmit::Queued);
    gate2.wait_until_entered(1, Duration::from_secs(5));
    streamer.invalidate_all(&mut cache);
    gate2.release();
    let after_clear = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(after_clear.textures_committed, 0);
    assert_eq!(cache.cached_counts(), (0, 0));
}

#[test]
fn disk_change_supersedes_in_flight_job_and_discards_late_stale_completion() {
    let dir = TempDirGuard::new("supersede");
    let tex = dir.path().join("dynamic.png");
    write_solid_png(&tex, 8, 8, [230, 30, 30, 255]);

    let gate_v1 = WorkerGate::new();
    let call_num = Arc::new(AtomicUsize::new(0));
    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(
        StreamConfig::default()
            .with_max_workers(2)
            .with_max_in_flight(4),
    )
    .unwrap();

    let gate_c = Arc::clone(&gate_v1);
    let call_c = Arc::clone(&call_num);
    streamer.set_test_decode_hook(Some(Arc::new(move |_, _| {
        if call_c.fetch_add(1, Ordering::SeqCst) == 0 {
            gate_c.wait_in_worker();
        }
    })));

    // Start V1 on worker 0 and pause it mid-flight.
    assert_eq!(streamer.prefetch_texture(&tex), StreamSubmit::Queued);
    gate_v1.wait_until_entered(1, Duration::from_secs(5));

    // Modify disk file to V2 (green, 16x16) while V1 is still active on worker 0.
    thread::sleep(Duration::from_millis(25));
    write_solid_png(&tex, 16, 16, [20, 220, 40, 255]);

    // Next request sees disk stamp changed, supersedes V1, and queues V2 onto worker 1.
    assert_eq!(streamer.prefetch_texture(&tex), StreamSubmit::Queued);

    // Wait until V2 finishes and commits into AssetCache while V1 is STILL paused.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let p = streamer.poll(&mut cache);
        if p.textures_committed == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for V2 commit");
        thread::sleep(Duration::from_millis(5));
    }
    let (_, img_v2) = cache.load_png(&tex).unwrap();
    assert_eq!((img_v2.width, img_v2.height), (16, 16));
    assert_eq!(&img_v2.pixels[0..4], &[20, 220, 40, 255]);

    // Release V1 AFTER V2 has committed: V1 must be discarded as stale and never overwrite V2.
    gate_v1.release();
    let drain = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!drain.timed_out);
    assert_eq!(drain.textures_committed, 0);

    let st = streamer.status_with_cache(&cache);
    assert_eq!(st.total_completed, 1);
    assert!(st.total_stale_discarded >= 1);
    let (_, img_after) = cache.load_png(&tex).unwrap();
    assert_eq!((img_after.width, img_after.height), (16, 16));
    assert_eq!(&img_after.pixels[0..4], &[20, 220, 40, 255]);
}

#[test]
fn real_scene_streaming_matches_synchronous_reference_once_ready() {
    let dir = TempDirGuard::new("scene_parity");
    write_solid_png(&dir.path().join("albedo.png"), 16, 16, [25, 225, 45, 255]);
    write_solid_png(&dir.path().join("sky.png"), 64, 32, [210, 60, 220, 255]);
    std::fs::write(dir.path().join("bc7.ktx2"), bc7_ktx2_fixture(8, true)).unwrap();
    write_triangle_gltf(dir.path(), "tri", -1.4, [0.95, 0.15, 0.12, 1.0]);

    let cam = CameraDesc {
        position: [0.0, 0.4, 5.2],
        target: [0.0, 0.2, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut box_png = make_entity(
        EntityId::new(1, 1),
        "box_png",
        [1.5, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.3, 1.3, 1.3],
    );
    box_png.texture_path = Some("albedo.png".into());

    let mut box_bc7 = make_entity(
        EntityId::new(2, 1),
        "box_bc7",
        [0.1, -1.2, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
    );
    box_bc7.texture_path = Some("bc7.ktx2".into());

    let mut mesh_ent = make_entity(
        EntityId::new(3, 1),
        "mesh_tri",
        [0.0, 0.2, 0.0],
        RenderPrimitive::Mesh,
        [1.0, 1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
    );
    mesh_ent.mesh_path = Some("tri.gltf".into());

    let mut snap = make_snapshot(
        "stream-parity",
        cam.clone(),
        vec![box_png, box_bc7, mesh_ent],
    );
    snap.lighting.skybox = Some("sky.png".into());

    // Default headless renderer is synchronous and deterministic.
    let mut sync_renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    assert!(!sync_renderer.is_streaming_enabled());
    assert!(sync_renderer.streaming_status().is_none());
    let sync_pixels = sync_renderer
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();

    // Opt-in streaming renderer: Frame 1 returns immediately while workers are paused on a gate.
    let mut async_renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    async_renderer
        .enable_streaming(StreamConfig::default().with_max_workers(2))
        .unwrap();
    assert!(async_renderer.is_streaming_enabled());

    let gate = WorkerGate::new();
    let gate_c = Arc::clone(&gate);
    async_renderer.set_test_decode_hook(Some(Arc::new(move |_, _| {
        gate_c.wait_in_worker();
    })));

    let pending_pixels = async_renderer
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    let status_pending = async_renderer.streaming_status().unwrap();
    assert_eq!(status_pending.in_flight, 4);
    assert!(status_pending.errors.is_empty());
    assert_ne!(
        pending_pixels, sync_pixels,
        "frame 1 rendered with fallback before blocked workers finished"
    );

    gate.release();
    let wait_report = async_renderer.wait_for_streaming(Duration::from_secs(10));
    assert!(!wait_report.timed_out);
    assert_eq!(wait_report.textures_committed, 3);
    assert_eq!(wait_report.meshes_committed, 1);
    assert_eq!(wait_report.failed, 0);

    let streamed_pixels = async_renderer
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    assert_eq!(
        streamed_pixels, sync_pixels,
        "streamed scene must match synchronous reference once all assets commit"
    );
}

#[test]
fn hot_reload_texture_and_gltf_bin_keeps_previous_frame_then_swaps_atomically() {
    let dir = TempDirGuard::new("hot_reload");
    let tex_path = dir.path().join("wall.png");
    write_solid_png(&tex_path, 16, 16, [235, 25, 25, 255]);
    let (gltf_path, bin_path) =
        write_triangle_gltf(dir.path(), "mover", -1.4, [0.15, 0.9, 0.2, 1.0]);

    let cam = CameraDesc {
        position: [0.0, 0.0, 5.0],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut box_ent = make_entity(
        EntityId::new(1, 1),
        "wall",
        [1.5, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.3, 1.3, 1.3],
    );
    box_ent.texture_path = Some("wall.png".into());
    let mut mesh_ent = make_entity(
        EntityId::new(2, 1),
        "mover",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Mesh,
        [1.0, 1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
    );
    mesh_ent.mesh_path = Some("mover.gltf".into());
    let snap = make_snapshot("hot-reload", cam.clone(), vec![box_ent, mesh_ent]);

    let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    renderer
        .enable_streaming(StreamConfig::default().with_max_workers(2))
        .unwrap();
    let prefetch = renderer.prefetch_snapshot(&snap, Some(dir.path()));
    assert_eq!(prefetch.queued, 2);
    let initial = renderer.wait_for_streaming(Duration::from_secs(10));
    assert!(!initial.timed_out);
    assert_eq!(initial.total_committed(), 2);

    let frame1 = renderer
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    let red_pixels_1 = count_pixels(&frame1, |p| p[0] > 140 && p[2] < 80);
    let left_green_1 = count_half_pixels(&frame1, 160, true, |p| p[1] > 110 && p[0] < 90);
    assert!(
        red_pixels_1 > 200,
        "expected red box on frame 1, got {red_pixels_1}"
    );
    assert!(
        left_green_1 > 100,
        "expected green mesh on left half, got {left_green_1}"
    );

    // Modify PNG to bright blue (larger dimensions too so mtime+len definitely change) and
    // modify external .bin so the green triangle moves from left to center-top.
    thread::sleep(Duration::from_millis(25));
    write_solid_png(&tex_path, 24, 24, [25, 45, 240, 255]);
    let mut bin = std::fs::read(&bin_path).unwrap();
    let shifted: [[f32; 3]; 3] = [[-0.6, 0.6, 0.0], [0.8, 0.6, 0.0], [0.1, 2.0, 0.0]];
    for (vi, pos) in shifted.iter().enumerate() {
        for (ci, v) in pos.iter().enumerate() {
            let off = (vi * 3 + ci) * 4;
            bin[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    std::fs::write(&bin_path, &bin).unwrap();

    // Pause reload workers and render: previous valid red texture + left green mesh must stay visible.
    let gate = WorkerGate::new();
    let gate_c = Arc::clone(&gate);
    renderer.set_test_decode_hook(Some(Arc::new(move |_, _| {
        gate_c.wait_in_worker();
    })));
    let reload_report = renderer.check_asset_hot_reload();
    assert_eq!(reload_report.queued, 2);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &tex_path),
        AssetStreamState::Reloading { .. }
    ));
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Mesh, &gltf_path),
        AssetStreamState::Reloading { .. }
    ));

    let frame_during_reload = renderer
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    assert_eq!(
        frame_during_reload, frame1,
        "scene must continue rendering last-known-good assets while hot reload decodes off-thread"
    );

    gate.release();
    let done = renderer.wait_for_streaming(Duration::from_secs(10));
    assert!(!done.timed_out);
    assert_eq!(done.textures_committed, 1);
    assert_eq!(done.meshes_committed, 1);

    let frame_after_reload = renderer
        .render_to_rgba(&snap, &cam, 160, 120, Some(dir.path()))
        .unwrap();
    let blue_pixels_2 = count_pixels(&frame_after_reload, |p| p[2] > 140 && p[0] < 80);
    let red_pixels_2 = count_pixels(&frame_after_reload, |p| p[0] > 140 && p[2] < 80);
    assert!(
        blue_pixels_2 > 200,
        "expected reloaded blue box, got {blue_pixels_2}"
    );
    assert_eq!(red_pixels_2, 0, "old red texture must be replaced");
    assert_ne!(frame_after_reload, frame1);

    let st = renderer.streaming_status().unwrap();
    assert_eq!(st.total_reloads, 2);
    assert!(st.errors.is_empty());
}

#[test]
fn streaming_errors_are_visible_non_fatal_and_auto_recover_when_fixed() {
    let dir = TempDirGuard::new("errors");
    let missing_png = dir.path().join("eventual.png");
    let bad_gltf = dir.path().join("broken.gltf");
    std::fs::write(&bad_gltf, b"{ not valid gltf json").unwrap();
    let srgb_bc7 = dir.path().join("srgb_only.ktx2");
    std::fs::write(&srgb_bc7, bc7_ktx2_fixture(8, true)).unwrap();

    let cam = CameraDesc {
        position: [0.0, 0.0, 4.5],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut tex_box = make_entity(
        EntityId::new(1, 1),
        "tex_box",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.6, 1.6, 1.6],
    );
    tex_box.texture_path = Some("eventual.png".into());

    let mut bad_mesh = make_entity(
        EntityId::new(2, 1),
        "bad_mesh",
        [-1.8, 0.0, 0.0],
        RenderPrimitive::Mesh,
        [1.0, 1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
    );
    bad_mesh.mesh_path = Some("broken.gltf".into());

    let snap = make_snapshot(
        "error-recovery",
        cam.clone(),
        vec![tex_box.clone(), bad_mesh],
    );
    let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    renderer
        .enable_streaming(StreamConfig::default().with_max_workers(2))
        .unwrap();

    // Frame 1 triggers cold loads for both missing PNG and corrupt glTF without aborting.
    let _ = renderer
        .render_to_rgba(&snap, &cam, 128, 96, Some(dir.path()))
        .unwrap();
    let r1 = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!r1.timed_out);
    assert_eq!(r1.failed, 2);

    let st1 = renderer.streaming_status().unwrap();
    assert_eq!(st1.errors.len(), 2);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &missing_png),
        AssetStreamState::Failed {
            has_fallback: false,
            attempts: 1,
            ..
        }
    ));

    // Repeated renders while files remain unchanged must NOT spam retry attempts.
    for _ in 0..3 {
        let _ = renderer
            .render_to_rgba(&snap, &cam, 128, 96, Some(dir.path()))
            .unwrap();
    }
    let st_repeat = renderer.streaming_status().unwrap();
    assert_eq!(st_repeat.total_failed, 2);
    assert_eq!(st_repeat.in_flight, 0);

    // Fix eventual.png on disk: next render detects the new stamp, reloads, and clears its error.
    write_solid_png(&missing_png, 16, 16, [20, 235, 240, 255]);
    let _ = renderer
        .render_to_rgba(&snap, &cam, 128, 96, Some(dir.path()))
        .unwrap();
    let r2 = renderer.wait_for_streaming(Duration::from_secs(5));
    assert_eq!(r2.textures_committed, 1);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &missing_png),
        AssetStreamState::Ready { .. }
    ));
    let px_cyan = renderer
        .render_to_rgba(&snap, &cam, 128, 96, Some(dir.path()))
        .unwrap();
    let cyan_count = count_pixels(&px_cyan, |p| p[1] > 140 && p[2] > 140 && p[0] < 80);
    assert!(
        cyan_count > 300,
        "expected recovered cyan box, got {cyan_count}"
    );

    // Corrupting an already-cached texture during hot reload keeps the cached cyan fallback.
    thread::sleep(Duration::from_millis(25));
    std::fs::write(&missing_png, b"corrupt png payload").unwrap();
    let _ = renderer.check_asset_hot_reload();
    let r3 = renderer.wait_for_streaming(Duration::from_secs(5));
    assert_eq!(r3.failed, 1);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &missing_png),
        AssetStreamState::Failed {
            has_fallback: true,
            ..
        }
    ));
    let px_fallback = renderer
        .render_to_rgba(&snap, &cam, 128, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(
        px_fallback, px_cyan,
        "failed hot reload must keep rendering the last known good texture"
    );

    // GPU-side upload error (sRGB BC7 assigned to linear normal map slot) stays non-fatal and visible.
    let mut bad_normal_box = make_entity(
        EntityId::new(3, 1),
        "bad_normal",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.5, 1.5, 1.5],
    );
    bad_normal_box.normal_texture_path = Some("srgb_only.ktx2".into());
    let bc7_snap = make_snapshot("bc7-mismatch", cam.clone(), vec![bad_normal_box]);
    let _ = renderer
        .render_to_rgba(&bc7_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let _ = renderer.wait_for_streaming(Duration::from_secs(5));
    let _ = renderer
        .render_to_rgba(&bc7_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let st_bc7 = renderer.streaming_status().unwrap();
    assert!(
        st_bc7
            .errors
            .iter()
            .any(|e| e.path.ends_with("srgb_only.ktx2") && e.message.contains("linear")),
        "expected visible BC7 linear mismatch error, got {:?}",
        st_bc7.errors
    );
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn window_stream_bridge_formats_hud_and_deduplicates_error_logs() {
    let mut bridge = WindowStreamBridge::new();
    let mut status = StreamStatus {
        max_workers: 2,
        max_in_flight: 32,
        active_workers: 1,
        peak_active_workers: 2,
        queued: 1,
        in_flight: 2,
        ready_to_commit: 0,
        cached_textures: 5,
        cached_meshes: 3,
        total_queued: 10,
        total_completed: 8,
        total_deduplicated: 4,
        total_deferred: 0,
        total_reloads: 1,
        total_invalidated: 0,
        total_stale_discarded: 0,
        total_failed: 0,
        errors: vec![],
    };
    assert_eq!(status.summary_line(), "stream: 8 ready | 2 loading | 0 err");
    assert_eq!(
        WindowStreamBridge::format_extra_stats(Some("audio: ok".into()), Some(&status)),
        Some("audio: ok\nstream: 8 ready | 2 loading | 0 err".into())
    );
    assert!(bridge.collect_new_error_lines(&status).is_empty());

    status.errors.push(StreamErrorRecord {
        kind: StreamAssetKind::Texture,
        path: PathBuf::from("/tmp/missing.png"),
        message: "not found".into(),
        attempts: 1,
        has_fallback: false,
    });
    assert!(status.summary_line().contains("1 err (missing.png)"));
    let first_logs = bridge.collect_new_error_lines(&status);
    assert_eq!(first_logs.len(), 1);
    // Identical error on subsequent frames must not repeat logs.
    assert!(bridge.collect_new_error_lines(&status).is_empty());

    // Higher attempt count logs again, and clearing errors resets deduplication state.
    status.errors[0].attempts = 2;
    assert_eq!(bridge.collect_new_error_lines(&status).len(), 1);
    status.errors.clear();
    assert!(bridge.collect_new_error_lines(&status).is_empty());
}

fn count_pixels(rgba: &[u8], pred: impl Fn(&[u8; 4]) -> bool) -> usize {
    rgba.as_chunks::<4>().0.iter().filter(|p| pred(p)).count()
}

fn count_half_pixels(
    rgba: &[u8],
    width: usize,
    left_half: bool,
    pred: impl Fn(&[u8; 4]) -> bool,
) -> usize {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(idx, p)| {
            let x = idx % width;
            let in_half = if left_half {
                x < width / 2
            } else {
                x >= width / 2
            };
            in_half && pred(p)
        })
        .count()
}

fn set_mtime_secs(path: &Path, secs: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

fn build_triangle_bin(x_offset: f32) -> Vec<u8> {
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
    for n in normals {
        for v in n {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for i in indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    bin
}

fn write_triangle_bin_with_mtime(bin_path: &Path, x_offset: f32, mtime_secs: u64) {
    std::fs::write(bin_path, build_triangle_bin(x_offset)).unwrap();
    set_mtime_secs(bin_path, mtime_secs);
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn write_inline_triangle_gltf(path: &Path, x_offset: f32, mtime_secs: u64) {
    let bin = build_triangle_bin(x_offset);
    let data_uri = format!(
        "data:application/octet-stream;base64,{}",
        encode_base64(&bin)
    );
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
      "baseColorFactor": [0.2, 0.8, 0.3, 1.0],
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
  "buffers": [{{ "uri": "{data_uri}", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": 36, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": 72, "byteLength": 6 }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [{min_x}, -1.2, 0.0], "max": [{max_x}, 1.4, 0.0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR" }}
  ]
}}"#,
        bin.len()
    );
    std::fs::write(path, json).unwrap();
    set_mtime_secs(path, mtime_secs);
}

fn single_mip_bc7_ktx2_fixture(width: u32, height: u32, srgb: bool) -> Vec<u8> {
    let block_bytes = (width.div_ceil(4) as usize) * (height.div_ceil(4) as usize) * 16;
    let data_offset = 160usize;
    let mut bytes = vec![0u8; data_offset + block_bytes];
    bytes[..12].copy_from_slice(b"\xabKTX 20\xbb\r\n\x1a\n");
    for (i, word) in [
        if srgb { 146u32 } else { 145 },
        1,
        width,
        height,
        0,
        0,
        1,
        1,
        0,
        104,
        44,
    ]
    .into_iter()
    .enumerate()
    {
        bytes[12 + i * 4..16 + i * 4].copy_from_slice(&word.to_le_bytes());
    }
    let index = ktx2::LevelIndex {
        byte_offset: data_offset as u64,
        byte_length: block_bytes as u64,
        uncompressed_byte_length: block_bytes as u64,
    };
    bytes[80..104].copy_from_slice(&index.as_bytes());
    bytes[104..124].copy_from_slice(&[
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
    bytes[124] = 16;
    bytes[134] = 127;
    bytes[144..148].fill(255);
    let block = 64u128 | 32u128 << 7 | 32u128 << 14 | 127 << 49 | 127 << 56;
    for chunk in bytes[data_offset..].as_chunks_mut::<16>().0 {
        chunk.copy_from_slice(&block.to_le_bytes());
    }
    bytes
}

fn mesh_first_vertex_x(mesh: &LoadedMesh) -> f32 {
    mesh.evaluate(None)[0].vertices[0].position[0]
}

#[test]
fn cold_gltf_mid_decode_bin_edit_reloads_fresh_geometry_and_handles_retry_race() {
    let dir = TempDirGuard::new("cold_gltf_race");

    // 1. Cold load where external .bin changes mid-decode without touching .gltf.
    let (cold_gltf, cold_bin) =
        write_triangle_gltf(dir.path(), "cold", -1.4, [0.2, 0.85, 0.3, 1.0]);
    set_mtime_secs(&cold_gltf, 1_700_000_010);
    set_mtime_secs(&cold_bin, 1_700_000_010);

    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(
        StreamConfig::default()
            .with_max_workers(1)
            .with_hot_reload_interval(Duration::from_secs(60)),
    )
    .unwrap();

    let cold_calls = Arc::new(AtomicUsize::new(0));
    let cold_calls_c = Arc::clone(&cold_calls);
    let cold_bin_c = cold_bin.clone();
    streamer.set_test_post_decode_hook(Some(Arc::new(move |_path, kind, attempt| {
        assert_eq!(kind, StreamAssetKind::Mesh);
        let call = cold_calls_c.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            assert_eq!(attempt, 0);
            write_triangle_bin_with_mtime(&cold_bin_c, 1.6, 1_700_000_020);
        }
    })));

    assert_eq!(streamer.prefetch_mesh(&cold_gltf), StreamSubmit::Queued);
    let cold_report = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!cold_report.timed_out);
    assert_eq!(cold_report.meshes_committed, 1);
    assert_eq!(
        cold_calls.load(Ordering::SeqCst),
        2,
        "mid-decode .bin change on cold load must trigger retry"
    );

    let (_, _, cached_cold) = cache
        .get_cached_mesh(&normalize_path(&cold_gltf))
        .expect("cold mesh cached");
    assert!(
        (mesh_first_vertex_x(&cached_cold) - 0.4).abs() < 1e-4,
        "expected retried v2 vertex x=0.4, got {}",
        mesh_first_vertex_x(&cached_cold)
    );
    let recheck = streamer.check_hot_reload(&cache);
    assert_eq!(recheck.already_ready, 1);
    assert_eq!(recheck.queued, 0);

    // 2. Cold load where .bin changes on attempt 0 AND again during retry attempt 1:
    // the streamer must not stamp v2 geometry with v3's mtime.
    let (retry_gltf, retry_bin) =
        write_triangle_gltf(dir.path(), "retry", -1.4, [0.9, 0.2, 0.2, 1.0]);
    set_mtime_secs(&retry_gltf, 1_700_000_010);
    set_mtime_secs(&retry_bin, 1_700_000_010);

    let retry_calls = Arc::new(AtomicUsize::new(0));
    let retry_calls_c = Arc::clone(&retry_calls);
    let retry_bin_c = retry_bin.clone();
    streamer.set_test_post_decode_hook(Some(Arc::new(move |_path, kind, attempt| {
        assert_eq!(kind, StreamAssetKind::Mesh);
        match retry_calls_c.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert_eq!(attempt, 0);
                write_triangle_bin_with_mtime(&retry_bin_c, 0.0, 1_700_000_020);
            }
            1 => {
                assert_eq!(attempt, 1);
                write_triangle_bin_with_mtime(&retry_bin_c, 2.4, 1_700_000_030);
            }
            _ => {}
        }
    })));

    assert_eq!(streamer.prefetch_mesh(&retry_gltf), StreamSubmit::Queued);
    let first_pass = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!first_pass.timed_out);
    assert_eq!(first_pass.meshes_committed, 1);
    assert_eq!(retry_calls.load(Ordering::SeqCst), 2);

    let (_, _, mid_mesh) = cache
        .get_cached_mesh(&normalize_path(&retry_gltf))
        .expect("retry mesh cached");
    assert!(
        (mesh_first_vertex_x(&mid_mesh) - (-1.2)).abs() < 1e-4,
        "attempt 1 decoded v2 (-1.2), got {}",
        mesh_first_vertex_x(&mid_mesh)
    );

    // Even with a 60s hot_reload_interval, the stale retry stamp forces an immediate follow-up
    // reload rather than caching v2 permanently under v3's mtime.
    assert_eq!(
        streamer.prefetch_mesh(&retry_gltf),
        StreamSubmit::Queued,
        "stale retry read must trigger a follow-up reload"
    );
    let second_pass = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!second_pass.timed_out);
    assert_eq!(second_pass.meshes_committed, 1);
    let (_, _, final_mesh) = cache
        .get_cached_mesh(&normalize_path(&retry_gltf))
        .expect("final mesh cached");
    assert!(
        (mesh_first_vertex_x(&final_mesh) - 1.2).abs() < 1e-4,
        "expected final v3 vertex x=1.2, got {}",
        mesh_first_vertex_x(&final_mesh)
    );
    let final_check = streamer.check_hot_reload(&cache);
    assert_eq!(final_check.queued, 0);
    assert_eq!(final_check.already_ready, 2);
}

#[test]
fn gltf_reload_introducing_new_external_dep_edited_mid_decode_reloads_cleanly() {
    let dir = TempDirGuard::new("new_dep_race");
    let gltf_path = dir.path().join("evolve.gltf");
    write_inline_triangle_gltf(&gltf_path, -2.0, 1_700_000_010);

    let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    renderer
        .enable_streaming(StreamConfig::default().with_max_workers(1))
        .unwrap();

    // Cold load inline glTF (zero external dependencies in known_deps).
    assert_eq!(renderer.prefetch_mesh(&gltf_path), StreamSubmit::Queued);
    let init = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!init.timed_out);
    assert_eq!(init.meshes_committed, 1);
    let (_, deps0, mesh0) = renderer
        .core
        .assets
        .get_cached_mesh(&normalize_path(&gltf_path))
        .expect("inline mesh cached");
    assert!(deps0.is_empty());
    assert!((mesh_first_vertex_x(&mesh0) - (-3.2)).abs() < 1e-4);

    // Replace manifest so it now references a brand-new external .bin dependency.
    let (rewritten_gltf, new_bin) =
        write_triangle_gltf(dir.path(), "evolve", 0.0, [0.2, 0.8, 0.3, 1.0]);
    assert_eq!(rewritten_gltf, gltf_path);
    set_mtime_secs(&gltf_path, 1_700_000_015);
    set_mtime_secs(&new_bin, 1_700_000_015);

    // Mutate the newly introduced external .bin during attempt 0 and attempt 1 without touching .gltf.
    let hook_calls = Arc::new(AtomicUsize::new(0));
    let hook_calls_c = Arc::clone(&hook_calls);
    let new_bin_c = new_bin.clone();
    renderer.set_test_post_decode_hook(Some(Arc::new(move |_path, kind, attempt| {
        assert_eq!(kind, StreamAssetKind::Mesh);
        match hook_calls_c.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert_eq!(attempt, 0);
                write_triangle_bin_with_mtime(&new_bin_c, 1.0, 1_700_000_025);
            }
            1 => {
                assert_eq!(attempt, 1);
                write_triangle_bin_with_mtime(&new_bin_c, 3.0, 1_700_000_035);
            }
            _ => {}
        }
    })));

    let reload = renderer.check_asset_hot_reload();
    assert_eq!(reload.queued, 1);
    let r1 = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!r1.timed_out);
    assert_eq!(r1.meshes_committed, 1);
    assert_eq!(hook_calls.load(Ordering::SeqCst), 2);

    // Follow-up reload must detect the edit that happened during retry attempt 1.
    let followup = renderer.check_asset_hot_reload();
    assert_eq!(
        followup.queued, 1,
        "newly introduced dep modified during retry must not be stamped as up-to-date"
    );
    let r2 = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!r2.timed_out);
    assert_eq!(r2.meshes_committed, 1);

    let (_, deps_final, mesh_final) = renderer
        .core
        .assets
        .get_cached_mesh(&normalize_path(&gltf_path))
        .expect("reloaded mesh cached");
    assert_eq!(deps_final, &[normalize_path(&new_bin)]);
    assert!(
        (mesh_first_vertex_x(&mesh_final) - 1.8).abs() < 1e-4,
        "expected final v3 vertex x=1.8, got {}",
        mesh_first_vertex_x(&mesh_final)
    );
}

#[test]
fn bc7_upload_failure_preserves_fallback_skips_retries_and_recovers_without_disk_edit() {
    let dir = TempDirGuard::new("bc7_fallback");
    let panel_path = dir.path().join("panel.ktx2");
    std::fs::write(&panel_path, bc7_ktx2_fixture(8, true)).unwrap();
    set_mtime_secs(&panel_path, 1_700_000_010);

    let cam = CameraDesc {
        position: [0.0, 0.0, 4.2],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut albedo_box = make_entity(
        EntityId::new(1, 1),
        "panel_albedo",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.6, 1.6, 1.6],
    );
    albedo_box.texture_path = Some("panel.ktx2".into());
    let albedo_snap = make_snapshot("bc7-albedo", cam.clone(), vec![albedo_box]);

    let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    renderer
        .enable_streaming(StreamConfig::default().with_max_workers(1))
        .unwrap();

    // 1. Initial valid sRGB BC7 load and upload.
    assert_eq!(renderer.prefetch_texture(&panel_path), StreamSubmit::Queued);
    let init = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!init.timed_out);
    assert_eq!(init.textures_committed, 1);

    let frame1 = renderer
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let canon = normalize_path(&panel_path);
    let (s1_stamp, _) = renderer
        .core
        .assets
        .get_cached_material(&canon)
        .expect("validated sRGB BC7 cached");
    let st1 = renderer.streaming_status().unwrap();
    assert_eq!(st1.cached_textures, 1);
    assert_eq!(st1.total_completed, 1);
    assert_eq!(st1.total_reloads, 0);
    assert_eq!(st1.total_failed, 0);
    assert!(st1.errors.is_empty());
    assert_eq!(renderer.core.gpu_texture_upload_failures, 0);

    // 2. Hot-reload to a linear BC7 while still bound to sRGB albedo slot.
    std::fs::write(&panel_path, bc7_ktx2_fixture(8, false)).unwrap();
    set_mtime_secs(&panel_path, 1_700_000_020);
    let reload = renderer.check_asset_hot_reload();
    assert_eq!(reload.queued, 1);
    assert_eq!(reload.deduplicated, 0);
    let wait_reload = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!wait_reload.timed_out);
    assert_eq!(wait_reload.textures_committed, 1);

    // CPU fallback must remain intact even before rendering validates the new BC7.
    let (cached_before_render, _) = renderer
        .core
        .assets
        .get_cached_material(&canon)
        .expect("CPU fallback preserved before render");
    assert_eq!(cached_before_render, s1_stamp);

    let frame2 = renderer
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(
        frame2, frame1,
        "failed BC7 reload must keep rendering the prior valid sRGB GPU texture"
    );
    let (cached_after_fail, _) = renderer
        .core
        .assets
        .get_cached_material(&canon)
        .expect("CPU fallback preserved after failed upload");
    assert_eq!(cached_after_fail, s1_stamp);
    assert_eq!(renderer.core.gpu_texture_upload_failures, 1);

    let st2 = renderer.streaming_status().unwrap();
    assert_eq!(st2.cached_textures, 1);
    assert_eq!(st2.total_completed, 1);
    assert_eq!(st2.total_reloads, 0);
    assert_eq!(st2.total_failed, 1);
    assert_eq!(st2.errors.len(), 1);
    assert!(st2.errors[0].has_fallback);
    assert_eq!(st2.errors[0].attempts, 1);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &panel_path),
        AssetStreamState::Failed {
            has_fallback: true,
            attempts: 1,
            ..
        }
    ));

    // 3. Subsequent unchanged frames must NOT retry the failing GPU upload.
    for _ in 0..3 {
        let repeat = renderer
            .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
            .unwrap();
        assert_eq!(repeat, frame1);
    }
    assert_eq!(
        renderer.core.gpu_texture_upload_failures, 1,
        "unchanged failing BC7 must not re-fail ensure_gpu_texture every frame"
    );
    let st_repeat = renderer.streaming_status().unwrap();
    assert_eq!(st_repeat.total_failed, 1);
    assert_eq!(st_repeat.errors[0].attempts, 1);

    // 4. Rebind panel.ktx2 to a linear normal slot with NO disk edit: error clears and texture uploads.
    let mut normal_box = make_entity(
        EntityId::new(1, 1),
        "panel_normal",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.6, 1.6, 1.6],
    );
    normal_box.normal_texture_path = Some("panel.ktx2".into());
    let normal_snap = make_snapshot("bc7-normal", cam.clone(), vec![normal_box]);

    let frame_normal = renderer
        .render_to_rgba(&normal_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let st_rebound = renderer.streaming_status().unwrap();
    assert!(
        st_rebound.errors.is_empty(),
        "rebinding to a matching linear slot must clear the upload error, got {:?}",
        st_rebound.errors
    );
    assert_eq!(st_rebound.cached_textures, 1);
    assert_eq!(st_rebound.total_completed, 2);
    assert_eq!(st_rebound.total_reloads, 1);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &panel_path),
        AssetStreamState::Ready { stamp } if stamp != s1_stamp
    ));
    let (s2_stamp, _) = renderer
        .core
        .assets
        .get_cached_material(&canon)
        .expect("promoted linear BC7 cached");
    assert_ne!(s2_stamp, s1_stamp);

    // 5. Hot-reload linear BC7 to an oversized linear BC7 exceeding device limits:
    // fallback stays visible, has_fallback == true, and retries are suppressed.
    let max_dim = renderer.core.device.limits().max_texture_dimension_2d;
    std::fs::write(
        &panel_path,
        single_mip_bc7_ktx2_fixture(max_dim + 4, 1, false),
    )
    .unwrap();
    set_mtime_secs(&panel_path, 1_700_000_030);
    assert_eq!(renderer.check_asset_hot_reload().queued, 1);
    let _ = renderer.wait_for_streaming(Duration::from_secs(5));

    let frame_oversized = renderer
        .render_to_rgba(&normal_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(frame_oversized, frame_normal);
    assert_eq!(renderer.core.gpu_texture_upload_failures, 2);
    let st_over = renderer.streaming_status().unwrap();
    assert_eq!(st_over.errors.len(), 1);
    assert!(st_over.errors[0].has_fallback);
    assert!(
        st_over.errors[0]
            .message
            .contains("exceeds device texture limits")
    );
    assert_eq!(
        renderer.core.assets.get_cached_material(&canon).unwrap().0,
        s2_stamp
    );

    for _ in 0..2 {
        let repeat_over = renderer
            .render_to_rgba(&normal_snap, &cam, 96, 96, Some(dir.path()))
            .unwrap();
        assert_eq!(repeat_over, frame_normal);
    }
    assert_eq!(renderer.core.gpu_texture_upload_failures, 2);

    // 6. Cold-load mismatched BC7 is not double-counted in completed/cached, does not retry
    // per frame, and recovers when moved to a matching slot with no disk edit.
    let cold_linear = dir.path().join("cold_linear.ktx2");
    std::fs::write(&cold_linear, bc7_ktx2_fixture(8, false)).unwrap();
    set_mtime_secs(&cold_linear, 1_700_000_040);

    let mut cold_albedo_box = make_entity(
        EntityId::new(2, 1),
        "cold_albedo",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.4, 1.4, 1.4],
    );
    cold_albedo_box.texture_path = Some("cold_linear.ktx2".into());
    let cold_albedo_snap = make_snapshot("cold-bc7-bad", cam.clone(), vec![cold_albedo_box]);

    let _ = renderer
        .render_to_rgba(&cold_albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let _ = renderer.wait_for_streaming(Duration::from_secs(5));
    let _ = renderer
        .render_to_rgba(&cold_albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();

    let cold_canon = normalize_path(&cold_linear);
    assert!(
        renderer
            .core
            .assets
            .get_cached_material(&cold_canon)
            .is_none()
    );
    assert_eq!(renderer.core.gpu_texture_upload_failures, 3);
    let st_cold_fail = renderer.streaming_status().unwrap();
    assert_eq!(st_cold_fail.cached_textures, 1);
    assert_eq!(st_cold_fail.total_completed, 2);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &cold_linear),
        AssetStreamState::Failed {
            has_fallback: false,
            attempts: 1,
            ..
        }
    ));

    // Unchanged frame must not re-fail upload.
    let _ = renderer
        .render_to_rgba(&cold_albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(renderer.core.gpu_texture_upload_failures, 3);

    // Move cold_linear.ktx2 to normal slot with NO disk edit: clears its error and caches it.
    let mut cold_normal_box = make_entity(
        EntityId::new(2, 1),
        "cold_normal",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.4, 1.4, 1.4],
    );
    cold_normal_box.normal_texture_path = Some("cold_linear.ktx2".into());
    let cold_normal_snap = make_snapshot("cold-bc7-ok", cam.clone(), vec![cold_normal_box]);

    let _ = renderer
        .render_to_rgba(&cold_normal_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert!(
        renderer
            .core
            .assets
            .get_cached_material(&cold_canon)
            .is_some()
    );
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &cold_linear),
        AssetStreamState::Ready { .. }
    ));
    let st_cold_ok = renderer.streaming_status().unwrap();
    assert_eq!(st_cold_ok.cached_textures, 2);
    assert_eq!(st_cold_ok.total_completed, 3);
    assert!(!st_cold_ok.errors.iter().any(|e| e.path == cold_canon));
}

#[test]
fn check_hot_reload_deduplicates_cached_assets_with_active_reload_errors() {
    let dir = TempDirGuard::new("hot_reload_dedup");
    let tex = dir.path().join("wall.png");
    write_solid_png(&tex, 8, 8, [220, 40, 40, 255]);
    set_mtime_secs(&tex, 1_700_000_010);

    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(StreamConfig::default().with_max_workers(1)).unwrap();

    assert_eq!(streamer.prefetch_texture(&tex), StreamSubmit::Queued);
    let init = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(init.textures_committed, 1);

    // Corrupt cached texture so it sits in both AssetCache (fallback) and coord.errors.
    std::fs::write(&tex, b"broken png bytes").unwrap();
    set_mtime_secs(&tex, 1_700_000_020);
    let r_fail = streamer.check_hot_reload(&cache);
    assert_eq!(
        r_fail,
        PrefetchReport {
            queued: 1,
            deduplicated: 0,
            already_ready: 0,
            already_failed: 0,
            deferred: 0,
        }
    );
    let failed_wait = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(failed_wait.failed, 1);
    assert!(matches!(
        streamer.asset_state(StreamAssetKind::Texture, &tex),
        AssetStreamState::Failed {
            has_fallback: true,
            ..
        }
    ));

    // Re-checking while still broken must submit the asset once (not twice).
    let r_still_broken = streamer.check_hot_reload(&cache);
    assert_eq!(
        r_still_broken,
        PrefetchReport {
            queued: 0,
            deduplicated: 0,
            already_ready: 0,
            already_failed: 1,
            deferred: 0,
        }
    );
    assert_eq!(streamer.status_with_cache(&cache).total_deduplicated, 0);

    // Fixing on disk and re-checking must queue once without incrementing total_deduplicated.
    write_solid_png(&tex, 16, 16, [40, 220, 80, 255]);
    set_mtime_secs(&tex, 1_700_000_030);
    let r_fix = streamer.check_hot_reload(&cache);
    assert_eq!(
        r_fix,
        PrefetchReport {
            queued: 1,
            deduplicated: 0,
            already_ready: 0,
            already_failed: 0,
            deferred: 0,
        }
    );
    assert_eq!(streamer.status_with_cache(&cache).total_deduplicated, 0);
    let done = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert_eq!(done.textures_committed, 1);
    assert!(streamer.status_with_cache(&cache).errors.is_empty());
}

#[test]
fn stale_backdated_bc7_reload_rechecks_and_keeps_cached_fallback_within_interval() {
    let dir = TempDirGuard::new("bc7_recheck_interval");
    let panel_path = dir.path().join("panel.ktx2");
    std::fs::write(&panel_path, bc7_ktx2_fixture(8, true)).unwrap();
    set_mtime_secs(&panel_path, 1_700_000_010);

    let cam = CameraDesc {
        position: [0.0, 0.0, 4.2],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut box_ent = make_entity(
        EntityId::new(1, 1),
        "panel",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Box,
        [1.0, 1.0, 1.0, 1.0],
        [1.6, 1.6, 1.6],
    );
    box_ent.texture_path = Some("panel.ktx2".into());
    let snap = make_snapshot("bc7-recheck", cam.clone(), vec![box_ent]);

    let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    renderer
        .enable_streaming(
            StreamConfig::default()
                .with_max_workers(1)
                .with_hot_reload_interval(Duration::from_secs(60)),
        )
        .unwrap();

    // Cold-load and promote v1 so cached_meta.last_checked is fresh within the 60s window.
    assert_eq!(renderer.prefetch_texture(&panel_path), StreamSubmit::Queued);
    let init = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!init.timed_out);
    assert_eq!(init.textures_committed, 1);

    let frame_v1 = renderer
        .render_to_rgba(&snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let canon = normalize_path(&panel_path);
    let (v1_stamp, _) = renderer
        .core
        .assets
        .get_cached_material(&canon)
        .expect("v1 sRGB BC7 cached");

    // Write v2 and mutate to v3 during attempt 0 and v4 during attempt 1 so staged_bc7 is backdated.
    std::fs::write(&panel_path, single_mip_bc7_ktx2_fixture(4, 4, true)).unwrap();
    set_mtime_secs(&panel_path, 1_700_000_020);

    let hook_calls = Arc::new(AtomicUsize::new(0));
    let hook_calls_c = Arc::clone(&hook_calls);
    let panel_c = panel_path.clone();
    renderer.set_test_post_decode_hook(Some(Arc::new(move |_path, kind, attempt| {
        assert_eq!(kind, StreamAssetKind::Texture);
        match hook_calls_c.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert_eq!(attempt, 0);
                std::fs::write(&panel_c, single_mip_bc7_ktx2_fixture(8, 8, true)).unwrap();
                set_mtime_secs(&panel_c, 1_700_000_030);
            }
            1 => {
                assert_eq!(attempt, 1);
                std::fs::write(&panel_c, single_mip_bc7_ktx2_fixture(16, 16, true)).unwrap();
                set_mtime_secs(&panel_c, 1_700_000_040);
            }
            _ => {}
        }
    })));

    let reload = renderer.check_asset_hot_reload();
    assert_eq!(reload.queued, 1);
    let mid_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!mid_wait.timed_out);
    assert_eq!(mid_wait.textures_committed, 1);
    assert_eq!(hook_calls.load(Ordering::SeqCst), 2);

    let v4_stamp = mtime_fingerprint(&[canon.as_path()]);
    assert_ne!(v4_stamp, v1_stamp);

    // Gate the follow-up decode so render_to_rgba deterministically observes queued v4 work
    // and keeps the valid v1 fallback instead of uploading stale staged v3.
    let gate = WorkerGate::new();
    let gate_c = Arc::clone(&gate);
    renderer.set_test_decode_hook(Some(Arc::new(move |_path, _kind| {
        gate_c.wait_in_worker();
    })));

    let frame_during_recheck = renderer
        .render_to_rgba(&snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(
        frame_during_recheck, frame_v1,
        "stale staged BC7 must not be promoted while follow-up reload is needed"
    );
    gate.wait_until_entered(1, Duration::from_secs(5));
    assert_eq!(
        renderer.core.assets.get_cached_material(&canon).unwrap().0,
        v1_stamp
    );
    let st_recheck = renderer.streaming_status().unwrap();
    assert_eq!(st_recheck.in_flight, 1);
    assert_eq!(st_recheck.total_reloads, 0);
    assert_eq!(
        renderer.prefetch_texture(&panel_path),
        StreamSubmit::AlreadyInFlight
    );

    gate.release();
    let final_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!final_wait.timed_out);
    assert_eq!(final_wait.textures_committed, 1);
    assert_eq!(hook_calls.load(Ordering::SeqCst), 3);

    let _ = renderer
        .render_to_rgba(&snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(
        renderer.core.assets.get_cached_material(&canon).unwrap().0,
        v4_stamp
    );
    assert_eq!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &panel_path),
        AssetStreamState::Ready { stamp: v4_stamp }
    );
    let st_done = renderer.streaming_status().unwrap();
    assert_eq!(st_done.total_completed, 2);
    assert_eq!(st_done.total_reloads, 1);
    assert_eq!(st_done.total_failed, 0);
    assert!(st_done.errors.is_empty());
    assert_eq!(
        renderer.prefetch_texture(&panel_path),
        StreamSubmit::AlreadyReady
    );
}

#[test]
fn stale_backdated_failed_reload_rechecks_within_interval_with_cached_fallback() {
    let dir = TempDirGuard::new("failed_recheck_interval");
    let (gltf_path, bin_path) =
        write_triangle_gltf(dir.path(), "panel", -1.4, [0.2, 0.85, 0.3, 1.0]);
    set_mtime_secs(&gltf_path, 1_700_000_010);
    set_mtime_secs(&bin_path, 1_700_000_010);

    let mut cache = AssetCache::new();
    let mut streamer = AssetStreamer::new(
        StreamConfig::default()
            .with_max_workers(1)
            .with_hot_reload_interval(Duration::from_secs(60)),
    )
    .unwrap();

    // Cold-load valid v1 so cached_meta.last_checked is fresh within the 60s window.
    assert_eq!(streamer.prefetch_mesh(&gltf_path), StreamSubmit::Queued);
    let init = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!init.timed_out);
    assert_eq!(init.meshes_committed, 1);
    let canon = normalize_path(&gltf_path);
    let (_, _, mesh_v1) = cache.get_cached_mesh(&canon).expect("v1 mesh cached");
    assert!((mesh_first_vertex_x(&mesh_v1) - (-2.6)).abs() < 1e-4);

    // Corrupt external .bin for v2, mutate to corrupt v3 on attempt 0, then valid v4 on attempt 1.
    std::fs::write(&bin_path, b"short").unwrap();
    set_mtime_secs(&bin_path, 1_700_000_020);

    let hook_calls = Arc::new(AtomicUsize::new(0));
    let hook_calls_c = Arc::clone(&hook_calls);
    let bin_c = bin_path.clone();
    streamer.set_test_post_decode_hook(Some(Arc::new(move |_path, kind, attempt| {
        assert_eq!(kind, StreamAssetKind::Mesh);
        match hook_calls_c.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert_eq!(attempt, 0);
                std::fs::write(&bin_c, b"corrupt-v3").unwrap();
                set_mtime_secs(&bin_c, 1_700_000_030);
            }
            1 => {
                assert_eq!(attempt, 1);
                write_triangle_bin_with_mtime(&bin_c, 2.0, 1_700_000_040);
            }
            _ => {}
        }
    })));

    let reload = streamer.check_hot_reload(&cache);
    assert_eq!(reload.queued, 1);
    let failed_pass = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!failed_pass.timed_out);
    assert_eq!(failed_pass.failed, 1);
    assert_eq!(hook_calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        streamer.asset_state(StreamAssetKind::Mesh, &gltf_path),
        AssetStreamState::Failed {
            has_fallback: true,
            attempts: 1,
            ..
        }
    ));
    let (_, _, fallback_mesh) = cache.get_cached_mesh(&canon).expect("fallback preserved");
    assert!((mesh_first_vertex_x(&fallback_mesh) - (-2.6)).abs() < 1e-4);

    // Non-bypassing prefetch within the 60s interval must not short-circuit on cached_meta.
    assert_eq!(
        streamer.prefetch_mesh(&gltf_path),
        StreamSubmit::Queued,
        "backdated reload failure must trigger immediate recheck despite fresh cached_meta"
    );
    let recovered = streamer.wait_idle(&mut cache, Duration::from_secs(5));
    assert!(!recovered.timed_out);
    assert_eq!(recovered.meshes_committed, 1);
    assert_eq!(recovered.failed, 0);
    assert_eq!(hook_calls.load(Ordering::SeqCst), 3);

    let (_, _, mesh_v4) = cache.get_cached_mesh(&canon).expect("v4 mesh cached");
    assert!(
        (mesh_first_vertex_x(&mesh_v4) - 0.8).abs() < 1e-4,
        "expected recovered v4 vertex x=0.8, got {}",
        mesh_first_vertex_x(&mesh_v4)
    );
    assert!(streamer.status_with_cache(&cache).errors.is_empty());
    assert!(matches!(
        streamer.asset_state(StreamAssetKind::Mesh, &gltf_path),
        AssetStreamState::Ready { .. }
    ));
    assert_eq!(
        streamer.prefetch_mesh(&gltf_path),
        StreamSubmit::AlreadyReady
    );
}

#[test]
fn gltf_reload_failed_new_dependency_suppresses_retry_storm_until_repaired() {
    let dir = TempDirGuard::new("gltf_dep_storm");
    let gltf_path = dir.path().join("evolve.gltf");
    write_inline_triangle_gltf(&gltf_path, -2.0, 1_700_000_010);

    let cam = CameraDesc {
        position: [0.0, 0.0, 5.0],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let mut mesh_ent = make_entity(
        EntityId::new(1, 1),
        "evolve",
        [0.0, 0.0, 0.0],
        RenderPrimitive::Mesh,
        [1.0, 1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
    );
    mesh_ent.mesh_path = Some("evolve.gltf".into());
    let snap = make_snapshot("gltf-dep-storm", cam.clone(), vec![mesh_ent]);

    let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    renderer
        .enable_streaming(StreamConfig::default().with_max_workers(1))
        .unwrap();

    // 1. Cold-load inline glTF (cached_meta.deps == []).
    assert_eq!(renderer.prefetch_mesh(&gltf_path), StreamSubmit::Queued);
    let init = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!init.timed_out);
    assert_eq!(init.meshes_committed, 1);
    let frame_v1 = renderer
        .render_to_rgba(&snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let canon = normalize_path(&gltf_path);
    let (_, deps0, mesh0) = renderer
        .core
        .assets
        .get_cached_mesh(&canon)
        .expect("inline mesh cached");
    assert!(deps0.is_empty());
    assert!((mesh_first_vertex_x(&mesh0) - (-3.2)).abs() < 1e-4);

    // 2. Rewrite evolve.gltf to reference a missing external evolve_new.bin.
    let (tmp_v2, new_bin) =
        write_triangle_gltf(dir.path(), "evolve_new", 1.6, [0.2, 0.8, 0.3, 1.0]);
    std::fs::rename(&tmp_v2, &gltf_path).unwrap();
    std::fs::remove_file(&new_bin).unwrap();
    set_mtime_secs(&gltf_path, 1_700_000_020);
    let gltf_v2_bytes = std::fs::read(&gltf_path).unwrap();

    let decode_calls = Arc::new(AtomicUsize::new(0));
    let decode_calls_c = Arc::clone(&decode_calls);
    renderer.set_test_decode_hook(Some(Arc::new(move |_path, _kind| {
        decode_calls_c.fetch_add(1, Ordering::SeqCst);
    })));

    let reload = renderer.check_asset_hot_reload();
    assert_eq!(reload.queued, 1);
    let fail_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!fail_wait.timed_out);
    assert_eq!(fail_wait.failed, 1);
    assert_eq!(decode_calls.load(Ordering::SeqCst), 1);

    let st_fail = renderer.streaming_status().unwrap();
    assert_eq!(st_fail.total_failed, 1);
    assert_eq!(st_fail.errors.len(), 1);
    assert_eq!(st_fail.errors[0].attempts, 1);
    assert!(st_fail.errors[0].has_fallback);

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let mut bridge = WindowStreamBridge::new();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    assert_eq!(bridge.collect_new_error_lines(&st_fail).len(), 1);

    // 3. Repeated renders and hot-reload checks with unchanged disk must not retry or spam logs.
    for _ in 0..3 {
        let fallback_px = renderer
            .render_to_rgba(&snap, &cam, 96, 96, Some(dir.path()))
            .unwrap();
        assert_eq!(fallback_px, frame_v1);
        let wait = renderer.wait_for_streaming(Duration::from_secs(5));
        assert_eq!(wait.failed, 0);
        assert_eq!(wait.meshes_committed, 0);
    }
    let repeat_check = renderer.check_asset_hot_reload();
    assert_eq!(
        repeat_check,
        PrefetchReport {
            queued: 0,
            deduplicated: 0,
            already_ready: 0,
            already_failed: 1,
            deferred: 0,
        }
    );
    assert_eq!(decode_calls.load(Ordering::SeqCst), 1);
    let st_repeat = renderer.streaming_status().unwrap();
    assert_eq!(st_repeat.total_failed, 1);
    assert_eq!(st_repeat.errors[0].attempts, 1);
    assert_eq!(st_repeat.in_flight, 0);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    assert!(bridge.collect_new_error_lines(&st_repeat).is_empty());

    // 4. Repair evolve_new.bin WITHOUT touching evolve.gltf: next check detects and reloads it.
    write_triangle_bin_with_mtime(&new_bin, 1.6, 1_700_000_030);
    let repair_check = renderer.check_asset_hot_reload();
    assert_eq!(repair_check.queued, 1);
    let repair_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!repair_wait.timed_out);
    assert_eq!(repair_wait.meshes_committed, 1);
    assert_eq!(repair_wait.failed, 0);
    assert_eq!(decode_calls.load(Ordering::SeqCst), 2);

    let (_, deps_v2, mesh_v2) = renderer
        .core
        .assets
        .get_cached_mesh(&canon)
        .expect("repaired mesh cached");
    assert_eq!(deps_v2, &[normalize_path(&new_bin)]);
    assert!((mesh_first_vertex_x(&mesh_v2) - 0.4).abs() < 1e-4);
    let st_repaired = renderer.streaming_status().unwrap();
    assert!(st_repaired.errors.is_empty());
    assert_eq!(st_repaired.total_reloads, 1);

    // 5. Switch from [evolve_new.bin] to missing [evolve_v3.bin]: suppresses storm, and reverting
    // evolve.gltf back to v2 clears the stale error without re-decoding.
    let (tmp_v3, v3_bin) = write_triangle_gltf(dir.path(), "evolve_v3", 2.4, [0.9, 0.2, 0.2, 1.0]);
    std::fs::rename(&tmp_v3, &gltf_path).unwrap();
    std::fs::remove_file(&v3_bin).unwrap();
    set_mtime_secs(&gltf_path, 1_700_000_040);

    assert_eq!(renderer.check_asset_hot_reload().queued, 1);
    assert_eq!(
        renderer.wait_for_streaming(Duration::from_secs(5)).failed,
        1
    );
    assert_eq!(decode_calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        renderer.check_asset_hot_reload(),
        PrefetchReport {
            queued: 0,
            deduplicated: 0,
            already_ready: 0,
            already_failed: 1,
            deferred: 0,
        }
    );
    assert_eq!(decode_calls.load(Ordering::SeqCst), 3);

    std::fs::write(&gltf_path, &gltf_v2_bytes).unwrap();
    set_mtime_secs(&gltf_path, 1_700_000_020);
    assert_eq!(
        renderer.check_asset_hot_reload(),
        PrefetchReport {
            queued: 0,
            deduplicated: 0,
            already_ready: 1,
            already_failed: 0,
            deferred: 0,
        }
    );
    assert_eq!(decode_calls.load(Ordering::SeqCst), 3);
    assert!(renderer.streaming_status().unwrap().errors.is_empty());
}

#[test]
fn cold_ktx2_rejected_in_skybox_recovers_in_material_slot_and_preserves_shared_path_work() {
    let dir = TempDirGuard::new("skybox_ktx2_recovery");
    let cold_sky_path = dir.path().join("cold_sky.ktx2");
    std::fs::write(&cold_sky_path, bc7_ktx2_fixture(8, true)).unwrap();
    set_mtime_secs(&cold_sky_path, 1_700_000_010);

    let cam = CameraDesc {
        position: [0.0, 0.0, 4.2],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_deg: 50.0,
        ..Default::default()
    };
    let make_box_snap = |name: &str, skybox: Option<&str>, albedo: Option<&str>| {
        let mut ent = make_entity(
            EntityId::new(1, 1),
            "box",
            [0.0, 0.0, 0.0],
            RenderPrimitive::Box,
            [1.0, 1.0, 1.0, 1.0],
            [1.6, 1.6, 1.6],
        );
        ent.texture_path = albedo.map(str::to_string);
        let mut snap = make_snapshot(name, cam.clone(), vec![ent]);
        snap.lighting.skybox = skybox.map(str::to_string);
        snap
    };

    let skybox_only_snap = make_box_snap("sky-only", Some("cold_sky.ktx2"), None);
    let albedo_snap = make_box_snap("albedo-only", None, Some("cold_sky.ktx2"));

    let mut sync_renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    let expected_albedo = sync_renderer
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();

    let mut renderer = HeadlessRenderer::new().expect("wgpu headless renderer");
    renderer
        .enable_streaming(StreamConfig::default().with_max_workers(1))
        .unwrap();

    let cold_canon = normalize_path(&cold_sky_path);
    let cold_canon_c = cold_canon.clone();
    let cold_decodes = Arc::new(AtomicUsize::new(0));
    let cold_decodes_c = Arc::clone(&cold_decodes);
    renderer.set_test_decode_hook(Some(Arc::new(move |path, _kind| {
        if path == cold_canon_c.as_path() {
            cold_decodes_c.fetch_add(1, Ordering::SeqCst);
        }
    })));

    // 1. Cold KTX2 rejected in lighting.skybox does not decode and reports the skybox error.
    let _ = renderer
        .render_to_rgba(&skybox_only_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let st_sky = renderer.streaming_status().unwrap();
    assert_eq!(st_sky.total_failed, 1);
    assert_eq!(st_sky.errors.len(), 1);
    assert!(
        st_sky.errors[0]
            .message
            .contains("skybox requires a PNG texture, not KTX2")
    );
    assert_eq!(st_sky.errors[0].attempts, 1);
    assert_eq!(cold_decodes.load(Ordering::SeqCst), 0);

    // Repeating skybox-only frame or hot-reload check does not spam failures or decode.
    let _ = renderer
        .render_to_rgba(&skybox_only_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(
        renderer.check_asset_hot_reload(),
        PrefetchReport {
            queued: 0,
            deduplicated: 0,
            already_ready: 0,
            already_failed: 1,
            deferred: 0,
        }
    );
    assert_eq!(renderer.streaming_status().unwrap().total_failed, 1);
    assert_eq!(cold_decodes.load(Ordering::SeqCst), 0);

    // 2. Move cold_sky.ktx2 off skybox to a compatible sRGB material slot with NO disk edit:
    // queues decode, uploads on the next render, matches sync output, and clears the error.
    let _ = renderer
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let recover_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!recover_wait.timed_out);
    assert_eq!(recover_wait.textures_committed, 1);
    assert_eq!(recover_wait.failed, 0);
    assert_eq!(cold_decodes.load(Ordering::SeqCst), 1);

    let recovered_px = renderer
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(recovered_px, expected_albedo);
    let st_recovered = renderer.streaming_status().unwrap();
    assert!(st_recovered.errors.is_empty());
    assert_eq!(st_recovered.cached_textures, 1);
    assert_eq!(st_recovered.total_completed, 1);
    assert_eq!(st_recovered.total_failed, 1);
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &cold_sky_path),
        AssetStreamState::Ready { .. }
    ));
    assert_eq!(renderer.check_asset_hot_reload().already_ready, 1);
    let _ = renderer
        .render_to_rgba(&albedo_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(cold_decodes.load(Ordering::SeqCst), 1);

    // 3. Same path used in BOTH skybox and material: queued and staged work are preserved,
    // material promotes without per-frame re-decodes, active skybox error stays until cleared.
    let shared_path = dir.path().join("shared.ktx2");
    std::fs::write(&shared_path, bc7_ktx2_fixture(8, true)).unwrap();
    set_mtime_secs(&shared_path, 1_700_000_020);
    let shared_canon = normalize_path(&shared_path);

    let both_snap = make_box_snap("shared-both", Some("shared.ktx2"), Some("shared.ktx2"));
    let shared_mat_only = make_box_snap("shared-mat", None, Some("shared.ktx2"));

    let gate = WorkerGate::new();
    let gate_c = Arc::clone(&gate);
    let shared_canon_c = shared_canon.clone();
    let shared_decodes = Arc::new(AtomicUsize::new(0));
    let shared_decodes_c = Arc::clone(&shared_decodes);
    renderer.set_test_decode_hook(Some(Arc::new(move |path, _kind| {
        if path == shared_canon_c.as_path() {
            shared_decodes_c.fetch_add(1, Ordering::SeqCst);
            gate_c.wait_in_worker();
        }
    })));

    // Frame 1: skybox records error and material queues cold decode in the same frame.
    let _ = renderer
        .render_to_rgba(&both_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    gate.wait_until_entered(1, Duration::from_secs(5));

    // Frame 2 while decode is still in flight: skybox does not drop or duplicate queued work.
    let _ = renderer
        .render_to_rgba(&both_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let st_in_flight = renderer.streaming_status().unwrap();
    assert_eq!(st_in_flight.in_flight, 1);
    assert_eq!(st_in_flight.total_failed, 2);
    assert_eq!(st_in_flight.errors.len(), 1);
    assert_eq!(st_in_flight.errors[0].path, shared_canon);
    assert_eq!(st_in_flight.errors[0].attempts, 1);
    assert_eq!(shared_decodes.load(Ordering::SeqCst), 1);

    // Commit staged BC7, then render with both active: staged work is uploaded and promoted
    // while the active skybox error remains visible.
    gate.release();
    let shared_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!shared_wait.timed_out);
    assert_eq!(shared_wait.textures_committed, 1);
    assert_eq!(shared_wait.failed, 0);

    let _ = renderer
        .render_to_rgba(&both_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert!(
        renderer
            .core
            .assets
            .get_cached_material(&shared_canon)
            .is_some()
    );
    let st_both = renderer.streaming_status().unwrap();
    assert_eq!(st_both.cached_textures, 2);
    assert_eq!(st_both.total_completed, 2);
    assert_eq!(st_both.total_failed, 2);
    assert_eq!(st_both.errors.len(), 1);
    assert_eq!(st_both.errors[0].path, shared_canon);
    assert_eq!(st_both.errors[0].attempts, 1);

    // Repeated frames with both active must not re-decode or increment failure counts.
    for _ in 0..2 {
        let _ = renderer
            .render_to_rgba(&both_snap, &cam, 96, 96, Some(dir.path()))
            .unwrap();
    }
    assert_eq!(shared_decodes.load(Ordering::SeqCst), 1);
    let st_both_repeat = renderer.streaming_status().unwrap();
    assert_eq!(st_both_repeat.total_failed, 2);
    assert_eq!(st_both_repeat.errors[0].attempts, 1);
    assert_eq!(st_both_repeat.in_flight, 0);

    // Clearing skybox while keeping the compatible material clears the error without re-decoding.
    let _ = renderer
        .render_to_rgba(&shared_mat_only, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(shared_decodes.load(Ordering::SeqCst), 1);
    let st_cleared = renderer.streaming_status().unwrap();
    assert!(st_cleared.errors.is_empty());
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &shared_path),
        AssetStreamState::Ready { .. }
    ));

    // 4. Corrupt KTX2 referenced by both skybox and material fails decode once without looping.
    let corrupt_path = dir.path().join("corrupt_shared.ktx2");
    std::fs::write(&corrupt_path, b"not valid ktx2").unwrap();
    set_mtime_secs(&corrupt_path, 1_700_000_030);
    let corrupt_canon = normalize_path(&corrupt_path);
    let corrupt_canon_c = corrupt_canon.clone();
    let corrupt_decodes = Arc::new(AtomicUsize::new(0));
    let corrupt_decodes_c = Arc::clone(&corrupt_decodes);
    renderer.set_test_decode_hook(Some(Arc::new(move |path, _kind| {
        if path == corrupt_canon_c.as_path() {
            corrupt_decodes_c.fetch_add(1, Ordering::SeqCst);
        }
    })));

    let corrupt_both = make_box_snap(
        "corrupt-both",
        Some("corrupt_shared.ktx2"),
        Some("corrupt_shared.ktx2"),
    );
    let _ = renderer
        .render_to_rgba(&corrupt_both, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let corrupt_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!corrupt_wait.timed_out);
    assert_eq!(corrupt_wait.failed, 1);
    assert_eq!(corrupt_decodes.load(Ordering::SeqCst), 1);

    for _ in 0..2 {
        let _ = renderer
            .render_to_rgba(&corrupt_both, &cam, 96, 96, Some(dir.path()))
            .unwrap();
        let repeat_wait = renderer.wait_for_streaming(Duration::from_secs(5));
        assert_eq!(repeat_wait.failed, 0);
    }
    assert_eq!(corrupt_decodes.load(Ordering::SeqCst), 1);
    let st_corrupt = renderer.streaming_status().unwrap();
    assert_eq!(st_corrupt.total_failed, 4);
    assert_eq!(st_corrupt.errors.len(), 1);
    assert_eq!(st_corrupt.errors[0].path, corrupt_canon);
    assert_eq!(st_corrupt.errors[0].attempts, 2);

    // 5. Cold skybox rejection also recovers immediately within a non-zero hot_reload_interval.
    let interval_path = dir.path().join("interval_sky.ktx2");
    std::fs::write(&interval_path, bc7_ktx2_fixture(8, true)).unwrap();
    set_mtime_secs(&interval_path, 1_700_000_040);
    let interval_sky_snap = make_box_snap("interval-sky", Some("interval_sky.ktx2"), None);
    let interval_mat_snap = make_box_snap("interval-mat", None, Some("interval_sky.ktx2"));

    renderer
        .enable_streaming(
            StreamConfig::default()
                .with_max_workers(1)
                .with_hot_reload_interval(Duration::from_secs(60)),
        )
        .unwrap();
    let _ = renderer
        .render_to_rgba(&interval_sky_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert_eq!(renderer.streaming_status().unwrap().errors.len(), 1);

    let _ = renderer
        .render_to_rgba(&interval_mat_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    let interval_wait = renderer.wait_for_streaming(Duration::from_secs(5));
    assert!(!interval_wait.timed_out);
    assert_eq!(interval_wait.textures_committed, 1);
    let _ = renderer
        .render_to_rgba(&interval_mat_snap, &cam, 96, 96, Some(dir.path()))
        .unwrap();
    assert!(renderer.streaming_status().unwrap().errors.is_empty());
    assert!(matches!(
        renderer.asset_stream_state(StreamAssetKind::Texture, &interval_path),
        AssetStreamState::Ready { .. }
    ));
}
