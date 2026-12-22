# Inventory and equipment

Native 2D and 3D games share `world.inventory`. Give each player, chest or pickup a stable owner ID. It can outlive an entity or scene. The [Beacon 03 kit](../examples/third-person-3d/equipment.ts) uses two owners, one for the courier and one for the pickup on the ground.

## Define items before loading a slot

```ts
import type { WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  const bag = w.inventory;
  const items = {
    cell: { maxStack: 4 },
    pulse: { slot: "hand", modifiers: { damage: 1 } },
    vest: { slot: "armor", modifiers: { jump: 1 } },
  };
  if (!bag.configure("pilot", { capacity: 4, items })) return;
  if (!bag.configure("locker", { capacity: 2, items })) return;
  if (!w.isTest && !w.hasReplay && w.loadSlotStatus("run") !== "missing") return;
  if (w.state.get("stocked")) return;
  bag.add("pilot", "cell", 6);
  bag.add("locker", "pulse");
  w.state.set("stocked", true);
}
```

The six cells occupy two stacks of four and two. A stack holds one item by default. The pack always fills partial stacks first. Each equipped item occupies one named slot outside the pack.

## Pick up, switch and drop

```ts
const bag = w.inventory;
if (bag.transfer("locker", "pilot", "pulse")) {
  bag.equip("pilot", "hand", "pulse");
}
const damage = 1 + bag.modifier("pilot", "damage");
```

Pass the resulting damage to [startMelee](combat.md) when starting a strike. The game chooses the meaning of each modifier. Rust adds the signed bonuses from all worn items. An absent modifier contributes zero.

- `add(owner, item, count)` grants items. `remove(owner, item, count)` consumes packed items. `transfer(from, to, item, count)` moves them between distinct owners that recognize the item ID. Quantities default to one and must be positive integers.
- `equip(owner, slot, item)` takes one from the pack and returns any previous item to it. A full bag can swap gear when the incoming item frees enough room. `unequip(owner, slot)` needs space for the returned item. Unequip before transferring gear back to the locker.
- Each mutation succeeds in full or returns `false` without changing either owner. Picking up and equipping are separate actions. If the equip fails, the pickup stays in the pack.
- `count(owner, item)` excludes equipped copies. `equipped(owner, slot)` returns the item ID or `null`. `inspect(owner)` returns a detached view with capacity, stacks in item ID order, equipped slots and totals, or `null` for an unknown owner. Refresh the view after changes.

## Persistence and limits

`saveSlot` records packed counts and equipment alongside `world.state`. Check its return value before reporting success. Register every saved owner before calling `loadSlot`. The runtime validates script state, counts and equipment against the current catalogs before replacing any progress. Clearing script state alone leaves bags intact.

Use `world.loadSlotStatus(slot)` in place of `loadSlot` if the game saves automatically. It performs the load and returns `"loaded"` on success or `"missing"` for a new slot. For `"invalid"` (bad name, malformed data or incompatible catalog) and `"unavailable"` (storage error or unsupported platform), keep the original slot untouched and offer recovery. The boolean `loadSlot` API returns true only for `"loaded"`.

Outside initialization, disk loads read the file each time. A missing or truncated file, malformed state value, missing item definition, incompatible slot or capacity overflow makes `loadSlot` return `false`. The current progress and file stay intact. You can restore a backup and retry in the same session. Avoid automatically overwriting a slot after a failed load.

By default, `kardyn run` looks for slots in `.kardyn-saves` beside the current scene. Use `SaveStorage::Directory` in an embedded native runtime to share a save directory across scenes in different folders. Tests and input replays use in-memory slots, so scripts can save and reload without accessing the player's files.

### Native save format and migration

Starting in v0.13.0, every native disk slot uses schema version 1. The schema number tracks the file format independently of the engine version. State values are strings containing JSON. The engine keeps inventory quantities and equipment separately from the game’s catalog.

```json
{
  "schema_version": 1,
  "state": { "level": "3", "stocked": "true" },
  "inventories": {
    "pilot": { "counts": { "cell": 2 }, "equipped": { "hand": "pulse" } }
  }
}
```

The loader recognizes both earlier formats. A flat map of strings restores script state and starts all bags empty. Keys named `schema_version`, `state` or `inventories` remain ordinary game keys in that map. The unversioned v0.12.0 envelope restores both its state and its bags. Newly registered owners absent from the slot start empty.

Migration happens in memory. Reading a slot leaves the file unchanged. The next successful `saveSlot` writes version 1, even for a game without inventories. Back up older slots before upgrading if you need to run an earlier build again.

Unsupported versions, unreadable files and invalid data block replacement, even if a script calls `saveSlot` without loading first. Register every previously saved owner with a compatible catalog before saving over a slot. To reset a compatible slot, reset both game state and bag contents and call `saveSlot` again. To start fresh after a failed load, choose a new slot or move the old file to a backup first.

### Initialization writes

Starting in v0.14.0, the native runtime stages saves and preferences during startup and scene changes. It replaces the files only after every script finishes `onInit`. If a hook throws, the runtime removes temporary files and leaves the original files untouched. Newly created empty directories may remain.

During initialization, `true` from `saveSlot` or `settings.set` means the runtime staged the write. Later reads, including reads from other scripts, see the latest staged value. The runtime still checks slot compatibility. If it cannot commit the files, startup or the scene change returns an error. Tests, recordings started in isolation and input replays keep their data in memory.

The runtime syncs and replaces each file separately. A crash, power loss or I/O failure during replacement can leave some files updated and others unchanged. Keep backups and avoid concurrent writers.

On v0.13.0 and earlier, defer saves and preferences until the first fixed update after successful initialization. A write in `onInit` can persist even if a later hook throws. Back up saves before downgrading. v0.12.0 can overwrite a slot it failed to load.

### Inventory limits

Named inventories survive scene changes and script reloads. Configuring an identical catalog again keeps the contents. A conflicting definition fails. Use 1 to 256 stacks per owner, up to 256 owners and 1 to 1024 item definitions per catalog. Each stack holds 1 to 65535 units. IDs are nonblank strings of up to 128 UTF-8 bytes without control characters. Each item can specify up to 32 integer modifiers from -1000000 to 1000000.

The standalone browser player returns `false` for mutations, `null` for view and slot lookups, and zero for counts and bonuses. Check `configure` before enabling inventory controls.

## Save directories and recordings

A transition from `town/scene.toml` to `cave/scene.toml` carries live inventory and script state forward. With the default scene-local storage, `loadSlot("run")` in the cave reads `cave/.kardyn-saves/run.json`. If only `town/.kardyn-saves/run.json` exists, the cave reports a missing slot. Saving there writes a separate file. Preferences stay with the initial scene for the session.

For a shared directory, run `kardyn run town/scene.toml --window --save-dir ./player-data`. Relative paths start at the working directory. All scenes use `player-data/run.json` for the same slot and `player-data/preferences/settings.json` for preferences.

Older builds could reuse a slot cached in memory after leaving a folder. Disk loads now read the active directory every time. Before switching, back up each scene’s `.kardyn-saves` folder, choose the intended copy of each slot and copy those JSON files into the shared directory. Keep conflicting originals until you have checked the loaded progress. The engine does not merge or move slots automatically. For exported games, use the [native game data directory](architecture.md#saves-and-failed-commands) outside the temporary asset cache.

Tests, `--window --record` and `--replay` start with empty in-memory slots and preferences before `onInit`, even with `--save-dir`. Scripts can save and load inside the session. A scene reload or reset restarts recording from a clean session. The recorded JSON file contains inputs, so keep it separate from save files. Rust hosts can use `Simulation::from_scene_file_for_recording` for the same isolation. Calling `enable_recording` on an existing simulation preserves its current storage.
