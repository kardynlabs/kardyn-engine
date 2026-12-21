# Benchmark a replay

Use the native release binary. Run from the repository root or an unpacked native archive. Keep the game files, replay, build settings and machine fixed when comparing two runs.

```sh
kardyn bench examples/relay-3d/scene.toml --seed 730 \
  --replay examples/relay-3d/replay.json --warmup 1 --samples 7 > relay.json

KARDYN_MSAA=1 kardyn bench examples/fps-3d/scene.toml \
  --replay examples/fps-3d/replay.json --warmup 1 --samples 3 \
  --render --width 640 --height 360 > east-dock.json
```

Each invocation writes one [version 1 JSON report](bench.schema.json) to stdout. Errors go to stderr and return a nonzero exit status. Use a new file when redirecting output. Shell redirection truncates an existing file even if validation fails.

See [large-scene checks](stress-scenes.md) for a repeatable 2D and 3D workload with adjustable entity counts.

### Comparing graphics settings

Check `render.quality` and `render.msaa_samples` in each report. Two captures can have the same output size while shading different numbers of pixels. The preset is the starting point. The scale, internal dimensions and sample count reflect the resolved settings. See [desktop quality](../quality.md) for precedence.

`render.shader_cache` reports pipeline counts, cache status and byte counts for this renderer. Its initialization time covers the [shader cache session](../shader-cache.md) outside the measured frames. A pipeline created with caching enabled does not guarantee a cache hit. See [profiling](../profiling.md) for GPU timing and memory coverage.

## What runs

1. The scene supplies the fixed timestep, seed and default tick count. Use `--seed` to check the seed and `--ticks` to override the duration of each run. Omit `--replay` for empty input. The runtime validates replay scene, seed and timestep.
2. Two untimed simulations compare snapshots at initialization and after every tick using the same bit-level checks as `kardyn test`. All runs use test mode, so gameplay assertions are active and save slots stay in memory. Scripts that branch on `isTest` can behave differently in a window.
3. Each warm-up and measured run starts a fresh simulation at tick zero. Runs never skip the beginning of the replay. Defaults are one warm-up and five samples. Set `--warmup 0` to skip explicit warm-ups. Preflight still runs. Up to 1,000 of each are supported.
4. Only stepping is timed. Initialization, verification, final snapshot comparison and JSON output are excluded. Each run must match the reference final snapshot and collision count. The command stops on divergence or a script failure.
5. With `--render`, one renderer and readback buffer persist across runs. Every tick produces a frame. Dimensions default to 640 by 360, with a maximum of 4096 per side and one million measured frames per report. Without rendering the command requires no graphics adapter.

## Reading a report

- `samples` contains one profile per measured run. `total_ms` includes input sampling, script callbacks, simulation work and optional rendering. `script_ms` measures fixed updates, collision callbacks and post-step callbacks. `physics_ms` uses the runtime's physics phase. Other runtime work also contributes to the total. `ticks_per_sec` divides ticks by wall time in seconds.
- `summary` gives minimum, median (p50), p95, p99 and maximum across the runs for each metric. Percentiles use nearest rank, selecting the observed value at one-based position `ceil(p × count / 100)`. For small sample counts p95 or p99 can equal the maximum.
- `render` is null for simulation only. Otherwise `render.frame_ms` pools all measured frames. The clock starts before snapshot creation and stops after synchronous RGBA readback. It includes CPU work, GPU submission and waiting for the result. It excludes the simulation step, image encoding, presentation and vsync. Use these measurements for offscreen comparisons only.
- `engine_source_sha256` identifies the engine source inputs. Replay and final snapshot hashes cover their serialized runtime representations. A replay hash of null means no replay. Hashes help check identical workloads within a build. Keep a separate record of scene files and assets. Verification compares simulation state. Use `capture --compare` for pixel differences.

## Example regression checks

Run `cargo test --locked -p kardyn-cli --test bench all_examples_replay`. The test discovers each example, uses its bundled replay when present and checks initialization and each tick on every desktop CI host. It also checks the tick count and input digest against [the recorded workloads](example-states.json). Linux x86-64 debug builds check the final state digest against the reference build at `62ef46a` with one updated workload and one addition. [Beacon 03](../../examples/third-person-3d/README.md) exercises the third-person controller and orbit camera for 240 ticks. Its v0.12.0 snapshot also includes the initial equipment, ability definitions and revised camera and animation state. Its separate [combat replay](../../examples/third-person-3d/combat.json) checks hit timing in the runtime tests. Citadel carries the glowing relic into the sanctum in v0.13.0. The final snapshot includes the relic, its persistence flag and the pickup component with the original owner and tick. Other platforms can produce different floating-point results.

For an intentional change, run `kardyn bench` with the example's default tick count, `--samples 1 --warmup 0` and the replay when present. Inspect the gameplay change and update only the affected reference entries with the Linux debug build. Include the reason for the new values in the change description.

## Reference measurements

One Linux x86-64 machine, Ryzen 9 9950X, Rust 1.100.0 release build, integrated Radeon graphics via Vulkan (RADV RAPHAEL_MENDOCINO). The four reports below used each example's bundled `replay.json`, default ticks, one full warm-up and `KARDYN_MSAA=1`. Each command ran separately. Both modes produced the same final snapshot hash for each scene.

Simulation only, medians of seven complete runs. Times are milliseconds per run.

| Replay | Seed | Ticks | Total | Script | Physics | Ticks/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Relay 07](relay-3d-sim.json) | 730 | 600 | 17.30 | 7.44 | 9.80 | 34,688 |
| [East Dock 07](fps-3d-sim.json) | 701 | 780 | 22.95 | 15.10 | 7.70 | 33,981 |

Offscreen rendering at 640 by 360, three measured runs. Times are milliseconds per frame including readback.

| Replay | Frames | p50 | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| [Relay 07](relay-3d-render.json) | 1,800 | 1.83 | 1.97 | 2.24 |
| [East Dock 07](fps-3d-render.json) | 2,340 | 3.88 | 4.16 | 4.75 |

These are starting measurements. They establish no speedup over previous versions. For a regression investigation, repeat both builds on the same machine and compare the raw samples before choosing a threshold.
