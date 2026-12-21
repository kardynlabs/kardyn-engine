# Character interaction and melee

In [Beacon 03](../examples/third-person-3d/README.md), the courier can arm a drone from a few steps away. To land a punch, the player has to close the gap and stay in reach through the windup. Both actions use the same native 2D and 3D targeting rules. The script decides what an interaction does and which actions can interrupt each other.

## Find something to use

Call `interactionTarget` on a button press. The result is the nearest visible matching entity name, or `null`. Equal distances sort by name. This example gives a dormant training target three health points.

```ts
import type { WorldApi } from "../sdk/kardyn";

export function armDrone(w: WorldApi) {
  const target = w.interactionTarget("courier", {
    range: 3.2, halfAngleDeg: 75, tag: "training",
  });
  if (target && w.combatState(target)?.health === 0) {
    w.setHealth(target, 3);
  }
}
```

The arc starts at the actor origin and tests collider centers. The actor is excluded. Sensors can be selected and never block sight. A visible surface on a large object can still be out of reach if its center is too far away.

| Option | Meaning |
| --- | --- |
| `range` | Required distance in world units, greater than 0 and at most 10,000 |
| `halfAngleDeg` | Angle to either side of forward, from 0 to 180 degrees. Defaults to 60 |
| `direction` | Optional world vector `[x, y, z]`. Defaults to local +X in 2D and local -Z in 3D. The direction must have nonzero length after projection onto XY in 2D |
| `tag` | Optional required entity tag |
| `layers`, `occluders` | Independent bitmasks for candidates and solid blockers. Both default to all layers |

## Give an entity health

Set `health = 3` on an entity or prefab in the scene, or call `w.setHealth(name, 3)` after spawning. Health is optional. An entity without health can act and be selected, but takes no damage. A target needs a collider to be found by an arc.

`w.damage(name, points)` applies direct damage immediately and returns the number of points removed. Damage stops at zero. [Timed effects](abilities.md) can change melee damage at contact or apply periodic damage. Missing entities, missing health or invalid amounts return `null`. Health and damage use unsigned 32-bit integers.

At zero health the actor's swing ends and it cannot initiate attacks or interactions. It stays in the scene and other actors can still interact with it. The game can restore health, play a defeat animation or remove the entity.

## Time an attack

Call `startMelee` once on a press in `onFixedUpdate`. It returns `false` for a missing or defeated attacker, a paused world, an invalid attack or a swing still in progress. This example matches the 27-tick strike in the [course script](../examples/third-person-3d/script.ts).

```ts
import type { WorldApi } from "../sdk/kardyn";

export function strike(w: WorldApi) {
  return w.startMelee("courier", {
    hitbox: { range: 1.45, halfAngleDeg: 55, tag: "training" },
    damage: 1, knockback: 4,
    windupTicks: 8, activeTicks: 4, recoveryTicks: 15,
  });
}
```

The starting tick counts. At 60 Hz a strike started on tick 131 can hit on ticks 139 through 142. The next strike can start on tick 158. Durations are integers up to 65,535 ticks. Windup and recovery default to zero. The active window defaults to one tick and must be positive. Damage must be positive.

Rust checks the arc on each active tick after scripts and navigation, before physics. A target can walk into or out of reach. Each eligible entity takes damage at most once per swing, even if it stays in range. A replacement spawned under the same name counts as a new entity. All attacks collect targets before applying damage, so two characters can defeat each other on the same tick.

The arc controls contact independently of the animated hand. Match the active window to the clip. Beacon 03 sets the `attacking` [animation parameter](animation.md) when a strike starts and keeps it set through recovery. The game requires the courier to be grounded and outside a dodge to start a strike.

## Read results and apply feedback

`w.combatState(name)` returns `null` for a missing entity. During the fixed update the returned snapshot contains three fields.

- `health` is the current point count or `null` for an entity without health.
- `phase` is the phase about to run, one of `idle`, `windup`, `active` or `recovery`.
- `hits` reports the previous step's successful melee hits as `{ target, damage, remaining }`. Use the actual damage for hit effects. Pausing freezes the swing and clears old hits.

For same-tick feedback, export `onAfterFixedUpdate(w, dt)`. It runs once after combat, status effects, physics, animation and collision callbacks on each unpaused tick, before a queued scene change. Read `combatState` there to draw current health and play a strike sound only for a confirmed melee hit. At that point `phase` describes the next step. Handle a hit in one hook only, since the next `onFixedUpdate` can still see it.

`knockback` adds speed away from the attacker in XY for 2D and XZ for 3D. It defaults to zero and accepts values up to 10,000. Dynamic bodies get a velocity change. Kinematic bodies use decaying movement with collision sweeps. Teleporting clears that movement. Static bodies, sensors and parented entities stay in place.

The standalone web player returns `null` for queries and damage, and `false` for attack and health changes. See the [SDK](../sdk/kardyn.d.ts) for the native interfaces.
