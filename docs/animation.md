# Animation state machines

Use a state machine when gameplay decides which clip should play. The native runtime evaluates rules once per fixed tick. Both skeletal and node animation use the same glTF clip sampler. The [browser player](browser.md) also evaluates clip transitions for loaded rigs.

## Try the courier

[Beacon 03](../examples/third-person-3d/README.md) uses six clips on an articulated courier. [Signal Duel](../examples/third-person-3d/README.md#signal-duel) uses the same rig with two more clips for hit reactions and knockdowns. Walk, hold Shift to run, press Space to jump and press Q on the ground to roll. The capsule still handles movement and collisions during the roll. Press J to play the strike. The [melee window](combat.md#time-an-attack) opens eight ticks into the clip.

This smaller example uses the same asset. Save it beside the course's `assets` directory.

```toml
[scene]
name = "animator"
mode = "3d"

[[scripts]]
path = "motion.ts"

[[entities]]
name = "courier"
render = { primitive = "mesh", mesh = "assets/courier.glb", color = [1, 1, 1, 1] }

[entities.animation.machine]
initial = "rest"
parameters = { moving = false, roll = false }
blend_duration = 0.10
transitions = [
    { from = "rolling", to = "rest", on_finish = true },
    { from = "rolling", to = "rolling" },
    { to = "rolling", when = { roll = true }, blend_duration = 0.03 },
    { to = "stride", when = { moving = true } },
    { to = "rest" },
]

[entities.animation.machine.states]
rest = { clip = "idle" }
stride = { clip = "walk", speed = 1.1 }
rolling = { clip = "dodge", looping = false }
```

Save the script as `motion.ts`. Hold W to walk in place. Tap Q to play the roll once.

```ts
import type { WorldApi } from "../../sdk/kardyn";

export function onFixedUpdate(w: WorldApi) {
  w.setAnimationParameter("courier", "moving", w.input.isKeyDown("KeyW"));
  w.setAnimationParameter("courier", "roll", w.input.wasKeyPressed("KeyQ"));
}
```

## How transitions work

- The first matching transition wins. Omitting `from` allows any source. Omitting `when` makes the rule unconditional once its other requirements pass. A rule targeting the current state holds the current clip and blocks lower rules without restarting playback.
- Every condition in `when` must match. Flags use `true` or `false`. Numeric inputs accept an inclusive `min`, an exclusive `max` or both. For example, `when = { speed = { min = 0.1, max = 4.5 }, grounded = true }` selects walking on the ground.
- Set `on_finish = true` with a non-looping `from` state to wait for that clip's end. The first two rules above let the roll finish before movement can interrupt it. A non-looping clip without a matching exit holds its last pose.
- Each state names a unique clip in the mesh. Looping defaults to true and speed defaults to 1. A speed of 2 plays twice as fast. By default a transition starts its destination at time zero and advances it on that tick.
- Set `sync_phase = true` on a transition between looping clips to keep the same fraction of a cycle before advancing. This keeps matching footfalls aligned when switching between walk and run clips of different lengths. One-shot clips still start at zero.
- Blend durations use seconds. A transition can override the machine default, which is zero. Interrupted blends start from the visible outgoing pose. The runtime retains up to six outgoing poses to bound memory and recursion during rapid changes.

## Timing across rigs

Each machine resolves clip lengths on its own mesh. The courier's articulated nodes and the [robot arm's skinned joints](../examples/animated-3d/scene.toml) can use the same transition rules even when their clip names, lengths and bone names differ. A child attached through `parent_bone` follows the blended pose on that tick. Use a bone name from the parent mesh.

The runtime checks `on_finish` before advancing the clip. For a two-second clip starting at time zero and playing at normal speed, tick 120 at 60 Hz shows the final pose. Tick 121 can select the next state. The machine carries the rounding remainder between ticks to keep the clock aligned. Resetting playback time or changing states clears that remainder.

## Scripts and debugging

Call `setAnimationParameter` during `onFixedUpdate` to supply inputs before selection. Values persist until changed. For a one-tick trigger, set a flag from a pressed event every tick. Unknown names, type mismatches and non-finite numbers return `false` and leave the previous value intact.

`world.animationState("courier")` returns the initial state in `onInit` and the last completed state during `onFixedUpdate`. It returns `null` when the entity or machine is absent. Use `kardyn inspect` to see the state and its parameters under `animation.machine` alongside clip time and blend progress.

```sh
kardyn inspect examples/third-person-3d/scene.toml --ticks 103 --replay examples/third-person-3d/replay.json
```

Use `world.setAnimation("courier", { playing: false })` to freeze playback and transitions. Resume with `playing: true`. Supplying an explicit `clip` switches that entity to manual playback until the scene is reloaded. Existing scenes with no machine keep their manual controls.
