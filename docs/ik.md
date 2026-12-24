# Two-bone inverse kinematics

Use `world.setIK(name, chains)` in a native 3D scene to aim a hand at a point or place a foot on terrain. The solver rotates a pair of bones after sampling clips, blending and extracting root motion. CPU vertices, GPU joint matrices and entities attached with `parent_bone` use the same result.

## Reach and stand on a slope

The courier mesh in `examples/third-person-3d` has named chains for both arms and legs. This example aims the right fist and places one boot. The names refer to glTF nodes, so another character can use its own rig.

```ts
import type { WorldApi } from "../sdk/kardyn";

export function onInit(world: WorldApi) {
  const applied = world.setIK("courier", [
    {
      root: "shoulderR", mid: "elbowR", tip: "fistR",
      target: [0.3, 0.18, -0.35],
      pole: [0.65, -0.1, 0],
    },
    {
      root: "hipR", mid: "kneeR", tip: "ankleR",
      pole: [0.12, -0.3, -1],
      ground: { above: 0.35, below: 0.4, offset: 0.09, layers: 1 },
    },
  ]);
  world.assert(applied, "Invalid courier IK setup");
}
```

- Each chain requires three uniquely named nodes in direct parent, child and grandchild order. Both bones need nonzero length. Each node name can appear in only one chain. Supply at most eight chains per actor.
- `target` and `pole` are points in mesh coordinates before entity placement and scale. The tip aims for the target and the middle joint bends toward the pole. Unreachable targets stop at the limb's minimum or maximum reach. When the pole lies on the target axis, the solver uses the current bend or a stable perpendicular direction.
- Supply either `target` or `ground`. The optional `weight` ranges from 0 to 1 and defaults to 1. Use a lower weight during a transition, or zero while the foot swings through the air. The game chooses when to plant each foot.
- Each successful call replaces the entire list. Call again from `onFixedUpdate` to animate a target. Pass `[]` to remove all chains. Invalid input returns `false` and preserves the current list. New playback state on an unanimated mesh starts paused at time zero.

## Foot placement

Each unpaused simulation step samples the animated tip before applying IK. A vertical ray starts `above` world units over that point and ends `below` world units beneath it. Jolt supplies the nearest upward-facing solid on a selected layer, excluding the rig's own body and sensors. The `layers` bitmask defaults to all layers.

The target is the hit point plus `offset` along the surface normal. Set the offset to the distance from ankle pivot to sole in world units. The default is zero. The ray distances and offset each accept 0 to 1000 world units, with a positive total ray length. The ankle's local +Y axis aligns to the surface normal by default. Set `align: false` to preserve its animated orientation.

The snapshot records the target and normal in mesh coordinates under `animation.ik[i].contact`. A missed ray clears that contact and restores the animated pose. The first contact arrives on the next simulation step. Rendering never reruns a query. The solver affects the skeleton and sockets only. It does not move the character body or adjust the hips to extend reach.

Native Rust hosts can call `Simulation::set_ik` with `kardyn_core::ik::Chain` values. Browser IK requires a loaded rig. The 2D runtime returns `false` for this API.
