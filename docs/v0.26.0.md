# Kardyn v0.26.0 CPU and GPU performance

Kardyn v0.26.0 targets reusable CPU simulation, script bridge, scene-building, and GPU rendering costs while preserving bit-exact fixed-tick determinism (`final_snapshot_sha256`) and close visual agreement with the development baseline.

See [performance and memory gate](perf-gate.md), [profiling](profiling.md), [instanced passes](instance-passes.md), and [large-scene stress checks](benchmarks/stress-scenes.md) for benchmark definitions and timing boundaries.

## Summary of engine optimizations

### GPU and renderer (`kardyn-render`)

- **GPU-instanced 3D boxes and spheres**: Non-blended 3D `Box`, `Sprite`, `Sphere`, and `Circle` primitives (with `roughness >= 0.01` and positive box extents) now render through lazily uploaded canonical unit meshes (`__prim_box`, `__prim_sphere`, outward CCW winding) via `instanced_batches` instead of CPU per-frame vertex tessellation. Per-material metallic/roughness factors travel through `MaterialUniforms.pbr_factors` so `InstanceRaw` stays at 80 bytes. This unlocks per-cascade frustum culling, box occlusion culling, Early-Z back-face culling (`fs_solid`), and rigid-only shadow cascade caching on primitive-heavy scenes.
- **GPU-instanced rigid hierarchical glTF animation**: Unskinned animated glTF assets (such as `courier.glb`, 49 nodes and 36 rigid mesh draws across 23 meshes) now upload deduplicated local-space node meshes once at load time (`rigid_node_sections`) and submit per-node transforms via GPU instancing (`compute_pose_world_matrices_for_render`) instead of re-transforming all vertices on the CPU every frame.
- **Closed-primitive shadow back-face culling**: Added `instanced_solid_shadow_pipeline` (`cull_mode: Back`), used strictly for guaranteed-closed convex unit boxes and spheres during shadow passes in a two-pass loop (at most one shadow pipeline switch per cascade). Arbitrary glTF meshes keep unculled shadow rendering to preserve single-sided walls and foliage.
- **Front-to-back opaque instanced draw ordering**: Opaque instanced draw slots sort camera-space foreground geometry first, then group by pipeline `SurfaceKind`, then order non-enclosing meshes front-to-back ahead of large enclosing backdrops and terrain so hardware Early-Z rejects occluded `fs_solid` fragments before PBR shading runs.
- **WGSL PBR and SSAO shader reductions**:
  - `shader.wgsl`: Unconditional parallel `albedo_tex`, `normal_tex`, and `mr_tex` sampling (avoiding scalar branch stalls on textured scenes), pre-normalized directional light and fill vectors, orthographic cascade projection without redundant `/ w` division, uniform inverse shadow-map texel step (`cluster_scale.z`) instead of per-pixel `textureDimensions`, zero-work skips for absent decals/point lights/IBL/emissive maps, and multiply-chain Fresnel (`x2 * x2 * x`) replacing `pow(x, 5.0)`.
  - `ssao.wgsl`: Replaced full `mat4x4 * vec4` inverse projections inside the 12-tap SSAO kernel and 10-step contact-shadow raymarch with a two-FMA `depth_to_view_z(d)` helper and reused the center depth fetch.
- **Bounded top-k occluder collection**: `occlusion::collect_into` pre-rejects small or distant boxes via a triangle-inequality solid-angle upper bound before quaternion rotation, maintains only the top 12 candidates, and defers 4-side-plane cross products to the final 12 winners.
- **2D orthographic culling and batch caching**: `Mode2D` entity submission now culls entities outside the orthographic camera bounds using a conservative rotated bounding radius and caches the most recent 2D texture batch slot.
- **Frame scratch reuse and asset-path caching**: `RenderCore` recycles `MeshBatch` buffers, instance vectors, occluder lists, debug vertices, and skinned instance buffers across frames via bounded `SceneBuildScratch`. `AssetCache` caches `raw_path` to canonical-path mappings and validates file timestamps with a single metadata check before falling back to `canonicalize`. Synchronous renders skip re-queueing embedded glTF textures already uploaded at the matching stamp.

### CPU simulation and runtime (`kardyn-runtime`)

- **Bone-socket mesh and pose caching**: `SimCore` caches loaded glTF meshes in `bone_meshes` and tracks per-entity `anim_epoch` plus `cached_bone_pose` on bone-parented children. Repeated `sync_hierarchy_transforms` calls within the same tick (for example after `moveThirdPerson`, rotation updates, and post-physics sync) reuse the evaluated socket transform without OS path syscalls or redundant skeleton traversals, and invalidate immediately when animation advances, clips switch, IK/mix state changes, or parentage changes.
- **Snapshot hot-path cleanup**: `SimCore::build_snapshot` pre-allocates entity and particle vectors, checks `ColliderShape::Heightfield` before cloning colliders, and skips NPC map lookups when a scene has no active NPCs.
- **Zero-allocation navigation status lookup**: Added `ScriptHost::navigation_status(&mut self, name: &str)` backed by direct `Navigation::mover_status` lookup on `SimCore`.

### Script bridge (`kardyn-script`)

- **Bounded TypeScript transpilation cache**: `transpile_typescript` caches successful SWC strip outputs in a bounded 128-entry process-local cache keyed by `(filename, source)`, accelerating repeated scene transitions (`signal-drift`) and soak cycles without caching syntax errors.
- **Pre-cached hook arrays and empty-hook short-circuit**: `JsVm` tracks `has_init`, `has_fixed_update`, `has_after_update`, and `has_collision` flags, populates dedicated hook function arrays at module load time, skips QuickJS VM entry completely when a hook is absent (such as `onCollision` on collision-heavy scenes without collision handlers), and avoids re-writing unchanged `dt`, `hasReplay`, and `isTest` world metadata properties every tick.
- **Direct native bindings replacing JSON round-trips and variadic allocations**:
  - Replaced `Rest<f64>` heap `Vec` allocations and JS wrapper functions for `ui.rect`, `ui.panel`, `ui.bar`, `ui.text`, `setCamera`, and `moveCharacter` with direct typed QuickJS bindings.
  - Replaced per-call `JSON.stringify` / `serde_json` / `JSON.parse` round-trips with direct native bindings for `network.snapshot`, `overlapSphere`, `visionCone`, `hasLineOfSight`, `navigationStatus`, `abilities.{cooldown, status, modifier}`, `inventory.{count, equipped, modifier}`, and `components.has`.
  - Switched hot name lookups (`isActionDown`, `wasActionPressed`, `wasActionReleased`, `animationState`, `setAnimationParameter`, `combatState`, `setHealth`, `damage`, `moveThirdPerson`, `orbitCamera`) from owned `String` to zero-allocation `rquickjs::CString`.

## Measurement methodology and thresholds

The detailed tables compare optimized local builds on the same host with identical environment settings. The baseline uses the v0.25.0 development snapshot saved before the performance changes.

- **Host**: Linux `7.0.0-48-generic` (`x86_64`), AMD Ryzen 9 9950X 16-Core Processor (32 hardware threads).
- **GPU and backend**: AMD RADV `RAPHAEL_MENDOCINO` over Vulkan (`wgpu_timestamp_query`, `timestamp_period_ns = 10.0`).
- **Build configuration**: Release profile, `CARGO_BUILD_JOBS=5`, `KARDYN_TELEMETRY=0`, isolated target directory.
- **Pairing protocol**: `scripts/perf-gate.py compare` ran 3 interleaved AB / BA pairs (`baseline, candidate`, then `candidate, baseline`, then `baseline, candidate`) per workload to reduce ordering effects. Reported deltas are the paired median deltas across pairs.
- **Offscreen render configuration**: `640x360`, `KARDYN_MSAA=1`, hardware Vulkan timestamps enabled (not `--no-gpu-timestamps`).
- **Gate thresholds**:
  - Max pure simulation p50 regression: `+10.0%` (noise floor `0.25 ms`).
  - Max offscreen render frame p50 regression: `+10.0%` (noise floor `0.25 ms`).
  - Max offscreen render frame p95 regression: `+15.0%` (noise floor `0.25 ms`).
  - Determinism: strict `final_snapshot_sha256` equality required (`--allow-snapshot-diff` disabled).

## Comparison with the published v0.25.0 source

A separate run rebuilt the v0.25.0 tag (`36bb029`) and this candidate locally with the same release profile. All seven simulation workloads and six offscreen workloads passed the thresholds above with matching final snapshots. Median offscreen frame times on this Linux Vulkan host were 4.15 ms and 1.93 ms for the 4,096-entity 3D scene and 0.77 ms and 0.58 ms for the 2D scene. These timings include readback and do not predict windowed frame rates. The detailed tables below use the earlier development baseline.

## Paired CPU simulation results

Command:

```sh
KARDYN_TELEMETRY=0 python3 scripts/perf-gate.py compare \
  --baseline-bin /path/to/baseline/kardyn \
  --candidate-bin target/release/kardyn \
  --suite all --pairs 3 --warmup 1 --samples 5 \
  --large-entities 4096 --large-ticks 30 --large-samples 3
```

Status: **PASS** (7/7 workloads pass, 7/7 exact `final_snapshot_sha256` match).

| Workload | Ticks | Total sim p50 (ms) Base / Cand | Paired delta | Script p50 (ms) Base / Cand | Physics p50 (ms) Base / Cand | Alloc (B/tick) Base / Cand | Alloc delta | Snapshot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| platformer-2d | 210 | 1.893 / 1.882 | -2.40% (-0.046 ms) | 1.385 / 1.369 | 0.467 / 0.469 | 974.7 / 974.7 | 0.00% | match |
| signal-drift | 420 | 5.889 / 4.788 | -18.52% (-1.088 ms) | 3.189 / 2.798 | 0.161 / 0.158 | 3176.7 / 1582.3 | -50.19% | match |
| relay-3d | 600 | 17.782 / 16.439 | -7.58% (-1.348 ms) | 7.811 / 6.464 | 9.864 / 9.869 | 1906.3 / 1425.2 | -25.23% | match |
| fps-3d | 780 | 24.391 / 21.972 | -9.92% (-2.420 ms) | 16.118 / 13.737 | 7.972 / 7.931 | 4874.2 / 2389.0 | -50.99% | match |
| third-person-3d | 240 | 10.027 / 5.473 | -45.34% (-4.532 ms) | 7.749 / 4.093 | 2.212 / 1.327 | 30427.2 / 10138.4 | -66.68% | match |
| large-2d-4096 | 30 | 1.298 / 1.277 | -0.51% (-0.007 ms) | 0.015 / 0.002 | 1.275 / 1.269 | 0.5 / 0.5 | 0.00% | match |
| large-3d-4096 | 30 | 4.116 / 4.088 | -0.69% (-0.028 ms) | 0.016 / 0.002 | 4.092 / 4.078 | 0.5 / 0.5 | 0.00% | match |

## Paired offscreen Vulkan render and GPU timestamp results

Command:

```sh
KARDYN_TELEMETRY=0 python3 scripts/perf-gate.py compare \
  --baseline-bin /path/to/baseline/kardyn \
  --candidate-bin target/release/kardyn \
  --workload relay-3d=examples/relay-3d/scene.toml:examples/relay-3d/replay.json \
  --workload fps-3d=examples/fps-3d/scene.toml:examples/fps-3d/replay.json \
  --workload third-person-3d=examples/third-person-3d/scene.toml:examples/third-person-3d/replay.json \
  --workload sanctuary-3d=examples/sanctuary-3d/scene.toml:none \
  --include-large-scenes --ticks 120 --large-entities 4096 --large-ticks 30 \
  --pairs 3 --warmup 1 --samples 3 --large-samples 3 \
  --render --width 640 --height 360 --msaa 1
```

Status: **PASS** (6/6 workloads pass, 6/6 exact `final_snapshot_sha256` match, hardware Vulkan GPU timestamps active on every frame).

| Workload | Ticks | Frame p50 (ms) Base / Cand | Frame delta | Frame p95 (ms) Base / Cand | GPU total p50 (ms) Base / Cand | GPU delta | Alloc (KB/tick) Base / Cand | Alloc delta | Snapshot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| relay-3d | 120 | 2.005 / 1.447 | -27.83% | 3.557 / 3.182 | 1.449 / 1.091 | -24.58% | 828.5 / 108.0 | -86.96% | match |
| fps-3d | 120 | 4.496 / 4.306 | -4.23% | 5.795 / 5.721 | 3.669 / 3.573 | -2.60% | 412.8 / 320.1 | -22.45% | match |
| third-person-3d | 120 | 3.710 / 2.186 | -41.09% | 4.820 / 3.782 | 2.653 / 1.734 | -34.61% | 2818.0 / 212.1 | -92.47% | match |
| sanctuary-3d | 120 | 3.059 / 2.841 | -8.22% | 4.678 / 4.531 | 2.550 / 2.400 | -6.17% | 242.7 / 139.3 | -42.60% | match |
| large-2d-4096 | 30 | 0.769 / 0.578 | -24.85% | 2.010 / 1.888 | 0.072 / 0.071 | -0.56% | 3286.4 / 2038.5 | -37.97% | match |
| large-3d-4096 | 30 | 4.077 / 1.892 | -52.89% | 5.222 / 3.626 | 1.979 / 1.249 | -36.44% | 12029.5 / 2046.6 | -82.99% | match |

### Per-pass Vulkan GPU timestamps and CPU render phase breakdown

Measured across 3 samples per scene (`640x360`, `KARDYN_MSAA=1`, `wgpu_timestamp_query`, `10.0 ns` period):

| Workload | CPU prepare (ms) | CPU scene_build (ms) | CPU upload (ms) | GPU main / hdr_main (ms) | GPU shadow_near (ms) | GPU shadow_far (ms) | GPU shadow_spot (ms) | GPU ssao (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| relay-3d | 0.006 / 0.002 | 0.166 / 0.016 | 0.038 / 0.012 | 0.666 / 0.328 | 0.316 / 0.294 | 0.252 / 0.247 | n/a | 0.061 / 0.060 |
| fps-3d | 0.010 / 0.006 | 0.183 / 0.109 | 0.056 / 0.041 | 2.058 / 1.879 | 0.949 / 0.997 | 0.431 / 0.445 | n/a | 0.110 / 0.109 |
| third-person-3d | 0.007 / 0.004 | 0.476 / 0.036 | 0.068 / 0.022 | 1.596 / 0.783 | 0.485 / 0.431 | 0.306 / 0.277 | n/a | 0.105 / 0.099 |
| sanctuary-3d | 0.008 / 0.004 | 0.073 / 0.027 | 0.029 / 0.024 | 1.159 / 1.025 | 0.347 / 0.341 | 0.253 / 0.256 | 0.535 / 0.498 | 0.075 / 0.074 |
| large-2d-4096 | 0.002 / 0.002 | 0.249 / 0.057 | 0.046 / 0.046 | 0.069 / 0.070 | n/a | n/a | n/a | n/a |
| large-3d-4096 | 0.204 / 0.013 | 0.683 / 0.111 | 0.261 / 0.042 | 0.554 / 0.259 | 0.735 / 0.482 | 0.673 / 0.509 | n/a | n/a |

## Visual correctness verification

All 7 scenes were captured at `640x360` (`KARDYN_MSAA=1`) with both the saved v0.25.0 baseline binary and the v0.26.0 candidate binary and compared pixel-by-pixel across all 230,400 RGBA pixels:

| Scene | Capture tick | Differing pixels | Share | Pixels with channel delta > 1 | Max channel delta | Mean absolute channel delta |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| platformer-2d | 120 | 0 / 230,400 | 0.00% | 0 | 0 | 0.0000 |
| relay-3d | 120 | 6 / 230,400 | 0.00% | 1 | 2 | 0.0000 |
| fps-3d | 120 | 3 / 230,400 | 0.00% | 3 | 149 | 0.0012 |
| third-person-3d | 120 | 133 / 230,400 | 0.06% | 7 | 97 | 0.0012 |
| sanctuary-3d | 60 | 169 / 230,400 | 0.07% | 26 | 3 | 0.0009 |
| large-2d-4096 | 30 | 0 / 230,400 | 0.00% | 0 | 0 | 0.0000 |
| large-3d-4096 | 30 | 157 / 230,400 | 0.07% | 89 | 63 | 0.0042 |

Notes on sub-0.1% boundary differences:

- `platformer-2d` and `large-2d-4096` are bit-for-bit identical.
- `relay-3d` and `sanctuary-3d` stay within 2 to 3 LSBs (`mean <= 0.0009`) from floating-point rounding between GPU vertex-matrix multiplication and CPU pre-multiplication.
- `fps-3d` differs on 3 pixels (`0.0013%`) at coplanar depth-equal tie-breakers after front-to-back opaque ordering.
- `third-person-3d` and `large-3d-4096` differ on `0.06%` to `0.07%` of pixels (`mean <= 0.0042`) strictly along geometric silhouette and shadow-bias grazing edges where GPU instance matrix multiplication lands on opposite sides of a pixel center or depth tie.

## Continuous memory soak results

Measured with `scripts/perf-gate.py soak` against the compiled release `scene_soak` binary:

| Run | Mode | Ticks (warmup) | Transitions | Collisions | Pool reused | Sim ticks/s | RSS growth (KiB) | RSS slope (KiB/10k) | Rust live growth (KiB) | Status |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Baseline 10k | 2d | 10,000 (2,000) | 20 | 1,863 | 2,440 | 97,834 | +392.0 | +466.47 | +109.39 | PASS |
| Baseline 10k | 3d | 10,000 (2,000) | 20 | 1,744 | 2,440 | 88,360 | +1,940.0 | +2,367.25 | +109.50 | PASS |
| Candidate 10k | 2d | 10,000 (2,000) | 20 | 1,863 | 2,440 | 90,558 | +356.0 | +461.37 | +109.39 | PASS |
| Candidate 10k | 3d | 10,000 (2,000) | 20 | 1,744 | 2,440 | 96,340 | +1,488.0 | +2,200.00 | +109.50 | PASS |
| Candidate 100k | 2d | 100,000 (10,000) | 200 | 18,693 | 24,400 | 108,721 | +1,440.0 | +181.39 | +375.24 | PASS |
| Candidate 100k | 3d | 100,000 (10,000) | 200 | 17,316 | 24,400 | 94,610 | +10,648.0 | +1,455.42 | +375.24 | PASS |

The `+375.24 KiB` Rust live growth at 100,000 ticks reflects the bounded simulation history ring buffers (`MAX_LOG_HISTORY = 2048`, `MAX_AUDIO_EVENT_HISTORY = 4096`) filling up to their fixed caps and remaining identical between baseline and candidate at 10,000 ticks.

## Regression tests

The following unit and integration tests cover the v0.26.0 optimization paths alongside the existing test suites:

- `kardyn-render`:
  - `occlusion::tests::bounded_top_k_matches_full_face_scan_on_mixed_boxes`
  - `tests::rigid_hierarchy_instancing_matches_cpu_evaluate_pose`
  - `tests::instanced_primitives_preserve_outward_winding_and_cache_shadows`
  - `tests::ssao_depth_to_view_z_matches_full_inv_proj`
  - `tests::scene_build_scratch_recycles_and_caps_capacity`
- `kardyn-runtime`:
  - `tests::bone_hierarchy_cache_reuses_within_epoch_and_invalidates_on_animation_changes`
- `kardyn-script`:
  - `tests::direct_native_bindings_match_contract_and_empty_hooks_short_circuit`

All tests in `kardyn-render` (137 passed), `kardyn-script` and `kardyn-runtime` (230 passed), `kardyn-cli --test bench` (9 passed, including full deterministic replay checks across all example workloads), `scripts/test-perf-gate.py` (10 passed), and `cargo clippy --locked --tests -- -D warnings` pass cleanly.

## Remaining limitations

- **Per-frame `WorldSnapshot` allocation at high entity counts**: On `large-2d-4096` and `large-3d-4096`, `Simulation::render_snapshot()` still clones `4,096` `EntitySnapshot` records (~2.0 MB/tick, ~0.21 to 0.24 ms/frame) because `WorldSnapshot` owns cloned `Vec<EntitySnapshot>` and `String` names as part of the public renderer boundary. Eliminating that cost requires an additive borrowed or double-buffered render-state interface in a future sprint.
- **Native physics step dominates pure 4,096-entity sim**: On `large-2d-4096` (1.28 ms) and `large-3d-4096` (4.09 ms), over 98% of pure simulation time is inside Box2D and Jolt physics stepping (`physics_ms`).
- **Uncompressed RGBA8 glTF textures lack generated mipmaps**: `fps-3d` binds 41.2 MB of uncompressed RGBA8 textures (`mip_level_count: 1`). Generating mipmaps on RGBA8 textures would reduce minification cache misses at 640x360, but changes distant texture filtering and was intentionally deferred to keep strict visual parity with v0.25.0. Pre-authored mipmapped BC7/KTX2 textures remain the recommended path for large scenes.
- **Shadow cache invalidation when skinned meshes move**: In `sanctuary-3d`, the animated skinned `robot_arm.gltf` sets `rigid_only = false`, causing all 3 shadow layers (`shadow_near`, `shadow_far`, `shadow_spot`) to re-render each frame even for static architecture. Separating static-background and dynamic-caster shadow layers is a future optimization candidate.
- **Offscreen readback vs interactive swapchain timing**: `kardyn bench --render` maps and reads back every RGBA frame (`cpu_readback_wait_ms` includes synchronous GPU wait and host copy). Real windowed presentation overlaps CPU preparation and GPU execution across swapchain frames.
- **Single-GPU evidence**: All hardware Vulkan GPU timestamp numbers come from one AMD RADV integrated GPU on Linux. Relative gains on discrete GPUs, Metal, DirectX 12, and mobile tile-based GPUs can differ and should be verified on target hardware.
- **3D soak RSS retention**: During extended 100k-tick 3D soaks (200 full Jolt world + QuickJS VM recreations), Linux `VmRSS` grows more than tracked Rust heap (`+10,648 KiB` vs `+375.24 KiB`) due to native C/C++ allocator arena retention across repeated Jolt and QuickJS lifecycles.
