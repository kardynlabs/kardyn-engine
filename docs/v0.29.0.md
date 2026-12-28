# Validate a game before shipping

Check your game with the CLI you plan to ship. Keep a copy of the source, the last working build and the full player data directory. Use a test account or an isolated game data directory for destructive tests. Keep the same project ID when you upgrade.

## Use a desktop test build

For a playtest, use the exact GitHub Actions run linked by the maintainer. Sign in to GitHub and download the Linux or Windows x86-64 artifact for your platform. These unsigned builds are for testing. Use a separate directory and keep your installed CLI in place. Check that `commit.txt` matches the announced commit and compare the executable's SHA-256 with `cli_sha256` in `games.json`. On Linux, restore execute permission with `chmod +x kardyn`. Use the path to this copy of `kardyn` or `kardyn.exe` in the commands below.

## Try the two starter games

Start in a new empty directory. Run each project in a window first.

```sh
kardyn init drift --template signal-drift
kardyn init beacon --template third-person-3d
kardyn run drift/scene.toml --window
kardyn run beacon/scene.toml --window
```

- In Signal Drift, toggle High Contrast, restart, then start a run. Check movement, hits, score, sound and the summary screen. Close the game and verify the setting survives relaunch.
- In Beacon 03, cross the yard, equip the pulse weapon and complete a drill. Rearm it and finish a second round. Check movement, hit feedback and the equipment display.

Export a standalone game for your current desktop, move the output and launch it without the original project folder. Try the same steps with a copy of a game you maintain. Record which steps worked, which failed and which you skipped. See the [desktop packaging checks](v0.27.0.md) and [replay debugging guide](v0.28.0.md).

## Reproduce the automated run

Use a source checkout matching your CLI, a Rust toolchain and Python 3.11 or newer. On Windows append `.exe` to both binary paths. Pick a new output directory for every run.

```sh
cargo build --release --locked -p kardyn-cli --bin kardyn -p kardyn-runtime --example scene_soak
python3 scripts/check-production.py --cli target/release/kardyn --soak-bin target/release/examples/scene_soak --out out/validation-01
```

For a shorter run, replace `--soak-bin target/release/examples/scene_soak` with `--games-only`. This writes `games.json` and skips the stress tests. Only a full run can produce `complete.json`.

The check creates two temporary projects, upgrades their metadata and runs the gameplay assertions. It compares ten replay traces per game and launches each relocated native export ten times with its source offline. Signal Drift must reach the summary at tick 420. The Beacon 03 ability drill must clear two rounds by tick 390. The checker verifies that source and installed files stay unchanged.

Two separate headless processes then exercise the 2D and 3D simulation. Each runs 5,184,000 fixed ticks with a scene change every 500 ticks. That represents 24 hours at 60 Hz. Wall time depends on the host. Measurements start after 140,000 warmup ticks. The run fails if live Rust heap growth exceeds 256 KiB, throughput drops more than 25% between measured halves, or Linux resident memory grows more than 16 MiB. Only Linux supplies resident memory data. These thresholds apply to this workload. See [performance and memory checks](perf-gate.md) for the measurement limits.

Keep the two soak reports and the game results. The checker writes `complete.json` only after both modes pass. Check the exit code before using the report. It records local binary hashes, elapsed time and test results. Windowed play, hardware rendering, physical input, audio output and independent developer feedback require separate testing.

## Share a reproducible report

Include the exact version, operating system and architecture, the project you tested, the steps you took and the expected and observed outcomes. Include a replay or a minimal example if you can share one. Remove credentials, local paths and private artwork or save data before posting to [Kardyn issues](https://github.com/kardynlabs/kardyn-engine/issues).
