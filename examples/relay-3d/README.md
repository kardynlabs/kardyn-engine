# Relay 07

Time three shots to send the couriers across the deck. Press Space when the moving marker crosses the orange band. Hit the chest plate for 100 points, or 200 near the center. A miss costs 25. The round ends when all three couriers dock. Press F8 to try again.

Run these commands in the unpacked native release or the repository root.

```sh
kardyn run examples/relay-3d/scene.toml --window
kardyn test --headless examples/relay-3d/scene.toml --replay examples/relay-3d/replay.json
kardyn video examples/relay-3d/scene.toml --replay examples/relay-3d/replay.json --ticks 600 --fps 30 --width 1280 --height 720 --out relay.mp4
```

The three Space presses land on ticks 45, 135 and 225. The replay checks that all three couriers arrive within 600 ticks. The native runtime tests also compare the routes and every position across two runs and check the elbow stays connected under load.

The [scene](scene.toml) suspends an eleven-body training rig from a cone joint. Swing-twist constraints connect its neck, spine, shoulders and hips. Hinges limit the elbows and knees. Shots apply momentum at the contact point.

The [script](script.ts) supplies sixteen walkable triangles around the reactor. Adjacent triangles share vertex indices. Each hit assigns a destination once. Rust finds the route, steers the couriers apart, sweeps their colliders and reports arrivals. A layer-filtered sphere query counts the couriers in the east bay.

This example requires native Jolt physics. The standalone web player does not implement these joints or navigation commands.
