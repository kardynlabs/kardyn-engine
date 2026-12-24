# Signal Drift

A three-scene 2D arcade vertical slice built from Kardyn primitives and TypeScript modules.

- `scene.toml` (`title.ts`): Title and settings menu with Start Run, Master Volume slider, Test Audio cue and High Contrast toggle.
- `arena.toml` (`arena.ts`): Zero-gravity arena with WASD/arrow movement, `Space` dash with cooldown bar, five deterministic signal cores, two patrolling hazard drones, `P` pause/settings menu, synthesized audio cues and an optional `world.network` online indicator.
- `summary.toml` (`summary.ts`): Run summary showing carried score, ticks, hits, persistent best score, Play Again and Return to Title.
- `shared.ts`: Shared constants, station coordinates and HUD helpers imported by all three scenes.

## Run and verify

From the repository root:

```sh
kardyn validate examples/signal-drift --json --affected-by shared.ts
kardyn test --headless examples/signal-drift/scene.toml --replay examples/signal-drift/replay.json
kardyn inspect examples/signal-drift/scene.toml --replay examples/signal-drift/replay.json
kardyn package examples/signal-drift/scene.toml --out dist/signal-drift-bundle --replay examples/signal-drift/replay.json --verify
kardyn verify dist/signal-drift-bundle
kardyn export --native examples/signal-drift/scene.toml --out dist/signal-drift-native --name signal-drift
kardyn export --web examples/signal-drift/scene.toml --out dist/signal-drift-web
kardyn run examples/signal-drift/scene.toml --window
```

The replay starts on the title menu, launches into the arena, pauses and adjusts volume, collects all five signal cores and finishes on `summary.toml` (`SIGNAL LOCKED`).
