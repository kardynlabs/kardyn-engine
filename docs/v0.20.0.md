# Upgrade to Kardyn v0.20.0

Kardyn v0.20.0 closes browser audio and physics parity gaps, brings `world.network` over WebSocket to standard browser exports via `kardyn host`, and ships [Signal Drift](signal-drift.md) as a three-scene vertical slice verified across desktop and web.

## Browser audio synthesis and physics joints

- Synthesized `frequency_hz` cues now render into cached mono PCM Web Audio buffers routed through the full browser mixer bus graph. Scenes such as `examples/soundcheck-2d/`, `examples/soundcheck-2d/profile.toml` and `examples/signal-drift/` now play tones in browsers without external audio files.
- `web/physics.mjs` adds 2D and 3D `revolute`, `fixed` and `distance` joint constraints. `examples/foundry-3d/scene.toml` now swings its pendulum through the sensor gate and passes its 240-tick checks in browser exports.

## Script-level browser multiplayer (`kardyn host` and `world.network`)

Start a native authoritative session server for TypeScript scripts over UDP and an opt-in WebSocket listener:

```sh
./kardyn host examples/signal-drift --ws 127.0.0.1:47718 --players 2
```

Open any standard `kardyn export --web` site with `?ws=ws://127.0.0.1:47718` (and optional `&players=2..8`) to automatically attach `world.network` and keep the live connection across scene transitions. Without `?ws=...`, exported games stay offline and open no sockets. Keep the WebSocket listener on loopback or a trusted private network.

## Signal Drift multi-scene vertical slice

Run the full workflow on `examples/signal-drift/` from the extracted v0.20.0 desktop archive (on Windows, use `.\kardyn.exe`):

```sh
./kardyn validate examples/signal-drift --json --affected-by shared.ts
./kardyn test --headless examples/signal-drift/scene.toml --replay examples/signal-drift/replay.json
./kardyn package examples/signal-drift --out dist/bundle --replay examples/signal-drift/replay.json --verify
./kardyn verify dist/bundle
./kardyn export --native examples/signal-drift --out dist/native --name signal-drift
./kardyn export --web examples/signal-drift --out dist/web
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist/web
```

See the [Signal Drift walkthrough](signal-drift.md) and [browser guide](browser.md) for details. Re-export existing web projects with `--force` to embed the updated browser modules.
