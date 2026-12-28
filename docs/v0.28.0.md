# Debug a project before export

Run these commands from your game directory with the CLI you plan to ship. Pass the entry scene file if your game starts somewhere other than `scene.toml`.

```sh
kardyn doctor
kardyn doctor --target web --json
kardyn validate . --affected-by shared.ts --json
```

The first command checks the desktop target. The second checks the browser target. The third finds files that depend on a module such as Signal Drift's `shared.ts`. These commands read project files without running gameplay hooks or writing fixes. Test the actual packaged game separately.

## Find the cause

- **Missing entry scene**. Check the working directory and spelling. Pass a path such as `kardyn doctor game/start.toml`.
- **Broken dependency graph**. Check the file path and the chain of imports in the error. Case matters when a project moves from Windows to Linux. Fix the first dependency failure and run the command again.
- **Unsupported browser feature**. Inspect the file, symbol and suggested change in `target_validation.diagnostics`. Script diagnostics can include a line and column. Run the same command with `--target desktop` to isolate differences between targets.
- **Invalid project identity**. Recover the original `kardyn.project` from source control or backup. Creating a different UUID can disconnect existing saves from your game.

The JSON report uses schema 1. Read `ok` and the process exit status together. Errors cause a nonzero exit. Warnings alone allow success. An unavailable entry scene leaves the SDK unchecked. If the graph cannot load, file and scene counts and target validation are null. Metadata and SDK findings still appear when the scene exists. Reports may contain local paths and project identifiers. Review them before sharing.

## Upgrade metadata in a build pipeline

```sh
kardyn upgrade --check --json
```

A legacy UUID produces a preview and a nonzero exit. A current project succeeds with status `current`. A malformed or missing file can fail before producing JSON. Save a copy of the game, review the preview, then run `kardyn upgrade --apply` separately. Verify that `kardyn.project.bak` has the original contents and run the check again. Never create a new identity to fix a failed upgrade.

## Compare TypeScript declarations

`kardyn sdk` prints the declarations embedded in your CLI. In a fresh scratch directory, save that output as `candidate.d.ts`. Compare it with the game's `sdk/kardyn.d.ts` before merging any changes. Keep custom types separate when possible. A different or missing SDK is a warning because some projects share declarations from another directory. The comparison ignores CRLF versus LF endings.

If a scene passes the static checks but gameplay differs, run a recorded input sequence with `kardyn test` and compare the first failing assertion on both builds.

## Find when a replay changes

Run this from the Signal Drift project directory. Use a new output filename for each build.

```sh
kardyn inspect scene.toml --replay replay.json --ticks 420 --every 60 --compact > run.jsonl
```

The CLI runs the replay once. It prints one JSON object per line at tick zero, every 60 ticks and the final tick, even if the last interval is shorter. Each line has an `elapsed_ticks` number and a `snapshot` object. Compare the first differing checkpoint across two builds, then use a shorter interval to narrow the search. Use `--entity` or `--tag` to follow selected entities.

The interval must be positive and requires `--ticks`. A failed run can leave a partial trace, so check the exit status. Without `--every`, the command still prints one snapshot in the original format.
