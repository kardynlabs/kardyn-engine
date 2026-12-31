# Browser player

Use the desktop archive for the version you plan to ship. Use the [packaging checks](v0.27.0.md) to test the CLI with sample games, then run your own export in each supported browser. The CLI embeds the browser modules at build time. Rebuild it after editing files under `web/` in a source checkout.

## Export and play

Run from the extracted desktop archive. Use a new output directory for each export. On Windows, use `.\kardyn.exe` and replace `python3` with `py` if needed. In a source checkout, replace `./kardyn` with `cargo run --locked -p kardyn-cli --bin kardyn --`.

```sh
./kardyn export --web examples/animated-3d/scene.toml --out out/arm
python3 -m http.server 8080 --bind 127.0.0.1 --directory out/arm
```

Open [the exported scene](http://127.0.0.1:8080/). The arm waves and changes to a salute at tick 120. Files under `assets/` include resolved scenes, meshes, textures, audio clips and JavaScript compiled from the project's TypeScript. Serve the whole directory over HTTP or HTTPS with JavaScript MIME types for both `.js` and `.mjs`. Direct file URLs can block module loading.

For 3D meshes the player tries WebGPU, WebGL and then Canvas. If the WebGL context is lost, the player continues with Canvas. Restart the scene to retry the preferred renderer. Append `?renderer=webgl` to skip WebGPU or `?renderer=canvas` to force the software projection path. Check `document.querySelector("#viewport").dataset.renderer` for the selected backend. The HUD, 2D sprites, tilemaps, menus and debug overlay use Canvas. A scene without meshes can report Canvas even when a GPU is available. The WebGPU path needs a secure context such as localhost or HTTPS.

## Re-export Relay Garden

Follow the [Relay Garden walkthrough](v0.19.0.md#verify-relay-garden-end-to-end) for a fresh project, replay, verified package and desktop executable. From the project directory, `validate`, `package` and `export` accept both `.` and `scene.toml`. Use the exact path for a JSON scene.

```sh
"$KARDYN" validate . --json
"$KARDYN" export --web . --out ../dist/web --force
```

Set `KARDYN` to the absolute path of the CLI as in the walkthrough. Without `--force` a non-empty site directory is protected. With it, a successful export replaces the whole site, so use a dedicated destination. The exporter checks scene and prefab assets, glTF resources and script imports, and copies declared fonts into `assets/`. A missing file, invalid scene, import failure or generated filename collision leaves the previous site intact. Follow the [dependency diagnostics](project-validation.md) to find the scene, instance, field or import that needs repair.

## What to test

- **Animation.** The player samples glTF clips and performs skinning on the CPU. It exposes state machines, blends, layers, root motion, events and IK. Check deformation and bone attachments on each target rig. Native materials, lighting and post-processing can look different.
- **Movement.** Use `platformer-2d` for controller and pickup checks, `stack-3d` for contacts, `foundry-3d` for `revolute` and `fixed` pendulum joints and `fps-3d` for shots and momentum transfer. Browser physics runs in JavaScript with `revolute`, `fixed` and `distance` constraints. Mesh colliders use bounds, continuous collision detection uses bounded substeps, and contact points, trajectories and resting positions can differ from Box2D and Jolt. Keep authoritative simulation on one host.
- **Gameplay.** Components, events, pools, inventory, abilities, melee, NPCs and navigation run through the scene's world API. Check the return value when configuring a subsystem. Configure navigation before enabling an NPC. Advanced native particle emitters and the native decal pass remain outside this player.
- **Seeded replays.** The destination starts its random sequence from its own seed plus the carried tick. Native and browser `world.rand()` draws match when both consume the same number of samples in the same order. Differences in contacts or particle effects can change that order.
- **Script state.** Scripts in a scene share imported helpers. Changing scenes or restarting creates fresh module state. Use world state to carry values between scenes. Serve `script_loader.js` alongside `kardyn.js`. Scenes with imports use a hidden same-origin frame for their module graph. The headless Node comparison suite needs Node 22.15 or later.
- **Scene changes.** Declare destinations in `scene.scenes`. `preloadScene` fetches one exported JSON descriptor. Meshes, images, sounds and scripts load on activation. The new scene receives the tick, held keys, world state, named inventories and marked roots with their components before its initialization hooks run. Held buttons do not generate a second press, and editor-captured controls stay hidden until released. A change requested in `onInit` waits for the first fixed tick to finish. A failed load keeps the old scene active. The player stages slot and preference writes during synchronous `onInit` hooks. Later hooks can read them. A failed hook discards the writes. If the browser rejects a write during commit, the player tries to restore the previous values. Storage across multiple keys is not atomic across crashes or concurrent tabs.
- **Data.** Preferences and save slots use browser storage scoped by origin and export directory. Moving a site to a different path creates a separate namespace. Check save results and slot status. A browser can deny or clear storage. A host with no storage API has only an in-memory slot fallback.
- **Menus and sound.** Export `examples/soundcheck-2d/profile.toml` or `examples/signal-drift/scene.toml` for text input, localization, menus and preferences. Navigate with Tab, arrows or a supported gamepad, use Enter or NumpadEnter to activate, or tap a control. Interact with the page to unlock audio. The mixer plays file-backed clips, synthesized `frequency_hz` cues and opt-in `stream = true` PCM WAV tracks (over bounded HTTP Range requests via `audio_stream.mjs`) through Web Audio. The room effect differs from the native mixer.

## Sparkshift Crystal Race

This is a separate two-player example. The published single-player maze demo stays independent. In the extracted desktop archive, run a native host with the WebSocket listener enabled. On Windows use `.\examples\sparkshift\sparkshift.exe`. In a source checkout, replace the executable with `cargo run --locked -p kardyn-runtime --example sparkshift --`.

```sh
./examples/sparkshift/sparkshift host --ws 127.0.0.1:47718
```

In another terminal, serve the browser client from the root of the matching extracted wasm32 archive or the same source checkout.

```sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory web
```

Open [the race client](http://127.0.0.1:8000/sparkshift.html?ws=ws://127.0.0.1:47718). Steer with WASD or the arrows, vote for a rematch with Enter and toggle network stats with F3. For a windowless server, replace the host arguments with `server 127.0.0.1:47717 --ws 127.0.0.1:47718` and join the other slot with a native client or bot.

The native server owns the race state. UDP and WebSocket clients share player slots and reconnect reservations. The WebSocket listener is opt-in. Keep it on loopback or a trusted private network. The example provides no TLS, user accounts or public matchmaking. A normal scene export starts offline.

## Hosted script sessions

Standard browser exports can also attach `world.network` directly to a native host over WebSocket:

```sh
kardyn host examples/signal-drift --ws 127.0.0.1:47718 --players 2
kardyn host examples/relay-arena --ws 127.0.0.1:47718 --players 4
```

See the [Relay Arena walkthrough](relay-arena.md) for a four-player scripted arena with offline bots and live `kardyn host` synchronization.

Open an exported scene with `?ws=ws://127.0.0.1:47718` (and optional `&players=2..8`) to automatically connect `KardynNetClient` and carry the live session across scene transitions. Without `?ws=...`, exported scenes stay offline with zero network connections. Custom hosts can still call `player.gameplay.attachNetwork(createWorldNetworkAdapter(client))` from `net.mjs` and advance the client once per simulation tick.

## Regression checks

Run from the source checkout with Node 22 or newer and the native Rust build prerequisites. Run each command to completion before starting the next.

```sh
cargo build --locked -p kardyn-cli
cargo build --locked -p kardyn-runtime --example sparkshift
node --test web/tests/*.test.mjs
node scripts/test-browser-parity.mjs
```

The web suite runs a local race between a native UDP bot and a JavaScript WebSocket client. The comparison script exports eight scenes, runs each twice in JavaScript and checks every tick for repeatability and finite values. It compares native snapshots at tick 120, with additional checks at tick 180 for the animated arm and tick 210 for the platformer. It checks export hashes, seeded draws, replay input, entity names, HUD text, world state, animation and per-actor position and velocity tolerances. A fresh Relay Garden project uses the generated replay with `KeyD` and `ArrowUp`. Both players must show `Score: 2` at tick 120. A separate Citadel transition checks the carried tick, relic ownership and components.

Automated checks use simulated Canvas. Physical GPU rendering was verified on AMD RDNA 2 (Chrome WebGPU and WebGL) and Apple M3 Pro (Chrome and Safari 26.6.2 WebGPU and WebGL), alongside Firefox Canvas fallback, Safari file-backed WAV decoding and separate-machine Linux-to-macOS Sparkshift crossplay over Tailscale. Audible speaker checks, graphical Firefox hardware WebGL and mobile browser verification remain open. Browser physics remains an approximation.
