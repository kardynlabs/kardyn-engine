# Kardyn v0.24.0 compatibility

## Open an existing project

An upgrade is optional. The CLI accepts the original plain UUID in `kardyn.project`. Existing scenes without a format number still load. Run these checks on a copy of a trusted project. Validation resolves the script graph and can evaluate module-level code.

```sh
kardyn validate my-game --target desktop
kardyn test --headless my-game/scene.toml --replay my-game/replay.json
kardyn upgrade my-game --json
```

For browser projects, also run `kardyn validate my-game --target web`. Read [target validation](target-validation.md) for coverage and limitations. A successful preflight cannot prove that browser physics or rendering matches desktop behavior.

## Migrate the project ID

Keep an independent copy of the project and player data. Close editors and other writers before applying changes. Preview and application both check the project dependencies.

```sh
kardyn project-id my-game
kardyn upgrade my-game --apply
kardyn project-id my-game
```

The two IDs must match. The command stages a copy of the original file as `kardyn.project.bak` before replacing the metadata. It refuses to overwrite an existing backup or migrate a symlink. A second application to a current project makes no changes. Only the project metadata changes. Scenes, script files, SDK declarations and player files stay in place.

The new file has this shape. Keep the UUID assigned to your game.

```json
{
  "schema_version": 1,
  "project_id": "a61c7340-d84b-4b28-9f1f-1ffcb1cf7ae2"
}
```

The JSON report from `upgrade --json` has its own schema version 1. It includes `project_id`, `from_version` (0 for a plain UUID), `to_version`, `status` (`preview`, `upgraded` or `current`) and `backup` (the file name only when created, otherwise null). Failures return a nonzero exit status.

A project without metadata needs a deliberate identity decision. Adding an ID to a game already shipped without one changes the exported game's storage location. Recover the original ID from source control if one existed. For a new game, run `kardyn project-id` before its first release. See [project identity](fingerprints-and-telemetry.md).

## Scene and save formats

A scene can declare `schema_version = 1` inside its `[scene]` table, or the numeric equivalent in its JSON scene object. The CLI rejects unsupported versions. Leave the field out when sharing projects with v0.23.0. Saves use their own [schema and compatibility rules](inventory.md#native-save-format-and-migration).

For rollback to v0.23.0, restore the original plain UUID file from the backup and remove any explicit scene version added since the upgrade. Restore the previous project and SDK if they depend on newer functionality. Test with isolated copies of player data. The metadata backup does not include saves.

## What to verify before shipping

- Rebuild and launch a game using the same UUID and isolated player data. Check that progress and preferences survive.
- Exercise a failed rebuild. Reopen the previous export and confirm that it still works.
- Replay your original project and compare gameplay outcomes. The [cross-version checks](upgrade-checks.md) exercise Signal Drift and Beacon 03 as well as a persistent checkpoint.

The desktop single-player 2D and 3D workflow is the candidate for 1.0 support. Browser exports support a documented [subset](browser.md). Network APIs remain experimental. Mobile support is deferred. No 1.0 API freeze is in effect.
