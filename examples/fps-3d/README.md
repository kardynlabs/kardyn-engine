# East Dock 07

Clear five armored wardens in 45 seconds. A visor hit disables a warden in one shot. Chest and leg hits do less damage. An exposed player takes fire every two seconds. Use the containers and barricades to break line of sight while reloading.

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

## Using the engine features

- Set `pointer_lock = true` under `[camera]` for native click capture. The input log records `lookX` and `lookY` as relative angles each tick. Positive values turn right and down in this example. The first click is consumed. Focus loss clears held inputs and releases capture.
- Use a kinematic capsule with `render.hidden = true`. Pass the requested cylinder half height as `capsuleHalfHeight` to `moveCharacter`. Read the actual height from the result because an overhead sweep can block standing.
- Supply the shooter's name as the eighth argument to `world.raycast` to exclude its 3D body. The result has a world-space point and normal, metric distance in this scene, and the hit entity name. Wardens use one rigid body each, with damage bands based on impact height. Drums and crates use box colliders.
- Set `camera_space = true` on the weapon's render component. Its transform uses camera coordinates, with forward along negative Z. Foreground draws use an independent depth interval and never cast shadows into the world. The camera near plane still applies. Use `cameraSpace: true` on particle bursts for matching muzzle effects.
- The seven GLBs were built in Blender 5.2 LTS. They contain albedo, tangent-space normal and packed occlusion, roughness and metallic textures. The lamps, visor and sight also use emissive textures. The sky panorama and six sound effects are local assets.

## Frame times

Release build on a Ryzen 9 9950X with integrated Radeon graphics, 1280×720, 20 warm-up ticks followed by 120 timed frames. Each frame includes one simulation step, snapshot, rendering, synchronization and a full RGBA readback. Each column shows the median of three runs. The render column includes readback. The shadows-off column gives total frame time in a second run with shadows disabled. These are CPU wall times and include driver overhead.

| Scene and build | Mean ms | p95 ms | FPS | Render ms | Script ms | Physics ms | Shadows off ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Sentinel, a9658ea | 5.820 | 7.015 | 171.84 | 5.766 | 0.044 | 0.006 | 4.972 |
| Sentinel, updated | 5.100 | 6.256 | 196.09 | 5.049 | 0.041 | 0.006 | 4.373 |
| East Dock, intermediate 4× | 21.078 | 21.819 | 47.44 | 20.877 | 0.144 | 0.034 | 17.996 |
| East Dock, updated 4× | 18.034 | 19.159 | 55.45 | 17.845 | 0.132 | 0.034 | 15.341 |
| East Dock, updated 1× | 14.248 | 15.587 | 70.18 | 14.087 | 0.112 | 0.029 | 11.597 |

Sentinel runs on the original revision and the updated engine. East Dock requires the new camera, character and raycast APIs, so its first measurement uses a development build with those features and the same final assets, script and replay. That build already had mipmaps, opaque backface culling and the revised PCF filter. It predates independent camera and shadow culling per mesh section, rigid shadow reuse, foreground-first drawing, quarter-resolution bloom and SSAO, and camera-relative particle bursts. The GPU workload varies over the replay. Video export advances at fixed ticks independently of real-time throughput.

The default samples each pixel four times for smoother edges. Set `KARDYN_MSAA=1` to skip multisample attachments and resolves. Both paths keep the same output resolution, PBR lighting, shadows and post-processing.

```sh
cargo run --release -p kardyn-cli --example frame_time -- examples/sentinel-3d/scene.toml
cargo run --release -p kardyn-cli --example frame_time -- examples/fps-3d/scene.toml examples/fps-3d/replay.json
KARDYN_MSAA=1 target/release/examples/frame_time examples/fps-3d/scene.toml examples/fps-3d/replay.json
```
