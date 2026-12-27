# Streaming textures and meshes

Try Sanctuary with asset streaming enabled. Press F3 to see the number of ready, loading and failed assets.

```sh
KARDYN_STREAMING=1 ./kardyn run examples/sanctuary-3d/scene.toml --window
```

Desktop windows load assets synchronously by default. To tune the worker pool, set `KARDYN_STREAMING_WORKERS` and `KARDYN_STREAMING_MAX_IN_FLIGHT` before launch. These window settings leave captures and benchmarks synchronous.

Rust window hosts can return `Some(StreamConfig::default())` from `WindowHost::streaming_config`. Implement `on_streaming_update` to show progress, handle errors or prefetch a future scene through a cloneable `StreamPrefetcher`.

## What happens during a frame

Workers read files, discover dependencies and decode PNGs, KTX2/BC7 textures and glTF or GLB meshes. This includes sky panoramas, tilemaps, material maps, skeletons, animation clips, embedded images and external buffers. With `KARDYN_LOD=1`, workers also generate mesh detail levels.

At frame start the renderer commits completed assets to its `AssetCache`. GPU uploads, mip generation and bind groups still run on the render thread. Fonts, procedural geometry and simulation queries such as bone sockets remain synchronous. The browser and mobile 2D renderers are unchanged.

- On the first load, pending materials use neutral textures and the sky uses a procedural gradient or clear color. Meshes appear once ready.
- On reload, the last valid asset stays visible until a replacement succeeds. KTX2/BC7 textures are validated against the material slot color space and device limits on the render thread before replacing the cached texture. A failed reload sets `has_fallback` if the previous asset is available. Check `AssetStreamState::Failed`, `StreamStatus::errors` and stderr for details.
- A changed source file or tracked dependency can trigger a retry, and moving a rejected KTX2/BC7 texture to a matching material slot clears its error on the next render without editing the file on disk. Use `check_asset_hot_reload()` to check explicitly. A newer generation or invalidation makes older results stale.
- In the desktop player, successful scene changes and resets clear cached file textures and meshes before the next frame. This also discards pending loads for the previous scene, even if both scenes share a directory. Persistent objects reload their assets on demand. Failed transitions leave the current scene intact. A normal hot reload keeps the previous asset available while its replacement loads.
- Custom window hosts can signal a scene replacement by returning `true` once from `WindowHost::take_asset_reset`. The default is `false`. Headless renderers keep assets until the caller replaces them or calls `invalidate_asset` for a single path or `invalidate_all_assets` for the whole cache.

## Bound the work

`StreamConfig::max_workers` controls concurrency. `max_in_flight` includes queued jobs, active jobs and results awaiting commit. `max_commits_per_poll` limits the work applied in one poll. `hot_reload_interval` controls how often cached sources are checked.

Repeated requests for the same kind and normalized path share the pending job. A full queue returns `StreamSubmit::Deferred`. Retry deferred requests later. Waiting for accepted jobs alone cannot load a deferred request.

## Prefetch in Rust

From the repository root, this example loads Sanctuary's panorama and hall into a standalone cache. During gameplay call `poll` once per frame. Use `wait_idle` at a loading screen or in a test.

```rust
use kardyn_render::{AssetCache, AssetStreamer, StreamConfig};
use std::time::Duration;

let mut cache = AssetCache::new();
let config = StreamConfig::default().with_max_workers(2).with_max_in_flight(32);
let mut streamer = AssetStreamer::new(config)?;
streamer.prefetch_texture("examples/sanctuary-3d/assets/twilight_skybox.png");
streamer.prefetch_mesh("examples/sanctuary-3d/assets/sanctuary_hall.glb");
let report = streamer.wait_idle(&mut cache, Duration::from_secs(5));
assert!(!report.timed_out);
assert_eq!(report.total_committed(), 2);
```

For an offscreen test with an existing snapshot and asset directory, enable streaming explicitly. Check for deferred work, timeouts and errors before comparing pixels. For KTX2/BC7 textures, `wait_for_streaming` drains the decode queue. The first frame that uses a texture validates it against its material slot and the GPU limits. Check for upload errors after rendering too.

```rust
use kardyn_render::{HeadlessRenderer, StreamConfig};
use std::time::Duration;

let mut renderer = HeadlessRenderer::new()?;
renderer.enable_streaming(StreamConfig::default())?;
let batch = renderer.prefetch_snapshot(&snapshot, Some(asset_root));
assert_eq!(batch.deferred, 0);
assert!(!renderer.wait_for_streaming(Duration::from_secs(10)).timed_out);
assert_eq!(renderer.streaming_status().unwrap().total_failed, 0);
let rgba = renderer.render_to_rgba(&snapshot, &snapshot.camera, 1280, 720, Some(asset_root))?;
assert_eq!(renderer.streaming_status().unwrap().total_failed, 0);
assert_eq!(rgba.len(), 1280 * 720 * 4);
```

## Verification

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render --lib streaming
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render --test streaming
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-cli --test caldera prefetched_mesh
```
