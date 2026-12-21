# Caldera

This native rendering test shares Sanctuary's twilight panorama. The ball moves across a box-projected environment. Eight vents send particles upward through a light crosswind. The terrain and raycasts use one 41 by 41 height grid.

```sh
./kardyn run examples/sanctuary-3d/caldera.toml --window
./kardyn capture examples/sanctuary-3d/caldera.toml --ticks 60 --width 960 --height 540 --out caldera.png
./kardyn test --headless examples/sanctuary-3d/caldera.toml
```

## What to inspect

- The ridge changes from slate to pale rock at higher elevations. Steep faces darken across the [slope bands](../../docs/terrain.md). Use F2 to view the collision overlay. Inspect the initial downward raycast in [caldera.ts](caldera.ts).
- The sphere and pool sample the same [environment](../../docs/environment.md). Change `environment_yaw_deg` to turn the panorama, or reduce `ibl_specular` to mute the reflection. The probe is a projection of that image. The lights and sparks are not captured in the reflection.
- The [emitter profile](../../docs/particles.md) widens the sparks during the first part of their lives and fades them out. Reverse the X component of the wind to make the sparks drift the other way.
- To test the [quality settings](../../docs/quality.md), capture the same tick with different presets. Keep the camera and output size the same.

Run `./kardyn package examples/sanctuary-3d/caldera.toml --out caldera-build` to create a project with the scene, script and panorama. The integration test compares the full simulation state at tick 60 before and after packaging and runs the packaged scene twice.
