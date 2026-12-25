# Relay Arena walkthrough

Relay Arena (`examples/relay-arena/`) is a four-rover 2D relay beacon arena that demonstrates deterministic scripted gameplay across offline play, four-player `kardyn host` rooms, and browser WebSocket (`?ws=`) crossplay.

## Project structure

- `scene.toml`: Zero-gravity bounded 2D arena with four colored player rovers (`rover_0` cyan, `rover_1` amber, `rover_2` magenta, `rover_3` lime), perimeter rails, three active energy beacons (`beacon_0`, `beacon_1`, `beacon_2`), and synthesized `frequency_hz` audio cues (`capture`, `dash`, `round_end`).
- `script.ts`: Strict TypeScript game loop importing `WorldApi` from `../../sdk/kardyn`:
  - Reads `world.network.snapshot()` on every fixed tick.
  - Submits local keyboard controls (`WASD` / Arrow axes, `Space` dash bit `1`, `KeyR` rematch bit `2`) through `world.network.submitInput({ buttons, axes })` while online.
  - **Online mode (`session.online`)**: Drives every connected slot (`0..3`) strictly from authoritative `session.players` inputs, filling any unoccupied slots in 2-player or 3-player sessions with deterministic bots. Renders live `ONLINE <n>P`, `YOU: P<id>`, tick counter, and per-slot score HUD (`P0..P3`).
  - **Offline mode (`!session.online`)**: Local controls drive `rover_0` while three deterministic bots steer `rover_1..rover_3`.
  - Resolves deterministic beacon captures, respawns, dash bursts with cooldown bars, and a 240-tick round summary (`ARENA COMPLETE` with leader and total score).
- `replay.json`: 240-tick deterministic input replay covering movement, dashes, beacon captures, and round completion.

## Offline play and headless checks

Run from the `kardyn-engine/` repository root:

```sh
kardyn validate examples/relay-arena
kardyn test --headless examples/relay-arena/scene.toml --replay examples/relay-arena/replay.json
kardyn inspect examples/relay-arena/scene.toml --ticks 240 --replay examples/relay-arena/replay.json
kardyn run examples/relay-arena/scene.toml --window
```

## Four-player `kardyn host` room

Start a four-player authoritative input relay host on loopback (or a LAN IP for multi-machine sessions):

```sh
kardyn host examples/relay-arena --players 4 --ws 127.0.0.1:47718
```

`kardyn host` validates `examples/relay-arena`, binds UDP and WebSocket listeners using the fixed script session protocol (`0x4B444E01`), waits until all four player slots connect and echo their tokens, and broadcasts authoritative per-slot inputs at 30 Hz.

To verify a live four-player room without opening browser windows:

```sh
cargo test -p kardyn-cli --locked --test relay_arena
```

The integration test launches `kardyn host examples/relay-arena --players 4 --ws 127.0.0.1:0 --ticks 200`, connects four concurrent WebSocket clients, drives four independent `kardyn_runtime::Simulation` instances from the host's authoritative snapshots, and confirms that all four clients observe `online: true`, distinct `player_id` values (`0..3`), distinct rover motion, nonzero scores, and bit-identical converged rover positions and scores.

## Browser `?ws=` crossplay

Export and serve the browser bundle:

```sh
kardyn export --web examples/relay-arena/scene.toml --out dist/relay-arena-web
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist/relay-arena-web
```

Open four tabs (or four browsers on the same LAN using the host machine's IP address):

```text
http://127.0.0.1:8080/?ws=ws://127.0.0.1:47718&players=4
```

Each tab receives its own slot (`YOU: P0` through `YOU: P3`), submits keyboard controls over WebSocket, and advances identically from the host's input stream. Press `R` after `ARENA COMPLETE` to start a synchronized rematch. For 2-player or 3-player sessions, set `--players 2` or `--players 3` on `kardyn host` and match `&players=2` or `&players=3` in the URL; deterministic bots fill the remaining rover slots.

## Parity and benchmark regression checks

```sh
cargo test -p kardyn-cli --locked --test bench
node scripts/test-browser-parity.mjs
```
