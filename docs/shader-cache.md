# Native shader compilation and pipeline caching

Kardyn can reuse compiled graphics pipelines when a desktop application recreates a renderer on the same adapter. The cache lives in the current process. Starting the CLI a second time starts a fresh cache.

## Check your adapter

```sh
./kardyn bench examples/sanctuary-3d/caldera.toml --render --ticks 30 --samples 1 > caldera.json
```

Read `render.shader_cache` in the [benchmark report](benchmarks/README.md). `initialization_ms` measures the cache session during renderer creation. `pipelines_with_cache` counts pipelines supplied with a cache, including those created during a cold start. The count alone cannot tell you how much compilation time was saved.

| Status | Meaning |
| --- | --- |
| `cold-miss` | The renderer began with an empty cache. |
| `warm-hit` | A previous renderer on this adapter supplied matching cache data. |
| `invalidated-rebuild` | The entry's fingerprint changed and the renderer started over. |
| `fallback-*` | The renderer created pipelines without a native pipeline cache. |

Set `KARDYN_SHADER_CACHE=0` to disable caching for comparison. The values `false`, `off` and `no` also work. The Vulkan path requests the optional `PIPELINE_CACHE` feature when supported. Other backends, devices missing that feature and failed cache initializations fall back to ordinary pipeline creation. Drivers can apply their own caches in either mode.

## Rust hosts

Call `HeadlessRenderer::shader_cache_diagnostics()` after creating a renderer. Its `summary()` method returns a single line. The detailed record includes the adapter, fingerprint, compiled shader and pipeline counts, bytes used to seed the cache, bytes captured and compilation times in microseconds. Use `kardyn_render::shader_cache::process_cache_stats()` for total hits, misses, invalidations and resident entries.

```rust
use kardyn_render::HeadlessRenderer;

let renderer = HeadlessRenderer::new()?;
println!("{}", renderer.shader_cache_diagnostics().summary());
drop(renderer);
let next = HeadlessRenderer::new()?;
println!("{}", next.shader_cache_diagnostics().summary());
```

Shader modules belong to one device. Each new device still parses and validates the built-in WGSL for shadow, surface, sky, debug, HUD and post-processing passes. The driver determines how much pipeline creation work it can reuse.

## Cache lifetime and invalidation

Only bytes returned by `wgpu::PipelineCache::get_data()` in this process can seed a new cache. The renderer accepts no files or caller-provided bytes. The adapter key and fingerprint must match. The fingerprint includes the schema, engine version, backend, vendor and device IDs, driver metadata and the built-in shader sources.

To evict one adapter, pass its diagnostic key to `kardyn_render::shader_cache::invalidate_adapter_cache`. To evict all entries, call `clear_process_cache()` in that module. A generation check prevents an initialization already in progress from restoring an invalidated entry. Cache initialization errors discard the affected seed and let rendering proceed without it.

## Verification

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render --lib shader_cache
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render --test shader_cache
```
