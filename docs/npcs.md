# NPC behavior

Use `configureNpc` to give a native 2D or 3D character a patrol, a leader, or a set of targets. The runtime handles sight checks, routes, steering, facing and melee timing on fixed ticks. Scripts choose factions, animations, feedback and victory conditions.

Try [Signal Duel](../examples/third-person-3d/README.md#signal-duel) for a playable example. Its [script](../examples/third-person-3d/duel.ts) sets up one sentry and reads its state to animate the fight.

## Set up a patrol

Call `configureNavigation` with a [walkable surface](architecture.md#routing-and-steering) first. Each controlled entity needs a solid collider and an unparented kinematic body. Give it health if it can take damage. These examples assume a scene with a floor, a guard, a companion and a player tagged `player`. Give the player positive health to make it a combat target.

```ts
import type { WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  w.assert(w.configureNavigation({
    kind: "grid", origin: [-6.5, -6.5], size: [13, 13], cellSize: 1,
  }), "Invalid patrol grid");

  w.assert(w.configureNpc("guard", {
    speed: 2.6, radius: 0.3,
    patrol: [[-3, 0, 0], [3, 0, 0]],
    sight: { tag: "player", range: 5, halfAngleDeg: 65 },
    memoryTicks: 45, cooldownTicks: 28, retreatHealth: 1,
    attack: {
      hitbox: { range: 1, halfAngleDeg: 45 }, damage: 1, knockback: 4,
      windupTicks: 14, activeTicks: 4, recoveryTicks: 22,
    },
  }), "Invalid guard");

  w.assert(w.configureNpc("companion", {
    speed: 3, radius: 0.25, follow: "player", followDistance: 1.5,
  }), "Invalid companion");
}
```

For 3D, supply a triangle mesh instead of a grid and place waypoints in world space on that surface. Choose a radius that fits the walkable cells or portals. Speed is in world units per second. Both speed and radius must be positive.

## How the NPC decides

1. Zero health stops movement and cancels any attack. Restore positive health to resume behavior on the next tick.
2. A swing in progress holds its facing through windup, active ticks and recovery. A dodge can move the target outside the [melee arc](combat.md#time-an-attack). The optional `cooldownTicks` adds time after recovery. The NPC can move during cooldown.
3. At or below `retreatHealth`, the actor returns to the position where it was configured and waits for healing. The default threshold is zero.
4. The nearest visible living entity matching `sight.tag` takes priority. Equal distances sort by name. Sight accepts the same range, angle and layer filters as [interaction](combat.md#find-something-to-use). Use 180 degrees for all directions. Attacks inherit the sight tag and intersect their candidate layers with the sight layers. Use distinct tags for opposing factions. The attack follows the actor's facing, so omit a fixed attack direction.
5. On losing sight the NPC searches the last observed position for up to `memoryTicks`. Both memory and cooldown default to zero. Defeated or despawned targets end the search. The NPC never follows a hidden target's new position.
6. With no threat, the NPC follows its named leader, cycles through up to 1,024 patrol points, or returns home and idles. A missing leader allows patrol to resume. `followDistance` defaults to 1.5 and also sets the stopping distance for an observer with sight and no attack.

Omit sight and attack for a friendly patrol or companion. A companion can defend the player by using an enemy tag for sight. Avoid putting the same target tag on allies, since a single swing can hit multiple tagged entities.

## Inspect and stop

`npcState(name)` returns the last decision or `null` for an uncontrolled entity. The same fields appear under `npc` in a native snapshot.

| Field | Meaning |
| --- | --- |
| `mode` | `idle`, `patrol`, `follow`, `chase`, `search`, `guard`, `attack`, `retreat`, `return` or `defeated` |
| `target`, `lastSeen` | Last selected hostile and observed world point, or `null` |
| `waypoint` | Zero-based patrol index |
| `memoryTicks`, `cooldownTicks` | Remaining search budget and extra delay before the next swing |

Use `navigationStatus` to distinguish an intended chase from a blocked or unreachable path. The runtime retries failed routes and refreshes moving goals at six-tick intervals. It pauses behavior with the simulation. Use `combatState` for exact contact phases and damage events.

Call `stopNpc(name)` to release control and cancel the route and swing. While controlled, direct destination changes and the third-person motor are unavailable. Configuring again replaces the behavior and sets a new home. Invalid settings return `false` and preserve the previous behavior. The standalone browser player returns `false` for changes and `null` for state.
