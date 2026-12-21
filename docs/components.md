# Entity components and gameplay events

Native 2D and 3D games can attach small JSON values to live entities. Use a component for data another system can inspect now, such as a battery charge. Use an event to let several systems react on the next fixed tick, such as playing a sound and updating a mission counter when charging finishes.

## Charge a battery

This script expects a scene entity named `rover`. Press Space three times. A separate reader can run before or after the producer in the script list and observe the same completion event.

```ts
import type { WorldApi } from "../sdk/kardyn";

type Battery = { charge: number; capacity: number };

export function onInit(w: WorldApi) {
  const c = w.components;
  if (!c.has("rover", "battery")) {
    w.assert(c.set("rover", "battery", { charge: 0, capacity: 3 }), "Battery setup failed");
  }
}

export function onFixedUpdate(w: WorldApi) {
  for (const event of w.events.read<{ name: string }>("battery.full")) {
    w.log(event.payload.name + " charged on tick " + event.tick);
  }

  if (w.isPaused() || !w.input.wasKeyPressed("Space")) return;
  for (const name of w.components.query("battery")) {
    const cell = w.components.get<Battery>(name, "battery");
    if (!cell || cell.charge >= cell.capacity) continue;
    cell.charge += 1;
    if (!w.components.set(name, "battery", cell)) continue;
    if (cell.charge === cell.capacity) {
      w.assert(w.events.emit("battery.full", { name }), "Event queue full");
    }
  }
}
```

## Component ownership

- `set(entity, key, value)` creates or replaces a value. It returns false on a missing entity, invalid input or exhausted capacity and leaves any previous value intact.
- `get<T>(entity, key)` returns a detached copy or `null`. Write the copy back to commit an edit. The type parameter describes the expected shape in TypeScript. Check data at runtime when accepting input from other scripts.
- `has(entity, key)` checks for a component even when its value is `false` or zero. `remove(entity, key)` returns true only when a component was present.
- `keys(entity)` lists component names. `query("battery", "motor")` lists live entities with both keys. Both lists sort by name in UTF-8 byte order. A query accepts 1 to 16 keys and returns an empty list for an invalid request.

Rust associates components with a generational entity ID. Despawning a character clears its components even if another character reuses the name or the allocator slot. A script reload preserves components. Use `w.setPersistent(name, true)` on an eligible scene root to transfer components before the destination scene runs `onInit`. Ordinary components expire when the scene changes. To keep data between sessions, copy the desired fields to `world.state` before saving a slot.

## Event delivery

`emit(topic, payload?)` returns true when the engine queues a copy. A missing payload becomes `null`. `read(topic?)` returns an array of copies with `topic`, `payload` and the original emission `tick`. Omit the topic to read every event in emission order.

An event emitted during tick 12 becomes visible at the start of tick 13, even if emitted in a collision callback or `onAfterFixedUpdate`. It expires at the start of tick 14. Initialization events appear on the first tick. Any number of readers can see the same broadcast. Script reloads preserve both queues. Scene changes clear both queues. The clock continues during a menu pause, so read time-sensitive events before returning from `onFixedUpdate`. Debug pauses that stop simulation ticks also stop delivery.

## Limits and host APIs

Each entity can hold 64 components, with 8192 total in a simulation. Up to 256 events can be queued per tick. Full storage still allows replacing existing components. Component keys and topics must be nonblank, contain no control characters and fit in 128 UTF-8 bytes.

Each component or event payload must fit in 4096 bytes of compact JSON with at most 16 nested arrays or objects. Top-level `null` is reserved for a missing component. Nested null values are valid. Use finite numbers and avoid cyclic objects. The script bridge accepts requests up to 16384 bytes including the entity name and request fields.

Rust hosts can use `Simulation::set_component`, `component`, `remove_component`, `query_components`, `emit_event` and `events`. Full snapshots include component values, persistent entity names and both event queues. Render snapshots omit these fields. The standalone browser player returns false for mutations and presence checks, null for component reads and empty arrays for lists.
