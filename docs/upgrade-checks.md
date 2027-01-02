# Cross-version upgrade checks

The release candidate must load projects and player data written by v0.29.0, v1.0.0-beta and v1.0.0-rc. It runs headlessly with the original project format and replays.

Build the candidate from the engine checkout and pass both native executables to the gate. Use the unpacked release for the host platform. The example uses the Linux x86-64 release and a debug candidate. Use the corresponding executable paths, including `.exe` on Windows.

```sh
CARGO_BUILD_JOBS=4 KARDYN_TELEMETRY=0 cargo build --locked -p kardyn-cli --bin kardyn
python3 scripts/check-upgrade.py \
  --baseline ./kardyn-v0.29.0-x86_64-unknown-linux-gnu/kardyn \
  --candidate target/debug/kardyn
```

The gate requires Python 3 and the two binaries. It reports both versions and defaults to an expected baseline version of `0.29.0`. When adopting a new baseline, set `--baseline-version` and review the replay expectations against that release. All game data, source fixtures, exports and extraction caches live in temporary directories. The gate disables development telemetry in both CLIs and the exported game. The temporary location must allow executables to run.

## Automated runs

Linux and Windows x86-64 CI run the upgrade check against each published baseline. To reproduce all three runs on either platform, use the following commands with the appropriate path to the candidate.

```sh
python3 scripts/check-upgrade.py --published --candidate target/debug/kardyn --negative
python3 scripts/check-upgrade.py --published --baseline-version 1.0.0-beta --candidate target/debug/kardyn --negative
python3 scripts/check-upgrade.py --published --baseline-version 1.0.0-rc --candidate target/debug/kardyn --negative
```

Each download is checked against the pinned SHA-256 for that version and target before extracting the executable into a temporary directory. For local Cargo tests, set `KARDYN_UPGRADE_BASELINE` to the absolute path of the unpacked v0.29.0 executable, `KARDYN_UPGRADE_BETA` to the v1.0.0-beta executable and `KARDYN_UPGRADE_RC` to the v1.0.0-rc executable. Run `cargo test -p kardyn-cli --test upgrade`. Local Cargo runs skip each baseline whose path is unset.

On macOS, use `--baseline` with the unpacked native executable instead of `--published`. Match the architecture of the two binaries. For previews, also pass `--baseline-version 1.0.0-beta` or `--baseline-version 1.0.0-rc`.

## What the gate checks

- The published CLI assigns a project UUID and exports a native game that saves checkpoint `42` and the `fireKey=KeyJ` preference. A forced candidate rebuild with a missing TypeScript module must fail with a resolution error. The checks compare the prior output and player data byte for byte and launch the preserved executable to confirm it still resumes.
- The candidate rebuilds the restored source into the same output location. With a fresh extraction cache, the rebuilt executable must resume checkpoint `42` and read `fireKey=KeyJ`. The gate checks the project UUID and compares the source and player data with their original contents.
- The rebuilt game advances to checkpoint `43` and changes the preference to `KeyK`. A separate export of the same project stages checkpoint `99` and `KeyX` during startup, then deliberately throws. Both files must retain their previous bytes. The working candidate must restart with `43` and `KeyK` in a fresh extraction cache.
- The gate restores the original executable and its complete player data backup to a separate location. The old game must load `42` and `KeyJ` without changing the newer saves. This tests rollback from a matching backup. Compatibility with saves written by a newer runtime is a separate question.
- The published CLI scaffolds Signal Drift and Beacon 03. The candidate runs the projects and their replays as generated, and the gate checks that the project files retain their original contents. Signal Drift must reach the arena and finish on the summary screen with `SIGNAL LOCKED` and a score of `878`. Beacon 03 must cross the yard, clear standard melee in three hits, clear the equipment and abilities replays, and rearm and clear a second drill round.
- With each pinned baseline, both CLIs replay the same original input and compare scene, tick and script state every 60 ticks, including the start and final tick. A different intermediate state fails the check even if the final scores match. This comparison excludes floating-point transforms.

Add `--negative` to also set melee damage to zero in a separate copy of Beacon 03. The gate requires the combat replay to fail on the drone defeat assertion.

Run the focused Python tests independently of the binaries.

```sh
python3 -B -m unittest discover -s scripts -p 'test_upgrade_check.py'
```

## Test interrupted saves on Linux

With `strace` installed and tracing permitted for child processes, add `--interrupt-saves` to any upgrade command. The test uses temporary projects, isolated player data and a packaged game. It never attaches to a running game.

```sh
python3 scripts/check-upgrade.py --published --candidate target/release/kardyn --interrupt-saves
python3 scripts/check-upgrade.py --published --baseline-version 1.0.0-beta --candidate target/release/kardyn --interrupt-saves
```

A successful control write identifies where the game records its decision to commit both files. The test stops a fresh process at each stage and checks the on-disk state before recovery. It then launches the game twice with separate extraction caches.

| Last completed step | Expected checkpoint | Expected preference |
| --- | --- | --- |
| Prepared, decision still empty | 43 | KeyK |
| Committed, neither file published | 99 | KeyX |
| Committed, one file published | 99 | KeyX |

Each launch must recover both files byte for byte and leave no initialization journal. This exercise covers process termination during startup. Power loss and separate writes during gameplay need different tests.
