# Asynchronous native texture and mesh streaming

`kardyn-render` supports opt-in asynchronous texture and glTF/GLB mesh streaming on native targets. Off-thread workers handle filesystem I/O, dependency discovery, decoding, LOD generation, and timestamp hashing, then hand completed CPU payloads into the existing `AssetCache` on the render or owner thread.

Deterministic headless rendering stays synchronous by default. No background streaming threads start unless you opt in.

## What is streamed

When streaming is enabled on `RenderCore` (via `HeadlessRenderer::enable_streaming`, `WindowHost::streaming_config`, or `KARDYN_STREAMING=1` in desktop windows), the following file-backed assets decode off-thread:

- **2D and 3D PNG material textures**: 2D tilemaps (`tile.texture_path`), 2D sprites (`ent.texture_path`), and 3D albedo, normal, and metallic-roughness maps (`ent.texture_path`, `ent.normal_texture_path`, `ent.metallic_roughness_texture_path`).
- **KTX2 / BC7 textures**: Parsed off-thread with authored mip chains intact.
- **Equirectangular PNG skyboxes**: `snapshot.lighting.skybox`.
- **3D glTF and GLB meshes**: Rigid meshes, reduced LODs (`KARDYN_LOD=1`), skeletal skins, animation clips, embedded PBR textures, external `.bin` buffers, and external image URIs (including hidden preload-only spawn templates).

## What is not streamed

- **GPU resource creation and upload**: `wgpu` texture creation, RGBA mipmap generation, bind group creation, and vertex/index buffer upload run on the render thread after completed CPU payloads commit into `AssetCache`.
- **HUD fonts**: `snapshot.font` (`FontAtlas`) loads synchronously.
- **Procedural and runtime-generated geometry**: Heightfield terrain meshes, primitive boxes, spheres, capsules, planes, trails, particles, debug lines, HUD geometry, and procedural sky gradients.
- **Simulation-side asset queries**: `AssetCache` reads in `kardyn-runtime` (for example, skeletal sockets and animation durations used by gameplay) stay synchronous and deterministic.
- **Headless default mode**: `HeadlessRenderer::new()` remains synchronous until `enable_streaming` is called explicitly.
- **Mobile 2D flat path and Web/WASM**: Mobile 2D (`Flat` in `mobile.rs`) and `kardyn-wasm` are unchanged.
- **Automatic LRU cache eviction**: Cache entries remain resident until replaced by hot reload or cleared via `invalidate_asset` / `invalidate_all_assets`.

## Architecture and thread safety

1. **Bounded worker pool and queue**: `StreamConfig` bounds both concurrent OS worker threads (`max_workers`) and total jobs in flight (`max_in_flight`, covering queued, active, and uncommitted ready payloads). When capacity is full, new requests return `StreamSubmit::Deferred` without blocking the caller or the render loop.
2. **Lock-free I/O and decoding**: Worker threads only hold the coordinator mutex while popping jobs or recording completions. All disk reads, PNG/KTX2/glTF decoding, and metadata checks run outside the lock.
3. **Deduplication**: Requests normalize paths (canonicalizing existing files or the nearest existing parent directory for missing files). Repeated requests for the same `(StreamAssetKind, path)` while queued, decoding, or awaiting commit increment `total_deduplicated` and return `StreamSubmit::AlreadyInFlight` instead of spawning duplicate work.
4. **Atomic handoff and stale-result protection**: `AssetStreamer::poll` (and `RenderCore::render_into_view` at frame start) commits completed `Arc<RgbaImage>`, `Arc<Bc7>`, and `Arc<LoadedMesh>` payloads into `AssetCache` on the owner thread, optionally paced by `max_commits_per_poll`. Each job carries an epoch and per-key generation; if an asset is invalidated or superseded by a newer disk edit while a worker is mid-decode, the stale completion is discarded rather than overwriting newer state.
5. **Fallback behavior during loads and hot reloads**:
   - During a cold load, pending textures fall back to the renderer's neutral white albedo, flat normal, or white metallic-roughness maps, pending skyboxes fall back to procedural sky or clear color, and pending meshes skip drawing until ready.
   - During a hot reload of a modified file (including modified external glTF `.bin` or image files), the previous cached asset stays rendered without flickering until the new version finishes decoding and swaps in atomically.
6. **Visible status and error handling**:
   - Decode, I/O, and GPU texture upload errors (such as a BC7 sRGB/linear mismatch) do not abort streaming frames.
   - Errors are stored in `StreamStatus::errors` (`Vec<StreamErrorRecord>`) and reflected by `AssetStreamState::Failed`.
   - Failed hot reloads keep the last valid cached asset active (`has_fallback: true`).
   - Unchanged failing files are not retried every frame; once the file or any tracked glTF dependency changes on disk (or `invalidate_asset` is called), streaming automatically retries and clears the error upon success.

## Public Rust API

All types are re-exported from the `kardyn_render` crate root (and defined in `kardyn_render::streaming`):

- `StreamConfig`: Configure `max_workers`, `max_in_flight`, `max_commits_per_poll`, and `hot_reload_interval`.
- `AssetStreamer`: Standalone bounded streamer operating against any `AssetCache` (`prefetch_texture`, `prefetch_mesh`, `prefetch_snapshot`, `poll`, `wait_idle`, `check_hot_reload`, `invalidate_path`, `invalidate_all`, `status`, `status_with_cache`, `asset_state`, `prefetcher`).
- `StreamPrefetcher`: Cloneable `Send + Sync` handle for submitting prefetches and querying status from background threads or `WindowHost` callbacks.
- `HeadlessRenderer` opt-in methods: `enable_streaming`, `disable_streaming`, `is_streaming_enabled`, `streaming_prefetcher`, `prefetch_texture`, `prefetch_mesh`, `prefetch_snapshot`, `poll_streaming`, `wait_for_streaming`, `check_asset_hot_reload`, `invalidate_asset`, `invalidate_all_assets`, `streaming_status`, `asset_stream_state`.

Example standalone prefetch into `AssetCache`:

```rust
use kardyn_render::{AssetCache, AssetStreamer, StreamConfig};
use std::time::Duration;

let mut cache = AssetCache::new();
let mut streamer = AssetStreamer::new(
    StreamConfig::default()
        .with_max_workers(2)
        .with_max_in_flight(32),
)?;

streamer.prefetch_texture("assets/brick.png");
streamer.prefetch_mesh("assets/prop.glb");

// Poll incrementally per frame, or wait during a loading barrier:
let report = streamer.wait_idle(&mut cache, Duration::from_secs(5));
assert!(!report.timed_out);
```

Example opt-in `HeadlessRenderer` prefetch:

```rust
use kardyn_render::{HeadlessRenderer, StreamConfig};
use std::time::Duration;

let mut renderer = HeadlessRenderer::new()?;
renderer.enable_streaming(StreamConfig::default().with_max_workers(2))?;
renderer.prefetch_snapshot(&snapshot, Some(asset_root));
renderer.wait_for_streaming(Duration::from_secs(10));
let rgba = renderer.render_to_rgba(&snapshot, &camera, 1280, 720, Some(asset_root))?;
```

## Opt-in desktop window integration

Desktop windows stay synchronous by default. Enable streaming in either of two ways:

1. **Programmatic (`WindowHost`)**: Override `WindowHost::streaming_config(&self)` to return `Some(StreamConfig::default())`. Optionally override `WindowHost::on_streaming_update(&mut self, status, prefetcher)` to monitor progress, surface errors in custom UI, or prefetch upcoming scene snapshots.
2. **Environment variable (desktop windows only)**: Set `KARDYN_STREAMING=1` (with optional `KARDYN_STREAMING_WORKERS` and `KARDYN_STREAMING_MAX_IN_FLIGHT`). This environment variable only applies inside `WindowRunner` and never alters headless captures or benchmarks.

When streaming is active in a desktop window:

- Ready assets commit on every frame before rendering.
- Scene hot reloads and resets trigger `check_asset_hot_reload()`.
- Pressing `F3` appends a live `stream: N ready | M loading | E err` summary line to the stats overlay.
- Newly observed streaming errors log once to stderr per asset and attempt count without per-frame log spam.

## Verification

Run the streaming unit and integration suites with telemetry disabled:

```bash
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render streaming
KARDYN_TELEMETRY=0 cargo clippy --locked -p kardyn-render --all-targets
```
