# Signal Drift walkthrough

Signal Drift (`examples/signal-drift/`) exercises a complete multi-scene Kardyn project across desktop and browser exports using built-in primitives and plain TypeScript modules.

## Starting a standalone project

Scaffold a standalone copy with local `./sdk/kardyn` types, `tsconfig.json`, `replay.json`, `README.md`, and bundled agent skills:

```sh
kardyn init my-game --template signal-drift
cd my-game
kardyn run scene.toml --window
kardyn validate . --affected-by shared.ts
kardyn test --headless scene.toml --replay replay.json
kardyn export --web . --out dist --force
```

`--template signal-drift` defaults to 2D mode and rejects `--mode 3d`. Existing files are protected unless `--force` is passed.

## Project structure

- `scene.toml` and `title.ts`: Title and settings screen with declarative menu controls (`Start Run`, `Audio Volume` slider, `Test Audio` cue and `High Contrast` toggle) plus persistent best score display.
- `arena.toml` and `arena.ts`: Bounded 2D arena with normalized WASD/arrow movement, `Space` dash boost and cooldown HUD bar, five collectible signal cores, two patrolling hazard drones, `P` pause and settings menu, synthesized `frequency_hz` audio cues, save slot persistence and an optional `world.network` session badge.
- `summary.toml` and `summary.ts`: Victory screen displaying carried score, tick count, hit count and persistent best score, with menu actions to replay or return to the title screen.
- `shared.ts`: Shared configuration and HUD helpers imported by all three scenes.

## End-to-end verification

```sh
kardyn validate examples/signal-drift --json --affected-by shared.ts
kardyn test --headless examples/signal-drift/scene.toml --replay examples/signal-drift/replay.json
kardyn package examples/signal-drift --out dist/bundle --replay examples/signal-drift/replay.json --verify
kardyn verify dist/bundle
kardyn export --native examples/signal-drift --out dist/native --name signal-drift
./dist/native/signal-drift --headless --ticks 420 --replay examples/signal-drift/replay.json
kardyn export --web examples/signal-drift --out dist/web
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist/web
```

`validate --affected-by shared.ts` lists all three scenes (`scene.toml`, `arena.toml`, `summary.toml`) and their scripts. The 420-tick replay exercises the title menu, arena movement, dash, pause/volume change, all five pickups and the transition into `summary.toml` (`SIGNAL LOCKED`).

To test the optional browser multiplayer indicator, run a local host and open the exported site with `?ws=ws://127.0.0.1:47718`:

```sh
kardyn host examples/signal-drift --ws 127.0.0.1:47718 --players 2
```
