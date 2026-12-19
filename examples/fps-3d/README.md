# East Dock 07

Clear five armored wardens in 45 seconds. A direct visor hit disables a warden in one shot. Chest and leg hits do less damage. An exposed player takes fire every two seconds. Use the containers and barricades to break line of sight while reloading.

From the repository root, start the desktop build with

```sh
cargo build --release --locked -p kardyn-cli
KARDYN_MSAA=1 target/release/kardyn run examples/fps-3d/scene.toml --window --width 1280 --height 720
```

Click once to capture the pointer. The timer starts on movement, look, aim or fire. Click again after switching back from another window.

| Input | Action |
| --- | --- |
| Mouse | Look |
| WASD, left Shift | Move, sprint |
| C or left Ctrl, Space | Crouch, jump |
| Left mouse or F | Fire, hold for automatic fire |
| Right mouse | Aim through the reflex sight |
| R | Change magazine |
| F8, Esc | Restart, exit |

The [13-second recording](../../showcase/fps-3d-showcase.mp4) uses the default 4× MSAA. The replay scores 1,175 points in 11 shots, moves crates and drums, and checks both standing and crouching. To verify it and reproduce the recording, run

```sh
target/release/kardyn test examples/fps-3d/scene.toml --headless --replay examples/fps-3d/replay.json
tsc --noEmit --strict examples/fps-3d/script.ts
target/release/kardyn video examples/fps-3d/scene.toml --replay examples/fps-3d/replay.json --ticks 780 --width 1280 --height 720 --fps 60 --crf 16 --out showcase/fps-3d-showcase.mp4
```

## Shooting through cover

Native shots use `world.fireRound`. The game gives each shot 100 energy units. Rust measures the distance inside each solid, subtracts the resistance per scene unit and transfers the lost momentum to Jolt at the entry point. The script handles the effects and score. A crate costs 65 units per unit of wood, a drum costs 130 and concrete costs 400. Untagged surfaces stop the shot. The standalone web player keeps its first-hit behavior.

Run both tests from the repository root.

```sh
kardyn test --headless examples/fps-3d/scene.toml --ticks 150 --replay examples/fps-3d/replay-crate.json
kardyn test --headless examples/fps-3d/scene.toml --ticks 150 --replay examples/fps-3d/replay-bunker.json
```

The first shot passes through `case0`, moves the crate and deals about 0.235 damage to `unit1` instead of the usual 1. The second lines up with `unit2` but stops at `bunker3`. Only a through shot produces exit particles.

For inspection without applying an impulse, call `world.raycastAll` with the same arguments as `world.raycast`. It returns native 3D solids in entry order and skips sensors. Each hit has an optional `exit` with its own point, normal and distance from the ray origin. A range ending inside cover, a plane or an open triangle surface has no known exit. A ray beginning inside a convex body has entry distance zero and no unique entry normal.

## Using the engine features

- Set `pointer_lock = true` under `[camera]` for native click capture. The input log records `lookX` and `lookY` as relative angles each tick. Positive values turn right and down in this example. The first click is consumed. Focus loss clears held inputs and releases capture.
- Use a kinematic capsule with `render.hidden = true`. Pass the requested cylinder half height as `capsuleHalfHeight` to `moveCharacter`. Read the actual height from the result because an overhead sweep can block standing.
- Supply the shooter's name as the eighth argument to `world.raycast` to exclude its 3D body. The result has a world-space point and normal, metric distance in this scene, and the hit entity name. Wardens use damage bands based on impact height. On elimination the intact collider is removed. Six independent Jolt bodies take its place, with extra lift and spin on the helmet for a visor hit. The arms and legs break free without joint constraints. Crates and drums use box colliders. Off-center impacts transfer angular momentum.
- Pass `meshSource` to `spawnEntity` to reuse the mesh and visual size of a named 3D scene entity. Hidden rigid meshes warm the geometry and embedded maps on first render. Physics dimensions come from the spawn request. The replay checks that all 30 pieces are present.
- In `spawnParticles`, `tailOffset` adds a fixed ribbon from the offset to the particle. The tracer uses the muzzle position minus the hit position. Use `streakSeconds` for a ribbon that follows the velocity of each spark. Both fields work in camera space too.
- Set `camera_space = true` on the weapon's render component. Its transform uses camera coordinates, with forward along negative Z. Foreground draws use an independent depth interval and never cast shadows into the world. The camera near plane still applies. Use `cameraSpace: true` on particle bursts for matching muzzle effects.
- The twelve GLBs were built in Blender 5.2 LTS. They contain albedo, tangent-space normal and packed occlusion, roughness and metallic textures. The lamps, visor and sight also use emissive textures with `KHR_materials_emissive_strength`. The bolt travels separately from the carbine during firing and reload. The sky panorama and six sound effects are local assets.

## 720p frame times

Release build on a Ryzen 9 9950X with integrated Radeon graphics, 1280×720, 20 warm-up ticks followed by 120 timed frames. Each frame includes one simulation step, snapshot, rendering, synchronization and a full RGBA readback. Each column shows the median of three runs. The render column includes readback. The shadows-off column gives total frame time in a second run with shadows disabled. These are CPU wall times and include driver overhead.

| Scene and build | Mean ms | p95 ms | FPS | Render ms | Script ms | Physics ms | Shadows off ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Sentinel, a9658ea | 5.820 | 7.015 | 171.84 | 5.766 | 0.044 | 0.006 | 4.972 |
| Sentinel, first FPS build | 5.100 | 6.256 | 196.09 | 5.049 | 0.041 | 0.006 | 4.373 |
| East Dock, intermediate 4× | 21.078 | 21.819 | 47.44 | 20.877 | 0.144 | 0.034 | 17.996 |
| East Dock, first FPS build 4× | 18.034 | 19.159 | 55.45 | 17.845 | 0.132 | 0.034 | 15.341 |
| East Dock, first FPS build 1× | 14.248 | 15.587 | 70.18 | 14.087 | 0.112 | 0.029 | 11.597 |

The first FPS build is `58c6d17`. Sentinel also runs on the original revision. East Dock requires the new camera, character and raycast APIs, so the intermediate baseline used a development build with those features and the same original assets, script and replay. It predates independent camera and shadow culling, rigid shadow reuse, foreground-first drawing, quarter-resolution bloom and SSAO, and camera-relative particle bursts.

### Breakaway physics and lighting update

These runs repeat the comparison on the same machine. Each round alternated the original build, the new engine with the original scene, and the new engine with the upgraded scene. All use the same input log and timing window (ticks 21 through 140). This window includes the first elimination.

| Engine and scene | Mean ms | p95 ms | FPS | Render ms | Script ms | Physics ms | Shadows off ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Original engine and scene 4× | 17.810 | 19.019 | 56.15 | 17.623 | 0.130 | 0.033 | 15.038 |
| New engine, original scene 4× | 12.919 | 14.194 | 77.40 | 12.785 | 0.094 | 0.024 | 10.982 |
| New engine and scene 4× | 11.078 | 12.765 | 90.27 | 10.943 | 0.089 | 0.030 | 9.273 |
| Original engine and scene 1× | 14.171 | 15.415 | 70.57 | 14.003 | 0.117 | 0.031 | 11.717 |
| New engine, original scene 1× | 9.742 | 10.839 | 102.65 | 9.651 | 0.064 | 0.017 | 7.908 |
| New engine and scene 1× | 8.188 | 8.919 | 122.13 | 8.108 | 0.051 | 0.018 | 6.840 |

Opaque two-sided surfaces now use early depth testing without blending. Rigid shadow draws share positions across UV and normal seams. Cached sections use 16-bit indices when the index range fits, and consecutive draws reuse the bound pipeline. The new closed Blender meshes also enable backface culling. Startup includes the hidden breakaway parts to avoid decoding four GLBs on the first kill.

A separate run covering ticks 21 through 780, including all five eliminations, averaged 11.118 ms (89.94 fps, p95 12.411 ms) at 4× and 8.341 ms (119.88 fps, p95 8.937 ms) at 1×. Set `KARDYN_BENCH_FRAMES=760` to time this longer window. Video export advances at fixed ticks independently of real-time throughput.

The default samples each pixel four times for smoother edges. Set `KARDYN_MSAA=1` to skip multisample attachments and resolves. Both paths keep the same output resolution, PBR lighting, shadows and post-processing.

```sh
cargo run --release -p kardyn-cli --example frame_time -- examples/sentinel-3d/scene.toml
cargo run --release -p kardyn-cli --example frame_time -- examples/fps-3d/scene.toml examples/fps-3d/replay.json
KARDYN_MSAA=1 target/release/examples/frame_time examples/fps-3d/scene.toml examples/fps-3d/replay.json
```
