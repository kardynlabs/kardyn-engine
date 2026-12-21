# Prepare the next level and carry an actor

[Citadel](../examples/citadel-3d/script.ts) starts loading the sanctum in the background. When the hero picks up the relic, the game attaches a pickup component and marks the crystal as persistent. The [arrival script](../examples/citadel-3d/level2.ts) reads the original pickup tick and moves the same relic above the obelisk.

```sh
kardyn validate examples/citadel-3d --affected-by assets/sanctum_obelisk.glb
kardyn test --headless examples/citadel-3d/scene.toml
kardyn inspect examples/citadel-3d/scene.toml --ticks 240
```

With empty input the hero collects the relic on tick 28 and enters the portal on tick 102. The final inspection includes `persistent_entities` and `components.relic_crystal.pickup`.

## Choose an activation tick

Declare the destination in the source scene so [validation and packaging](project-validation.md) include it.

```toml
[scene]
name = "hangar"
mode = "2d"
scenes = ["orbit.toml"]

[[entities]]
name = "probe"

[[scripts]]
path = "launch.ts"
```

```ts
import type { WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  w.preloadScene("orbit.toml");
  w.assert(w.setPersistent("probe", true), "Missing probe");
  w.components.set("probe", "fuel", 40);
}

export function onFixedUpdate(w: WorldApi) {
  if (w.tick === 90) w.assert(w.loadScene("orbit.toml"), "Orbit unavailable");
}
```

- Native `preloadScene` accepts one declared relative path. Repeating the same request succeeds. A different pending path, undeclared path, missing file or failure to start the worker returns false.
- The worker resolves prefabs, parses and validates the scene and evaluates the script import graph in isolation. It never runs gameplay hooks. Keep module initialization free of side effects. Scripts run in a new VM on activation.
- `loadScene` queues the change for the end of the current tick. The last accepted request wins. A matching preload waits for any remaining work at this boundary. Physics, assets and live script initialization still take time here. A request for a different scene uses the ordinary synchronous loader.
- If preparation or initialization fails, the step reports the error and keeps the previous simulation active. The failed preload is consumed. Fix the source and request the level again. A successful transition keeps the tick counter and input replay.
- Rust hosts can call `Simulation::preload_scene`, `preload_finished` and `load_scene`. The readiness hint is for presentation. Script code chooses the transition tick independently of scheduling. Test the activated scene with a replay on the target platform.

## What travels

Use `setPersistent(name, true)` on a scene-defined root without joints. Runtime spawns, pool leases, child objects and missing names cannot be marked. Carrying a marked entity across physics modes or into a scene that already declares its name fails the transition. Call `setPersistent(name, false)` before returning to a scene that defines its own copy. Despawning clears the marker.

The destination receives the actor before `onInit`, with a new scene-local handle, its transform, velocity, health, render description and [components](components.md). Look it up by name. Unmarked children, animation playback, active attacks, temporary effects, controllers, pending events and pool state belong to the old scene. Initialize new scene behavior in the destination. The marker remains active across further transitions.

The marker has no effect on disk saves. Use [save slots](inventory.md) for progress that should survive closing the game. The standalone browser player supports declared scene changes and returns false for preloading and persistent actors.
