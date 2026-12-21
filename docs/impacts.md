# Contact reactions and physics diagnostics

Run the native [impact lab](../examples/third-person-3d/impact.toml) with the bundled CLI. The first command compares two simulations on every tick. The others show the contact from the same run in JSON and a PNG.

```sh
./kardyn test --headless examples/third-person-3d/impact.toml
./kardyn inspect examples/third-person-3d/impact.toml --ticks 20 --physics-debug
./kardyn capture examples/third-person-3d/impact.toml --ticks 20 --physics-debug --out contact.png
```

The ball hits the courier on tick 20. The courier switches from a [masked guard pose](animation-mixing.md) to a flinch, keeps both [ground probes](ik.md) and plays a particle flash at the [clip cue](animation-motion.md). The lab checks that the clip triggers once and the actor returns to idle.

## Reacting to a hit

```ts
import type { WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  w.impacts.watch("pilot", { minSpeed: 4, recoveryTicks: 24, parameter: "hit" });
}
export function onAfterFixedUpdate(w: WorldApi) {
  const hit = w.impacts.get("pilot");
  if (hit?.tick === w.tick) {
    w.events.emit("bump", { source: hit.other, speed: hit.speed });
  }
}
```

Native Box2D and Jolt scenes support solid bodies. Set a positive minimum speed in world units per second and 1 to 65535 recovery ticks. Omit the optional parameter for actors without an animation machine. If specified, the parameter must be a dedicated boolean on the actor's current machine. The engine sets it before transition selection and clears it on recovery or `stop`. Watch registration replaces the previous response only if the new settings are valid.

The engine records relative linear speed along the incoming contact normal immediately before the physics step. Angular velocity, acceleration during that step and the solver's impulse are excluded. Sensors, separating bodies and contacts below threshold do not trigger. The strongest contact wins within a tick, with ties broken by the other body's name. A later qualifying contact restarts recovery.

`get` returns a detached record with the contact tick, other body name, closing speed, world-space point, unit normal pointing into the actor and remaining ticks including the current step. Outside the response it returns `null`. Pausing gameplay freezes recovery. Reactions are scene-local. Despawning a body removes its watch. Rust hosts can call `Simulation::watch_impacts`, `impact` and `stop_impacts`. The standalone browser player returns `false` or `null`.

## Checking continuous collision detection

For fast dynamic bodies set `ccd = true` in the body descriptor. In a headless check, pick a velocity that puts the body completely past a thin obstacle in one discrete step. Verify its position on every tick and allow for contact delivery on the next tick in Box2D. The regression suite covers solid boxes at 30, 60 and 120 Hz in both modes. Sensors and teleports do not provide this guarantee.

Use F2 in a native window or add `--physics-debug` to an inspection or capture. Static wireframes are cyan, dynamic green, kinematic yellow and sensors pink. Joint links are orange. Blue lines project current linear velocity over one fixed step, ignoring forces and obstacles. Red arrows show new non-sensor contact normals from body A toward body B. When inspecting JSON, the extra geometry appears in `debug_lines`. The flag leaves the simulation and script debug geometry untouched.
