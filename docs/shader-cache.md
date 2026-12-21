# Native shader compilation and pipeline cache

`kardyn-render` compiles its built-in WGSL shaders once per `wgpu::Device` initialization and backs all `RenderCore` render pipelines with a native `wgpu::PipelineCache` when the active adapter and device support it. Unsupported backends and devices without `wgpu::Features::PIPELINE_CACHE` use a safe `cache: None` fallback.

## Covered shaders and render pipelines

`RenderCore` routes every native shader module and render pipeline through `shader_cache::PipelineCacheSession`:

- **Shader modules (9 per device)**: `shadow.wgsl`, `skinned_shadow.wgsl`, `shader.wgsl`, `shader.wgsl + skinned_vs.wgsl`, `sky.wgsl`, `debug.wgsl`, `hud.wgsl`, `ssao.wgsl` (multisampled or single-sampled variant), and `post.wgsl`.
- **Render pipelines (30 per device)**:
  - Shadow passes (3): rigid, instanced rigid, and skinned depth pipelines.
  - Main surface passes (16): opaque solid, two-sided solid, general opaque, transparent, instanced, and skinned pipelines in both SDR and HDR (`Rgba16Float`) variants.
  - Skybox dome (2): SDR and HDR pipelines.
  - Debug line overlay (2): SDR and HDR pipelines.
  - Screen-space HUD (2): MSAA scene-pass HUD and final single-sample HUD pipelines.
  - Post-processing and SSAO (5): SSAO depth pass, AO blur, bright extract, bloom blur, and final composite/tonemap pipelines.

Both `HeadlessRenderer` and the desktop `WindowRunner` request `wgpu::Features::PIPELINE_CACHE` when the selected adapter advertises it, OR'ing it into their existing optional device features.

## Process-local caching and safety model

`wgpu::Device::create_pipeline_cache` is `unsafe` because graphics drivers (such as Vulkan `vkCreatePipelineCache`) do not validate arbitrary or untrusted binary cache blobs against memory safety bugs. To preserve soundness:

- **No disk or external byte inputs**: the cache store never reads or writes pipeline cache files on disk and exposes no API accepting `&[u8]`, `Vec<u8>`, or file paths.
- **Type-enforced provenance**: stored bytes are wrapped in a private `VerifiedPipelineBlob` type inside `crates/kardyn-render/src/shader_cache.rs` that can only be constructed directly from `wgpu::PipelineCache::get_data()` in the current process.
- **Strict key and fingerprint checks**: blobs are stored in a thread-safe, process-local map keyed by `wgpu::util::pipeline_cache_key(&adapter_info)`. Before seeding a new `wgpu::PipelineCache`, the session verifies that the adapter key and full fingerprint match (schema version, crate version, backend, vendor/device IDs, driver strings, and a deterministic 64-bit FNV-1a digest of the built-in WGSL sources).
- **Safe driver fallback**: `create_pipeline_cache` always sets `fallback: true` and runs inside `Validation`, `OutOfMemory`, and `Internal` `wgpu` error scopes. If initialization returns an error, any seeded entry for that adapter key is evicted and the renderer falls back cleanly to `cache: None` with `ShaderCacheStatus::FallbackInitError`.

Because the cache is keyed per adapter and shared across device reinitializations in the same process, recreating `HeadlessRenderer` or reinitializing a desktop device reuses compiled pipeline binaries without losing pipeline variants across swapchain formats or MSAA sample counts.

## Invalidation behavior

Entries in the process-local cache are invalidated in three ways:

1. **Automatic fingerprint mismatch**: if the shader digest, cache schema version, engine version, or adapter driver metadata changes for an existing adapter key, the stale blob is evicted before creating a cache. Compilation proceeds with an empty cache (`data: None`), reports `ShaderCacheStatus::InvalidatedRebuild`, and stores the newly captured blob.
2. **Explicit invalidation**:
   - `kardyn_render::shader_cache::invalidate_adapter_cache(adapter_key)` removes one adapter entry and returns whether an entry was evicted.
   - `kardyn_render::shader_cache::clear_process_cache()` removes all cached adapter entries and returns the count removed.
3. **Concurrent invalidation protection**: each store tracks a monotonic generation counter. If invalidation runs while a renderer initialization is mid-flight, the finishing session skips writing its pre-invalidation blob back into the store.

## Diagnostics API

Inspect per-renderer compilation and cache diagnostics through `HeadlessRenderer::shader_cache_diagnostics(&self) -> &ShaderCacheDiagnostics` or format a compact one-line summary with `ShaderCacheDiagnostics::summary(&self)`.

Key fields on `ShaderCacheDiagnostics`:

- `status`: `ShaderCacheStatus` (`WarmHit`, `ColdMiss`, `InvalidatedRebuild`, `FallbackUnsupportedAdapter`, `FallbackFeatureDisabled`, `FallbackDisabledByEnv`, `FallbackInitError`).
- `backend`, `adapter_name`, `adapter_key`, `feature_enabled`: active `wgpu` backend and pipeline cache capability metadata.
- `shader_fingerprint`: 64-bit digest of the built-in WGSL shader set and schema.
- `shader_modules_compiled`, `pipelines_compiled`, `pipelines_with_cache`: real counts observed during `RenderCore` setup.
- `seeded_bytes`, `captured_bytes`, `updated_process_cache`: byte sizes fed into `create_pipeline_cache` and captured back via `PipelineCache::get_data()`.
- `shader_compile_time_us`, `pipeline_compile_time_us`, `total_compile_time_us`: wall-clock compilation timings in microseconds.
- `store_hits`, `store_misses`, `store_invalidations`, `store_entries`: backing process-local store counters captured at session completion.

Process-wide store metrics are also available at any time via `kardyn_render::shader_cache::process_cache_stats() -> ShaderCacheStoreStats`.

## Configuration

Native pipeline caching is enabled by default whenever the adapter and device support it. Set `KARDYN_SHADER_CACHE=0` (also accepts `false`, `off`, or `no`, case-insensitive) to force the safe `cache: None` fallback path without touching the process-local store.

## Verification

Run the shader cache unit and headless GPU tests with telemetry disabled:

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render shader_cache::
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render --test shader_cache
```

Run the full `kardyn-render` test suite and Clippy:

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render
KARDYN_TELEMETRY=0 cargo clippy --locked -p kardyn-render --all-targets -- -D warnings
```

## Exact limitations

- **Process-local lifetime only**: pipeline cache blobs live in process memory and are not persisted across separate process launches. This is an explicit safety boundary to avoid passing untrusted or tampered disk bytes to `unsafe wgpu::Device::create_pipeline_cache`.
- **Vulkan-only native `PipelineCache` in `wgpu` 31.0.1**: `wgpu::Features::PIPELINE_CACHE` and `wgpu::util::pipeline_cache_key` currently support Vulkan only. Metal, Direct3D 12, OpenGL, and WebGPU adapters automatically use the safe `cache: None` fallback and rely on OS or driver-level caches.
- **Per-device WGSL module compilation**: `wgpu::ShaderModule` handles are tied to a single `wgpu::Device`, so WGSL parsing and validation still run once per device creation (shared across all pipelines created on that device).
- **Driver-dependent speedup**: many desktop GPU drivers maintain internal disk shader caches beneath Vulkan, so measured wall-clock compilation savings vary across drivers and hardware.
- **Mobile unchanged**: `kardyn-mobile` and `MobileRenderer`'s 2D `Flat` pass do not request `wgpu::Features::PIPELINE_CACHE` and continue to use the safe fallback path unchanged.
