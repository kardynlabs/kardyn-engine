# Upgrade to Kardyn v0.18.0

Kardyn v0.18.0 brings skeletal animation, inventory, combat, menus and scene changes to the browser player. Sparkshift Crystal Race now lets a browser player join a native host.

## Export an existing game

Extract the desktop archive. Run these commands from the extracted directory on Linux or macOS. On Windows, replace `./kardyn` with `.\kardyn.exe` and use `py` for Python if needed.

```sh
./kardyn export --web examples/animated-3d/scene.toml --out site
python3 -m http.server 8080 --bind 127.0.0.1 --directory site
```

Open [the local game](http://127.0.0.1:8080/). The arm switches from a wave to a salute at tick 120. The player tries WebGPU, WebGL and then Canvas. See the [browser guide](browser.md) for renderer selection, troubleshooting and supported features.

## Upgrade a deployed game

- Re-export to an empty directory with the new CLI. Publish the complete output together, including the JavaScript modules and assets. Serve both `.js` and `.mjs` as JavaScript.
- Keep the same origin and export path to retain access to existing browser saves. Back up important progress before changing hosts. Failed scene initialization discards staged settings and save writes.
- Check replays that use `world.rand()`. Browser draws now follow the native sequence for the same seed and draw order. Old browser recordings can diverge. Scene transitions start a new sequence from the destination seed plus the carried tick.
- Check collisions in each target browser. The JavaScript solver approximates native physics. For multiplayer, keep the authoritative simulation on one host.

## Play a browser against a desktop

Use matching desktop and wasm32 archives. Start the native host from the desktop archive, then serve the wasm32 archive's `web` directory from a second terminal. The [Sparkshift instructions](browser.md#sparkshift-crystal-race) include the commands and the local client URL.

The browser client uses WebSocket. Native clients use UDP. Both share the same race and reconnect slots. Keep the server on loopback or a trusted private network. The example has no account authentication or TLS. Normal scene exports start offline. The hosted Sparkshift maze remains a separate single-player game.
