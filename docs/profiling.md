# Native CPU, GPU, and memory profiling

`kardyn bench` records deterministic simulation timing, offscreen CPU render phases, GPU render-pass timestamps (where supported by the graphics device), and measured Rust heap allocation statistics in its [version 1 JSON report](benchmarks/bench.schema.json).

## Running profiled benchmarks

Simulation-only benchmark (no graphics adapter required):

```sh
KARDYN_TELEMETRY=0 kardyn bench examples/relay-3d/scene.toml \
  --replay examples/relay-3d/replay.json --warmup 1 --samples 5 > relay-sim.json
```

Offscreen rendered benchmark with CPU render phases and GPU timestamp queries:

```sh
KARDYN_TELEMETRY=0 kardyn bench examples/fps-3d/scene.toml \
  --replay examples/fps-3d/replay.json --warmup 1 --samples 3 \
  --render --width 640 --height 360 > fps-render.json
```

Disable GPU timestamp queries while keeping CPU render phase timings and memory tracking active:

```sh
KARDYN_TELEMETRY=0 kardyn bench examples/fps-3d/scene.toml \
  --replay examples/fps-3d/replay.json --warmup 1 --samples 3 \
  --render --no-gpu-timestamps > fps-render-cpu-only.json
```

## Comparing render builds

Replay the same inputs on the same GPU. Record the adapter, backend, internal resolution, sample count, camera transform and field of view. Include a close view and a wide view, then compare each view's p95 separately. Run the builds one at a time and repeat in reverse order to check for contention or thermal drift.

The offscreen CLI benchmark includes pixel readback. If your own harness waits for GPU completion without copying pixels, compare it only with runs using that same method. Capture frames outside the timing loop at matching simulation ticks to check for missing geometry, changed shadows or reflection artifacts.

## Schema compatibility

Reports keep `schema_version: 1` and keep top-level `units` unchanged (`{"time": "ms", "throughput": "ticks/s"}`). All profiling and memory sections are additive optional properties (`profiling`, `memory`, and `render.material_texture_bytes`, `render.cpu_ms`, `render.gpu`), each carrying its own explicit `units` and `coverage` metadata. Existing v1 benchmark reports remain valid against `docs/benchmarks/bench.schema.json`, and new reports remain readable by consumers expecting v1 required fields.

## CPU profiling

### Simulation breakdown (`profiling.simulation_ms`)

Units: `ms` per measured run (`count`, `min`, `p50`, `p95`, `p99`, `max` using nearest-rank percentiles).

- `total`: Pure CPU simulation time for the run (`sample.total_ms - render_observer`, clamped at `0.0`).
- `script`: Fixed-update, collision, and post-step script callbacks (`sample.script_ms`).
- `physics`: Runtime physics step phase (`sample.physics_ms`).
- `other`: Remaining runtime work outside script, physics, and the render callback (input sampling, entity/animation/particle/audio stepping, and clock book-keeping).
- `render_observer`: Total wall-clock time spent inside the per-tick offscreen render callback, including snapshot creation and teardown, render submission and readback, and frame profile recording (`0.0` when `--render` is omitted). `render.frame_ms` still measures snapshot creation through synchronous RGBA readback only.

### Offscreen render CPU phases (`render.cpu_ms`)

Present when `--render` is set. Units: `ms` per measured frame, pooled across all measured runs (`ticks_per_run * sample_count` frames).

- `snapshot`: `Simulation::render_snapshot()` wall time.
- `prepare`: Pre-batching setup in `RenderCore::render_into_view` (font, streaming poll, render target sizing, environment texture, lights, frusta, and occluders).
- `scene_build`: `build_scene_batches_with_streaming` (culling, material grouping, and mesh batch construction).
- `upload`: GPU uploads for textures, static/skinned meshes, skin joints, uniforms, debug geometry, HUD geometry, and instance buffers.
- `encode`: Render-pass recording, offscreen texture-to-buffer readback copy, timestamp query resolution, and `CommandEncoder::finish()`.
- `submit`: `wgpu::Queue::submit` wall time.
- `total_submit`: Host submission sum (`prepare + scene_build + upload + encode + submit`), excluding snapshot creation and blocking GPU wait.
- `readback_wait`: `HeadlessRenderer::read_submitted_frame` wall time (buffer mapping, `device.poll(Wait)`, tight RGBA row copy, timestamp readback, and unmap).

## GPU profiling (`render.gpu`)

Present when `--render` is set. Units: `time` in `ms`, `timestamp_period` in `ns/tick`.

### How GPU timestamps work

- During device creation, `HeadlessRenderer` requests `wgpu::Features::TIMESTAMP_QUERY` conditionally by OR-ing it into optional adapter features alongside other optional features (such as `TEXTURE_COMPRESSION_BC`).
- Before enabling timestamp writes, the profiler verifies both `device.features().contains(wgpu::Features::TIMESTAMP_QUERY)` and that `queue.get_timestamp_period()` returns a positive finite nanosecond tick period.
- When active, each render pass in `RenderCore::render_into_view` attaches `wgpu::RenderPassTimestampWrites` (`beginning_of_pass_write_index` and `end_of_pass_write_index`) from a per-slot `wgpu::QuerySet` (up to 32 passes / 64 queries per frame, double-buffered to match `HeadlessRenderer`'s two ping-pong slots).
- After `copy_texture_to_buffer`, the same command encoder resolves recorded queries via `CommandEncoder::resolve_query_set` into a `QUERY_RESOLVE | COPY_SRC` buffer and copies them into a `COPY_DST | MAP_READ` buffer.
- `read_submitted_frame` maps the timestamp readback buffer alongside the RGBA readback buffer before the single `device.poll(PollType::wait_indefinitely())` call, avoiding extra synchronization round-trips.
- Raw `u64` tick deltas are scaled to milliseconds via `delta_ticks * timestamp_period_ns / 1_000_000.0`. Inverted raw deltas (`end < begin`) clamp to `0.0`.

### Pass names and aggregates

- `total_pass_ms`: Sum of all recorded render pass GPU durations in a frame. This can exceed `span_ms` when the GPU overlaps independent passes.
- `span_ms`: Elapsed GPU clock from the earliest pass start timestamp to the latest pass end timestamp in a frame.
- `passes_ms`: Per-pass distributions keyed by pass name:
  - `shadow_near`, `shadow_far`, `shadow_spot`: Shadow map cascades and spotlight shadow map. Cached rigid shadow layers that are skipped on a frame do not emit timestamps for that frame, which is reflected in each pass distribution's `count`.
  - `planar_reflection_depth` prepares depth for a capture with masked geometry when its scissor covers at least 48,000 capture pixels. Smaller captures skip this pass.
  - `planar_reflection` measures the experimental desktop reflection color pass at half the internal width and height. Its `count` excludes frames without a capture. Shading the reflective surface itself is part of the main scene pass.
  - `depth_prepass` draws depth before shading opaque and masked geometry. Include this work when comparing the main scene against an older renderer.
  - `hdr_main` or `main`: Main scene geometry, skybox, transparent, and debug pass.
  - `ssao_depth` copies depth sample zero into a single-sample texture for ambient occlusion when MSAA is enabled. Single-sample rendering skips this pass.
  - `ssao`, `ssao_blur_h`, `ssao_blur_v`, `ssao_clear`: Screen-space ambient occlusion passes.
  - `bloom_extract`, `bloom_blur_h`, `bloom_blur_v`, `bloom_clear`: Bloom extraction and blur passes. When multiple blur iterations run in one frame, same-named pass durations sum into that frame's entry.
  - `post_composite_hud`: HDR tone-map composite and HUD overlay pass.
  - `scale_resample_hud`: Resolution-scale resample and HUD pass when rendering at non-1.0 scale without post-processing.

Use `span_ms` for comparisons across builds. Adding individual p95 values can overstate the total because the slowest samples can occur in different frames. Scenes with both moving and stationary shadow casters can cache a second three-layer depth texture after two identical rigid-shadow inputs. With 2048 × 2048 maps and 32-bit depth this costs 48 MiB of GPU memory.

### Graceful absence

When GPU timestamps cannot or should not be collected, rendering and CPU profiling continue normally and `render.gpu` reports:

- `supported`: Hardware/device capability (`true` or `false`).
- `available`: `false`.
- `reason`: Explicit explanation (for example `"device does not support wgpu::Features::TIMESTAMP_QUERY"`, `"queue returned non-positive or non-finite timestamp period"`, or `"disabled by --no-gpu-timestamps"`).
- `timestamp_period_ns`: `null`.
- `frames_measured`: `0`.
- `total_pass_ms`: `null`.
- `span_ms`: `null`.
- `passes_ms`: `{}`.

### GPU coverage limits

- Render pass timestamps measure GPU work inside render passes only. Offscreen `copy_texture_to_buffer` readback transfers and `resolve_query_set` / `copy_buffer_to_buffer` transfers execute outside render passes and are excluded from `render.gpu` (they remain included in `render.frame_ms` and `render.cpu_ms.readback_wait`).
- Hardware timestamp granularity and pass overlap vary by GPU architecture and driver.

## Memory allocation tracking (`memory`)

Units: `size` in `bytes`, `count` in `allocations`, `rate` in `bytes/tick`.

### What is measured

1. **Rust global allocator (`rust_heap`)**:
   - The `kardyn` CLI binary installs a lock-free `GlobalAlloc` wrapper over `std::alloc::System` gated by an initially `false` relaxed atomic flag. Outside `kardyn bench` (normal `kardyn run`, exported native games, and all other CLI commands), every `alloc`, `alloc_zeroed`, `realloc`, and `dealloc` forwards directly to `std::alloc::System` with no atomic writes or accounting overhead.
   - `kardyn bench` enables tracking once at command entry, before loading scenes, replays, simulations, or renderers, so `live_bytes_*` reflects the full benchmark simulation and harness heap allocated after `bench` starts.
   - Every measured run opens an `AllocationScope` around simulation stepping (and per-tick rendering when `--render` is set), excluding warm-up runs, scene loading, determinism verification, and JSON serialization from the per-run deltas.
   - Monotonic atomic counters track `alloc_calls`, `dealloc_calls`, `realloc_calls`, `allocated_bytes`, and `deallocated_bytes` across all threads in the process using requested `Layout::size()` bytes.
   - `realloc` accounts net size delta: growing `realloc` adds `new_size - old_size` to `allocated_bytes`; shrinking `realloc` adds `old_size - new_size` to `deallocated_bytes`. Every successful `realloc` increments `realloc_calls`.
   - `net_bytes` always equals `allocated_bytes - deallocated_bytes` (and can be negative when allocations created before the run window are freed during the run). Whenever no pre-bench untracked allocation clamps tracked live bytes to zero inside the run window, `live_bytes_end - live_bytes_start == net_bytes` also holds exactly.
   - `peak_live_bytes` records the high-water mark of tracked live Rust heap bytes during the measured run (relative to the `kardyn bench` activation baseline), and `peak_delta_bytes` reports `peak_live_bytes - live_bytes_start`.
2. **Process resident set size (`process_rss`)**:
   - On Linux, `/proc/self/status` `VmRSS` and `VmHWM` are sampled outside the Rust heap window at run boundaries and converted from KiB to bytes (`process_rss_bytes_start`, `process_rss_bytes_end`, `process_peak_rss_bytes`).
   - On platforms without `/proc/self/status`, these fields are `null`.
3. **Logical material texture cache (`render.material_texture_bytes`)**:
   - When `--render` is enabled, `render.material_texture_bytes` reports the logical byte size of cached material textures including mip levels from `HeadlessRenderer::material_texture_bytes()`.

### Explicit exclusions and limits

- Process startup and CLI-parsing allocations that happen before `kardyn bench` activates tracking are excluded from the `live_bytes_*` baseline. Because the allocator delegates directly to `std::alloc::System` without per-allocation headers or side tables, any later deallocation or shrink of a pre-bench allocation still counts in `deallocated_bytes` (and `dealloc_calls` or `realloc_calls`). If freeing an untracked pre-bench allocation would push tracked live bytes below zero, live bytes clamp at `0` rather than underflowing, and the clamped excess is tracked separately so subsequent windows retain an accurate live-byte baseline (if clamping occurs inside a measured window, `live_bytes_end - live_bytes_start` equals `net_bytes` plus the clamped bytes rather than `net_bytes` alone).
- Direct C and C++ `malloc`, `new`, and `mmap` allocations bypass Rust's `#[global_allocator]` and are excluded from `rust_heap`. This includes QuickJS (`rquickjs`), Jolt (`oxijolt`), Box2D (`boxdd`), and native Vulkan/Metal/Direct3D driver allocations. Their resident CPU pages appear in Linux `process_rss` only at OS page granularity.
- GPU device-local VRAM allocations (render targets, buffers, pipelines, driver heaps) are excluded from `rust_heap` and `process_rss`.
- System allocator rounding, internal fragmentation, and header metadata beyond `Layout::size()` are excluded from `rust_heap`.
- `rust_heap` counters are process-wide across all Rust threads; if background threads allocate via Rust's global allocator during a run window, those allocations are included.

## Programmatic API (`kardyn-render`)

`HeadlessRenderer` exposes profiling controls directly for Rust callers:

- `gpu_timestamp_capabilities(&self) -> &GpuTimestampCapabilities`
- `set_profiling_enabled(&mut self, enabled: bool)` (disabled by default, so non-profiled renders allocate no GPU query sets or readback buffers)
- `set_gpu_timestamps_enabled(&mut self, enabled: bool)`
- `last_frame_profile(&self) -> Option<&FrameProfile>`

## Verification commands

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render profiler
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-cli --bin kardyn bench_memory
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-cli --bin kardyn bench_profile
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-cli --test bench
KARDYN_TELEMETRY=0 cargo clippy --locked -p kardyn-render -p kardyn-cli --tests -- -D warnings
```
