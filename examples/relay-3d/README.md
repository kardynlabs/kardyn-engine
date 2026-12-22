# Relay 07

Time three shots to send the couriers across the deck. Press Space when the moving marker crosses the orange band. Hit the chest plate for 100 points, or 200 near the center. A miss costs 25. The round ends when all three couriers dock. Press F8 to try again.

The three white balls with cyan visors start on the left. Each chest hit releases one. Watch them go around the raised platform to the orange-edged pads on the right. The bay turns green when the last courier arrives.

Press P to pause. Drag the master volume slider or use Left and Right. Tab cycles through the slider, Resume and Reset sound. Enter activates the selected button. Press P again to resume.

On Linux or Windows with a compatible controller, use the south button to shoot and Start to pause or resume. A chest hit triggers a 100 ms pulse. Resuming saves the master volume for the next session. Tests and replays use isolated preferences. See [controls and preferences](../../docs/game-systems.md).

Run these commands in the unpacked native release or the repository root.

```sh
kardyn run examples/relay-3d/scene.toml --window
kardyn test --headless examples/relay-3d/scene.toml --replay examples/relay-3d/replay.json
kardyn video examples/relay-3d/scene.toml --replay examples/relay-3d/replay.json --ticks 600 --fps 30 --width 1280 --height 720 --out relay.mp4
```

The three Space presses land on ticks 45, 135 and 225. The replay checks that all three couriers arrive within 600 ticks. The native runtime tests also compare the routes and every position across two runs and check the elbow stays connected under load.

The [settings replay](replay-menu.json) pauses during the first delivery for 48 ticks. It lowers the volume by keyboard, drags the slider from 50% to 75% and resumes with Enter. Capture the paused game at tick 100 or run the full replay.

```sh
kardyn capture examples/relay-3d/scene.toml --replay examples/relay-3d/replay-menu.json --ticks 100 --width 1280 --height 720 --out settings.png
kardyn test --headless examples/relay-3d/scene.toml --replay examples/relay-3d/replay-menu.json
```

The [scene](scene.toml) suspends an eleven-body training rig from a cone joint. Swing-twist constraints connect its neck, spine, shoulders and hips. Hinges limit the elbows and knees. Shots apply momentum at the contact point.

The [script](script.ts) supplies sixteen walkable triangles around the reactor. Adjacent triangles share vertex indices. Each hit assigns a destination once. Rust finds the route, steers the couriers apart, sweeps their colliders and reports arrivals. A layer-filtered sphere query counts the couriers in the east bay.

This example requires native Jolt physics. The standalone web player does not implement these joints or navigation commands.
