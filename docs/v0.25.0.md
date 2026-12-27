# Kardyn v0.25.0 stability

## Upgrade an existing game

Keep the project UUID and existing save format. Before upgrading, close the game and back up the entire save directory, including hidden files and the preferences folder. Check [where player data lives](architecture.md#saves-and-failed-commands) for your game. Test the upgrade against a copy. Preserve the original backup for rollback.

## Interrupted native saves

During scene initialization, Kardyn stages slot and preference writes. A successful script call means the proposed change was accepted. A failed initialization discards the staged changes. If another writer changes or deletes a slot after it was staged, initialization stops before publishing any changes. The runtime checks each destination and writes a recovery plan under `.kardyn-init`.

- If a process stops before the commit decision, the next launch drops the unfinished plan and keeps the old values.
- After the commit decision, the next launch completes the recorded writes before running the scene. Recovery accepts files already at the recorded destination value.
- If a file differs from both the recorded original and replacement, or the plan cannot be read safely, recovery stops. Close all writers and copy the full directory before investigating. Keep the journal with the affected files. Restore a complete known-good backup in a separate directory if needed. Removing the journal after a partial commit can mix old and new data.
- Normal gameplay writes outside initialization replace individual files. Check the return values of `world.saveSlot` and `world.settings.set`. An invalid preference file is protected against silent replacement. Correct the storage problem before retrying.

Each initialization accepts up to 128 distinct destinations. The runtime limits staged data and previous contents together to 16 MiB, and each encoded plan must also fit in 16 MiB. A preference map may occupy up to 64 KiB. The persistent `.kardyn-storage.lock` file coordinates writers. Its presence alone does not indicate a running game.

A transaction spanning two save roots requires hard links on the same filesystem. Use a shared `--save-dir` if necessary. Unix builds flush directories. Windows recovery covers process interruption. Keep independent backups for power loss, disk failure or external changes. Replay and recording use isolated memory. Browser storage follows its own rules.

## Scene assets

The desktop player clears cached file textures and meshes at the first frame after a successful scene transition or reset. Stale background results cannot replace the next scene's assets. Failed scene changes retain the current scene. A hot reload can still display the last successfully loaded asset while a replacement is pending. See [asset streaming](streaming.md) for custom hosts.

## Check memory over repeated transitions

From a matching source checkout, run this headless test separately for `2d` and `3d`.

```sh
python3 scripts/perf-gate.py soak --mode 3d --ticks 250000 \
  --warmup-ticks 140000 --sample-interval 10000 --scene-period 500 \
  --max-rust-heap-growth-kib 256
```

The example exercises scene preloads, persistent actors, pool reuse, events and in-memory saves. It measures live Rust allocations on desktop and process memory on Linux. Sample after warming up the bounded logs and event history. Check the trend across repeated runs. A single run cannot rule out leaks in other workloads, graphics memory or audio devices. See [memory and performance checks](perf-gate.md).
