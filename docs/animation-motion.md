# Root motion, events and sync markers

Native games can use the base glTF clip to drive an actor's movement and trigger gameplay feedback at specific points in the animation. These tracks advance on fixed simulation ticks, including in headless tests and replays.

## Bind a track

This example assumes a 3D actor named `hero` with a one-second `stride` clip, a half-second `sprint` clip and a uniquely named glTF scene root called `Root`. The actor needs an animation descriptor or an active clip set through `setAnimation`.

```ts
import type { WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  w.assert(w.setAnimationMotion("hero", {
    root: { node: "Root" },
    clips: {
      stride: {
        markers: [{ name: "left", time: 0 }, { name: "right", time: 0.5 }],
        events: [{ name: "step", time: 0.5 }, { name: "step", time: 1 }],
      },
      sprint: {
        markers: [{ name: "left", time: 0.125 }, { name: "right", time: 0.375 }],
        events: [{ name: "step", time: 0.125 }, { name: "step", time: 0.375 }],
      },
    },
  }), "Check the hero mesh and animation tracks");
}

export function onAfterFixedUpdate(w: WorldApi) {
  const delta = w.rootMotion("hero");
  for (const event of w.animationEvents("hero")) {
    if (event.name === "step" && delta) {
      w.log(event.clip + " footfall at " + event.time + "s");
    }
  }
}
```

Omit `root` to install events or markers without moving the actor. Omit `clips` to extract movement alone. Passing `null` disables all three features. A failed configuration returns `false` and leaves the previous tracks intact. Configure once during initialization and rebind after replacing the mesh. Changing clips or machine states preserves the tracks.

Embedded Rust hosts can call `Simulation::set_animation_motion` with a `kardyn_core::animation_motion::MotionSpec`, then read `Simulation::animation_events` and `Simulation::root_motion` after stepping.

## Movement

The runtime samples the glTF translation channel at the start and end of each playback step. For looping clips it adds the start-to-end displacement of every completed cycle. One-shot clips stop moving at the last sample. A clip switch, clock reset or synchronized transition starts a new interval, avoiding a jump across unrelated poses.

Extraction uses local X and Z. Set `vertical: true` to include local Y. The renderer holds those channels at the root's rest translation after mixing and crossfading, before solving IK. Rotation stays in the pose. The base clip drives gameplay while blend trees, masked layers and fading poses affect appearance.

Use an unparented 3D actor without a body, or a kinematic actor with a solid, sweepable collider. The runtime scales the displacement by the entity scale and mesh size, rotates it into world space and moves the actor. Kinematic bodies use the native character sweep to stop or slide at walls. Movement runs after the physics step, so contacts created by that movement are evaluated on the next physics step. Avoid also applying controller translation on the same axes.

`rootMotion(name)` returns the world-space displacement applied by this feature during the latest step, including collision limits. A stationary actor returns `[0, 0, 0]`. Disabled extraction and unknown entities return `null`.

## Event timing

Events use seconds in the interval `(0, clip duration]`. An event at the duration fires at the loop boundary. The runtime reports each crossing in chronological order, including multiple loops in one tick. Ties preserve declaration order. Paused playback clears the output on the next step. Read `animationEvents(name)` in `onAfterFixedUpdate` for same-tick feedback. Reading again returns another copy of the same events.

Each event contains `clip`, `name` and `time`. The track accepts up to 64 named clips and 256 total events and markers per actor. Each tick reports at most the first 256 crossed events. Names must be nonblank, free of control characters and at most 128 UTF-8 bytes.

## Marker synchronization

Set `sync_phase = true` on a [machine transition](animation.md) between looping clips. Markers use seconds in `[0, clip duration)`. Each clip needs distinct marker names and times. The runtime locates the two markers surrounding the outgoing time and preserves the fraction between the same consecutive markers in the incoming clip. This also works across the last-to-first marker interval.

In the example, switching at 0.25 seconds in `stride` starts `sprint` at 0.25 seconds, halfway between its two markers. Playback then advances by the current step. Earlier events in the incoming clip are skipped. If either clip has fewer than two markers or the surrounding pair does not match, the transition uses the normalized clip phase.

The standalone browser player returns `false` for configuration, `[]` for events and `null` for root motion.
