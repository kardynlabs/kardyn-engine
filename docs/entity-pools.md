# Entity pools

Native 2D and 3D games share `world.pools` for high-churn entities such as projectiles, pickups, hitboxes and wave spawns. Each pool holds a fixed number of reusable slots backed by real native spawn and despawn. Inactive slots do not exist in the physics world, scene queries or snapshots.

## Create, acquire and release

```ts
import type { CollisionEvent, WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  w.pools.create("bolts", {
    capacity: 32,
    prewarm: 32,
    template: {
      tags: ["bolt"],
      bodyType: "dynamic",
      shape: "circle",
      radius: 0.15,
      gravityScale: 0,
      ccd: true,
      color: [1, 0.8, 0.2, 1],
    },
  });
}

export function onFixedUpdate(w: WorldApi) {
  if (w.input.wasKeyPressed("Space")) {
    const bolt = w.pools.acquire("bolts", {
      position: [0, 1, 0],
      linearVelocity: [14, 0, 0],
    });
    if (bolt) w.setEmissive(bolt, 1, 0.6, 0.1);
  }
}

export function onCollision(w: WorldApi, ev: CollisionEvent) {
  if (w.pools.poolOf(ev.entityA) === "bolts") w.pools.release(ev.entityA);
  if (w.pools.poolOf(ev.entityB) === "bolts") w.pools.release(ev.entityB);
}
```

- `create(pool, spec)` registers a named pool with a fixed `capacity` and reset `template`. Setting `prewarm` (up to `capacity`) pre-allocates slot records and name buffers without spawning live entities. Calling `create` again with an identical spec keeps live slots intact; a conflicting spec returns `false`.
- `acquire(pool, overrides)` takes the next free slot, resets every field to the template, applies optional per-lease overrides and spawns a real native entity. It returns the live entity name, or `null` when the pool is full or any override is invalid.
- `release(entity)` despawns the live entity, clears physics, combat, abilities, trails, emitters, navigation and custom components, and returns the slot for reuse.
- `releaseAll(pool)` despawns all active entities in deterministic slot order and returns the count released.
- `destroy(pool)` releases all active entities and removes the pool definition so the name and capacity budget can be reused.

## Slot reuse and stale release protection

Each lease gets a unique generational name of the form `<pool>#<slot>v<generation>` alongside a generational native `EntityId`.

- Releasing the same name twice returns `false` on the second call.
- Releasing an older generation after its slot has been re-acquired returns `false` and leaves the current occupant untouched. This protects multi-contact callbacks on the same tick when an earlier collision already released and re-acquired the slot.
- Destroying and recreating a pool keeps generations strictly monotonic for the scene, so names from before `destroy` never match new leases.
- Passing a non-pooled entity name to `release` returns `false`. Calling `world.despawnEntity` on a pooled entity still returns its slot cleanly so slots cannot leak.

## Template reset

Every acquire restores the entity to the pool's validated template before applying overrides:

- Transform (`position`, `rotationDeg`, `scale`), parenting (`parent`, `parentBone`) and render fields (`color`, `emissive`, mesh/material properties).
- Fresh native physics body and collider (`bodyType`, `shape`, `mass`, `friction`, `restitution`, damping, `gravityScale`, `fixedRotation`, `ccd`, `isSensor`, `layer`, `mask`, `linearVelocity`, `angularVelocity`).
- Combat health reset to `template.health` (or cleared when omitted), with no leftover damage, swings, hits, cooldowns or status effects.
- Emitters reset with zero accumulated credit and trails reset with empty point history.
- Any custom components attached during a previous lease are cleared when the entity despawns.

For 3D scenes, `template.meshSource` reuses the glTF mesh, size and material settings from a named 3D scene entity (including hidden templates), just like `spawnEntity`.

## Inspection and queries

- `isActive(entity)` returns `true` only while `entity` is a live pooled lease.
- `poolOf(entity)` returns the owning pool ID for a live pooled entity, or `null`.
- `stats(pool)` returns `{ capacity, active, available, peakActive, acquires, releases, reused }`, or `null` for an unknown pool.
- `list()` returns registered pool IDs in sorted order.

## Scope, persistence and limits

Pools and pooled entities are strictly scene-local:

- Pooled entities cannot be marked persistent with `world.setPersistent` and are never carried across `world.loadScene` transitions.
- Scene transitions start with empty pools. Save slots (`saveSlot` and `loadSlot`) do not serialize pools or pooled entities.
- Script hot reloads (`reload_scripts`) preserve active pools and live pooled entities.
- In Rust, `Simulation::is_pooled_entity(id)` checks whether an `EntityId` currently belongs to a live pool lease.

Limits per scene:

- Up to 64 pools per scene, 1 to 4096 slots per pool, and 8192 total slots across all pools.
- Pool IDs are trimmed nonblank strings up to 64 UTF-8 bytes without `#`, control characters, `__col_` or `__tile_`.
- Up to 32 tags per template. Shapes must match the scene mode (`circle` in 2D, `sphere` and `meshSource` in 3D, `box` and `capsule` in both).
- Dynamic bodies cannot be parented. Invalid specs or overrides fail atomically without consuming slots or changing stats.
