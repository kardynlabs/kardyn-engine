# Relay Arena

A four-rover 2D relay beacon arena built for deterministic offline play, four-player `kardyn host` rooms, and browser WebSocket crossplay.

- `scene.toml`: Bounded 2D arena with four distinct rovers (`rover_0` cyan, `rover_1` amber, `rover_2` magenta, `rover_3` lime), three active energy beacons (`beacon_0`, `beacon_1`, `beacon_2`), and synthesized `frequency_hz` audio cues (`capture`, `dash`, `round_end`).
- `script.ts`: Strict TypeScript game loop reading `world.network.snapshot()` every fixed tick, submitting local controls (`WASD`/Arrows axes, `Space` dash bit `1`, `KeyR` rematch bit `2`) via `world.network.submitInput()`, and deterministically driving connected slots `0..3` with bots filling any unoccupied slots.
- `replay.json`: 240-tick deterministic replay covering movement, dashes, beacon captures, and round completion (`ARENA COMPLETE`).

## Offline play and headless verification

From the repository root:

```sh
kardyn validate examples/relay-arena
kardyn test --headless examples/relay-arena/scene.toml --replay examples/relay-arena/replay.json
kardyn inspect examples/relay-arena/scene.toml --ticks 240 --replay examples/relay-arena/replay.json
kardyn run examples/relay-arena/scene.toml --window
```

## Four-player `kardyn host` and browser `?ws=` play

Start an authoritative four-player relay host:

```sh
kardyn host examples/relay-arena --players 4 --ws 127.0.0.1:47718
```

Export and serve the browser bundle:

```sh
kardyn export --web examples/relay-arena/scene.toml --out dist/relay-arena-web
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist/relay-arena-web
```

Open four browser tabs (or LAN browsers using the host LAN IP) at:

```text
http://127.0.0.1:8080/?ws=ws://127.0.0.1:47718&players=4
```

For two-player or three-player matches, launch `kardyn host` with `--players 2` or `--players 3` and match `&players=2` or `&players=3` in the browser URL. Deterministic bots automatically drive unoccupied rover slots up to four.
