# Performance and memory gate

Kardyn pairs two local verification tools to measure long-running memory stability and catch CPU or offscreen rendering regressions on the same machine:

- [crates/kardyn-runtime/examples/scene_soak.rs](../crates/kardyn-runtime/examples/scene_soak.rs): continuous headless 2D (Box2D) and 3D (Jolt) engine soak with repeated `preloadScene` and `loadScene` transitions, persistent entity carry, entity pool churn, non-pooled spawns, components, events, spatial queries, particles, HUD, in-memory saves, bounded log/audio history queues, periodic render snapshots, and post-warmup memory sampling.
- [scripts/perf-gate.py](../scripts/perf-gate.py): paired interleaved baseline vs candidate `kardyn bench` regression runner (`compare`), offline report evaluator (`evaluate`), and soak gate wrapper (`soak`).

See [profiling](profiling.md), [replay benchmarks](benchmarks/README.md), and [large-scene checks](benchmarks/stress-scenes.md) for `kardyn bench` report structure and timing boundaries.

## Continuous 2D and 3D engine soak

Build the release soak binary once with bounded parallelism:

```sh
CARGO_BUILD_JOBS=4 KARDYN_TELEMETRY=0 \
  cargo build --locked -p kardyn-runtime --release --example scene_soak
```

Representative 10,000-tick soak across both 2D and 3D (2,000 warmup ticks, 17 post-warmup samples, 20 scene transitions per mode):

```sh
python3 scripts/perf-gate.py soak \
  --soak-bin target/release/examples/scene_soak \
  --mode both \
  --ticks 10000 \
  --warmup-ticks 2000 \
  --sample-interval 500 \
  --scene-period 500 \
  --max-rss-growth-kib 4096 \
  --max-rust-heap-growth-kib 256 \
  --max-throughput-drop-pct 20
```

Extended 100,000-tick soak (10,000 warmup ticks, 19 post-warmup samples, 200 scene transitions per mode). Running 2D and 3D in separate processes isolates `VmHWM` and allocator arenas per physics backend:

```sh
python3 scripts/perf-gate.py soak \
  --soak-bin target/release/examples/scene_soak \
  --mode 2d \
  --ticks 100000 \
  --warmup-ticks 10000 \
  --sample-interval 5000 \
  --scene-period 500 \
  --max-rss-growth-kib 4096 \
  --max-rust-heap-growth-kib 512

python3 scripts/perf-gate.py soak \
  --soak-bin target/release/examples/scene_soak \
  --mode 3d \
  --ticks 100000 \
  --warmup-ticks 10000 \
  --sample-interval 5000 \
  --scene-period 500 \
  --max-rss-growth-kib 8192 \
  --max-rust-heap-growth-kib 512
```

### What the soak measures

1. **Repeated scene lifecycle**: An entry scene marks a dynamic `runner` entity persistent (`setPersistent`), attaches a `journey` component, preloads `stage_a.toml`, and transitions on tick 1. `stage_a.toml` and `stage_b.toml` then alternate every `--scene-period` ticks via `preloadScene` (background TOML and TypeScript module inspection) and `loadScene` (tearing down and recreating the QuickJS VM, Box2D or Jolt physics world, and entity pools while carrying `runner` and its components).
2. **Continuous runtime churn**: Every stage creates a 16-slot `sparks` entity pool ([entity pools](entity-pools.md)), acquires and releases colliding pooled bodies with components, checks stale release rejection, spawns and despawns non-pooled dynamic entities, runs `raycast` and `overlapSphere`, emits and reads gameplay events, spawns particles, updates HUD and health, saves and loads in-memory slots, plays synthesized audio cues, logs entries, drains live audio, and takes periodic `render_snapshot()` copies.
3. **Zero-allocation sampling**: Sample vectors are pre-allocated before stepping, sample strings use static literals, and Linux `/proc/self/status` (`VmRSS`, `RssAnon`, `VmHWM`, `VmSize`) is read into a fixed stack buffer. A lock-free `GlobalAlloc` wrapper tracks Rust live bytes, peak live bytes, and allocation throughput alongside OS resident memory.
4. **Post-warmup growth and slope**: The baseline sample is recorded at `--warmup-ticks`. Post-warmup metrics report net growth (`final - baseline`), peak growth (`peak - baseline`), and the ordinary least squares (OLS) linear slope in KiB per 10,000 ticks across all post-warmup samples.

## Paired baseline vs candidate benchmark gate

`scripts/perf-gate.py compare` runs interleaved pairs (`baseline, candidate`, then `candidate, baseline`, alternating on each pair) of two `kardyn` executables on the same machine to cancel monotonic thermal and background drift.

Simulation-only comparison across the default 2D/3D replay suite (`platformer-2d`, `signal-drift`, `relay-3d`, `fps-3d`, `third-person-3d`) plus generated 4,096-entity 2D and 3D large scenes:

```sh
python3 scripts/perf-gate.py compare \
  --baseline-bin /path/to/baseline/kardyn \
  --candidate-bin target/release/kardyn \
  --suite all \
  --pairs 3 \
  --warmup 1 \
  --samples 5 \
  --large-entities 4096 \
  --large-ticks 30 \
  --large-samples 3 \
  --max-sim-regression-pct 10 \
  --min-delta-ms 0.25
```

Offscreen rendered comparison (640 by 360, MSAA pinned identically with `--msaa 1`) on 3D replays and 4,096-entity large scenes:

```sh
python3 scripts/perf-gate.py compare \
  --baseline-bin /path/to/baseline/kardyn \
  --candidate-bin target/release/kardyn \
  --workload relay-3d=examples/relay-3d/scene.toml:examples/relay-3d/replay.json \
  --workload fps-3d=examples/fps-3d/scene.toml:examples/fps-3d/replay.json \
  --include-large-scenes \
  --large-entities 4096 \
  --large-ticks 30 \
  --large-samples 3 \
  --pairs 3 \
  --warmup 1 \
  --samples 3 \
  --render \
  --width 640 \
  --height 360 \
  --msaa 1 \
  --max-sim-regression-pct 10 \
  --max-render-regression-pct 10 \
  --max-render-p95-regression-pct 15
```

Offline evaluation of previously captured paired `kardyn bench` JSON reports:

```sh
python3 scripts/perf-gate.py evaluate \
  --name relay-3d \
  --baseline base-pair1.json --baseline base-pair2.json --baseline base-pair3.json \
  --candidate cand-pair1.json --candidate cand-pair2.json --candidate cand-pair3.json \
  --max-sim-regression-pct 10
```

### Gate rules

- **Workload integrity**: Every run must report `schema_version: 1`, `verification.deterministic: true`, matching `scene`, `seed`, `ticks_per_run`, `replay_sha256`, sample count, entity count (for large scenes), and matching render dimensions, MSAA, and quality preset (when `--render` is set).
- **Determinism guard**: Baseline and candidate must produce the same `final_snapshot_sha256` on every pair unless `--allow-snapshot-diff` is explicitly set (which downgrades digest differences to warnings).
- **Pure simulation isolation**: Simulation regression uses `profiling.simulation_ms.total.p50` when present (falling back to `summary.total_ms.p50` for historical v1 reports), keeping offscreen render callback time out of the simulation metric.
- **Thresholds and noise floor**: A metric fails when the median paired percentage delta exceeds the configured threshold (`--max-sim-regression-pct`, `--max-render-regression-pct`, `--max-render-p95-regression-pct`, or optional `--max-alloc-regression-pct`) and the median paired absolute slowdown exceeds `--min-delta-ms` (default `0.25` ms, set `0` for strict percentage gating). Use an odd `--pairs` count such as `3` or `5` for clean paired medians.

## Recorded evidence

Host: Linux 7.0.0 x86-64, AMD Ryzen 9 9950X (16 cores / 32 threads), 29 GiB RAM, integrated Radeon graphics via Vulkan (`RADV RAPHAEL_MENDOCINO`, hardware GPU timestamp queries supported), Rust `1.100.0` release builds, `CARGO_BUILD_JOBS=4`. Paired comparisons ran `kardyn 0.22.0` (baseline) against `kardyn 0.24.0` at commit `abd830e` (candidate) on the same machine.

### Continuous soak evidence (10k, 100k, and 200k ticks)

| Run | Mode | Ticks (warmup) | Transitions | Collisions | Pool reused | Measured ticks/s | Total time | Post-warmup RSS growth | RSS slope (/10k) | Rust live growth |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10k combined | 2d | 10,000 (2,000) | 20 | 1,863 | 2,440 | 80,484 | 128 ms | +472.0 KiB | +577.1 KiB | +109.4 KiB |
| 10k combined | 3d | 10,000 (2,000) | 20 | 1,744 | 2,440 | 83,035 | 127 ms | +1,452.0 KiB | +1,937.1 KiB | +119.4 KiB |
| 100k combined | 2d | 100,000 (10,000) | 200 | 18,693 | 24,400 | 94,098 | 1,083 ms | +1,092.0 KiB | +124.1 KiB | +375.2 KiB |
| 100k combined | 3d | 100,000 (10,000) | 200 | 17,316 | 24,400 | 84,469 | 1,180 ms | +11,672.0 KiB | +1,477.7 KiB | +375.2 KiB |
| 100k isolated | 3d | 100,000 (10,000) | 200 | 17,316 | 24,400 | 78,855 | 1,268 ms | +6,056.0 KiB | +783.5 KiB | +375.2 KiB |
| 200k isolated | 3d | 200,000 (20,000) | 400 | 34,647 | 48,800 | 75,747 | 2,627 ms | +4,692.0 KiB | +200.2 KiB | +239.9 KiB |

Interpreting the soak trajectory:

- **Bounded history fill phase**: The soak emits 1 log and 1 audio cue every 20 ticks. `SimCore` caps log history at 2,048 entries (`MAX_LOG_HISTORY`) and audio event history at 4,096 entries (`MAX_AUDIO_EVENT_HISTORY`). Those ring buffers finish their initial fill around tick 41,000 (logs) and tick 78,000 (audio events), explaining the identical `+375.2 KiB` Rust live growth in both 2D and 3D during the 10k-to-100k run.
- **Post-saturation plateau**: Once both ring buffers reach their caps, Rust live heap bytes stay completely flat at `603.5 KiB` (2D, ticks 80k to 100k) and `610.3 KiB` (3D, ticks 140k to 200k, `+0.0 KiB` across 120 transitions).
- **Allocator arena behavior on 3D scene transitions**: In the 200k isolated 3D run (400 transitions), `VmRSS` settled at `28,264 KiB` (`RssAnon` `11,888 KiB`, `VmSize` `143.7 MiB`) from tick 80,000 through tick 200,000 (`+0 KiB` across the final 240 3D scene transitions). With `scene_period = 50000` (2 transitions across 100,000 ticks and 24,998 pooled body acquire/release cycles), `VmRSS` stayed flat at `22,240 KiB` from tick 90k to 100k. The larger transient RSS jump in `--mode both` 100k (`+11.4 MiB`, dropping to `+5.9 MiB` with `MALLOC_ARENA_MAX=2` and `+5.9 MiB` in an isolated `--mode 3d` process) is consistent with allocator retention across worker threads. This observation does not establish the cause or rule out leaks in other workloads.

### Paired simulation-only benchmark evidence (`--suite all`, 3 interleaved pairs)

| Workload | Ticks | Base sim p50 (ms) | Cand sim p50 (ms) | Paired delta | Base / Cand ticks/s | Alloc (B/tick) | RSS end (MiB) | Snapshot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| platformer-2d | 210 | 1.884 | 1.895 | +0.58% (+0.011 ms) | 111,479 / 110,830 | 974.7 / 974.7 | 22.36 / 22.10 | match |
| signal-drift | 420 | 5.912 | 5.848 | -1.38% (-0.082 ms) | 71,037 / 71,821 | 3,173.5 / 3,173.6 | 23.39 / 22.95 | match |
| relay-3d | 600 | 17.916 | 17.853 | -0.16% (-0.028 ms) | 33,489 / 33,608 | 1,906.3 / 1,906.3 | 25.69 / 25.69 | match |
| fps-3d | 780 | 24.008 | 24.137 | +0.54% (+0.129 ms) | 32,489 / 32,315 | 4,874.2 / 4,874.2 | 26.61 / 26.38 | match |
| third-person-3d | 240 | 9.379 | 9.417 | +0.40% (+0.037 ms) | 25,589 / 25,485 | 30,270.5 / 30,270.5 | 29.37 / 28.75 | match |
| large-2d-4096 | 30 | 1.298 | 1.285 | -1.16% (-0.015 ms) | 23,112 / 23,342 | 0.5 / 0.5 | 56.64 / 57.75 | match |
| large-3d-4096 | 30 | 4.107 | 4.160 | +1.55% (+0.063 ms) | 7,304 / 7,211 | 0.5 / 0.5 | 87.83 / 88.04 | match |

All 7 workloads matched `final_snapshot_sha256` bit-for-bit, with paired simulation deltas between `-1.38%` and `+1.55%` and `0.00%` allocation-rate change.

### Paired offscreen render evidence (640x360, MSAA 1, 3 interleaved pairs)

| Workload | Frames / pair | Base / Cand frame p50 (ms) | Paired p50 delta | Base / Cand frame p95 (ms) | Paired p95 delta | Base / Cand GPU pass p50 (ms) | Paired GPU delta | Snapshot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| relay-3d | 1,800 | 2.229 / 2.211 | -0.37% | 3.826 / 3.694 | -3.45% | 1.538 / 1.528 | +0.37% | match |
| fps-3d | 2,340 | 5.178 / 4.933 | -4.71% | 6.270 / 6.058 | -4.19% | 3.722 / 3.633 | -2.38% | match |
| large-2d-4096 | 90 | 0.774 / 0.752 | -2.71% | 2.007 / 2.015 | +0.39% | 0.073 / 0.072 | -1.53% | match |
| large-3d-4096 | 90 | 4.013 / 4.018 | +0.12% | 5.416 / 5.187 | -4.80% | 1.962 / 1.965 | +0.34% | match |

## Limits and caveats

- **Gate simulation CPU separately from `--render`**: During rendered runs, synchronous offscreen GPU readback (`device.poll(Wait)`) stalls the host thread every tick, which evicts CPU caches and perturbs CPU boost clocks. On `fps-3d`, pure simulation time stayed within `+0.54%` across 3 sim-only pairs (`24.0 ms`), whereas during `--render` the same pure simulation slice ranged between `60 ms` and `98 ms`. Always use sim-only `compare` for tight CPU simulation gating and `--render` for frame, submit, readback, and GPU pass gating.
- **Headless soak exclusions**: `crates/kardyn-runtime/examples/scene_soak.rs` does not initialize `wgpu`, GPU VRAM allocations, window swapchains, live audio output threads, or filesystem save writes (save slots run in memory under test mode). Pair it with `scripts/perf-gate.py compare --render` to cover offscreen GPU rendering and texture cache bytes.
- **OS memory visibility**: Process RSS (`VmRSS`, `RssAnon`, `VmHWM`) is read from `/proc/self/status` on Linux and captures Rust, QuickJS C heap, Box2D, and Jolt allocations at 4 KiB page granularity. On macOS and Windows, process RSS fields are `null` and only tracked Rust heap live bytes are checked (setting `--max-rss-growth-kib` or `--max-rss-slope-kib-per-10k` fails explicitly rather than passing silently).
- **Allocator retention vs leaks**: System allocators retain freed heap arenas across worker threads and large teardowns. Short runs (10k ticks) can still reflect ring-buffer warmup and arena creation; use extended runs (100k to 200k ticks) and inspect the per-sample trajectory to distinguish one-time warmup plateaus from linear leaks.
- **Same-machine requirement**: Never compare absolute timings across different CPUs, GPUs, drivers, OS builds, or thermal states. Compare paired runs built with identical compiler profiles on the same host.

## Verification commands

```sh
CARGO_BUILD_JOBS=4 KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-runtime --test soak
CARGO_BUILD_JOBS=4 KARDYN_TELEMETRY=0 cargo clippy --locked -p kardyn-runtime --example scene_soak --test soak -- -D warnings
python3 scripts/test-perf-gate.py -v
```
