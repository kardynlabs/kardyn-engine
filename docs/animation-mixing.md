# Blend trees and bone masks

A one-dimensional blend tree lets a character move continuously between idle, walking and running. A layer can change just one arm while the legs keep moving. Native glTF and GLB meshes use the same local pose for CPU skinning, GPU joint matrices and bone attachments.

## Try the courier

Use the small courier scene in [Animation state machines](animation.md#try-the-courier) with this replacement `motion.ts`. The script takes manual control of the walk clip. Hold W to accelerate in place, release it to slow down and hold J to blend in the right arm of the strike. The rest of the body stays on the movement cycle.

```ts
import type { WorldApi } from "../../sdk/kardyn";

let speed = 0;
let arm = 0;

export function onInit(w: WorldApi) {
  w.setAnimation("courier", { clip: "walk", resetTime: true, looping: true });
  w.assert(w.setAnimationMix("courier", {
    tree: {
      value: 0,
      points: [
        { at: 0, clip: "idle" },
        { at: 2, clip: "walk" },
        { at: 6, clip: "run" },
      ],
    },
    layers: [{
      clip: "strike", bones: ["shoulderR"], descendants: true, weight: 0,
    }],
  }), "Check the courier clip and shoulder names");
}

export function onFixedUpdate(w: WorldApi, dt: number) {
  if (w.isPaused()) return;
  speed = Math.max(0, Math.min(6, speed + (w.input.isKeyDown("KeyW") ? 5 : -5) * dt));
  arm = Math.max(0, Math.min(1, arm + (w.input.isKeyDown("KeyJ") ? 8 : -8) * dt));
  w.setAnimationBlendValue("courier", speed);
  w.setAnimationLayerWeight("courier", 0, arm);
}
```

## Sampling and timing

The base clip controls time, looping, playback speed, state transitions, gameplay markers and root motion. A tree samples the two adjacent clips at the same fraction of their own durations. At a value of 4 in this example, walk and run each contribute half the pose. Values outside the thresholds clamp to an endpoint. A missing channel contributes the node's rest transform. Translation and scale interpolate linearly. Rotation uses spherical interpolation.

Layers apply in array order after the tree. Each overrides only the channels authored in its clip on the selected nodes. A rotation-only layer leaves translation and scale intact. `bones` names exact glTF nodes. Set `descendants: true` to include each selected subtree. Children still inherit their parent's transformed pose even when their own local transforms are outside the mask.

A layer samples at `baseTime * speed + offset` seconds. Defaults are `speed: 1`, `offset: 0` and `looping: true`. A non-looping layer clamps at both ends. Set `speed: 0` and supply an offset to hold a particular pose. Changing weight does not restart a layer. A paused base clock holds the sample time.

Changing the base clip or transitioning to another machine state clears the active mix. A crossfade retains the outgoing mixed pose until the fade completes. A script reload preserves the current mix. Full snapshots include the mix parameters. IK uses the resulting pose after crossfading and root-motion removal.

## API and validation

- `setAnimationMix(name, mix)` replaces the full configuration. Include a tree, layers or both. Pass `null` to reveal the underlying clip at its current time.
- `setAnimationBlendValue(name, value)` changes one finite value. A tree requires 2 to 16 strictly increasing finite thresholds and a base clip with positive duration.
- `setAnimationLayerWeight(name, index, weight)` changes one layer by zero-based index. Weights must be between 0 and 1 inclusive. A mix accepts up to 8 layers and 1 to 64 named mask nodes per layer. Speeds must be finite and nonnegative. Offsets must be finite.
- All clip and mask names must resolve uniquely. At least one channel of the layer clip must affect its mask. Invalid requests return false and preserve the current mix.
- Rust hosts can call `Simulation::set_animation_mix`, `set_animation_blend_value` and `set_animation_layer_weight` using the types in `kardyn_core::mixing`. The standalone browser player returns false for these controls.
