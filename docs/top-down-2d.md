# Top-down 2D starter

Create and play Relay Garden, a small arena game built entirely from built-in primitives:

```sh
kardyn init relay-garden --template top-down-2d
cd relay-garden
kardyn run scene.toml --window
```

Move the green player with WASD or the arrow keys. Touch the golden spark to earn a point. The spark moves to the next relay station, following a fixed repeating route. The score appears at the top left. There are no downloaded assets or package installation steps.

The scene uses zero gravity, a fixed camera and four visible arena walls. Movement runs at four world units per second in the fixed update hook. Diagonal input is normalized so it has the same speed as movement along one axis. The script clamps the player's center to the inner wall edges minus its radius, preventing escape even during sustained input. Releasing the controls stops movement immediately.

`script.ts` contains movement, collection and the HUD. Change `SPEED`, `LIMIT_X`, `LIMIT_Y` and `STATIONS` to tune the game. If you resize the arena or player, update both the scene geometry and the script's limits. `scene.toml` defines the player, spark, walls, camera and colors. `sdk/kardyn.d.ts` and the strict `tsconfig.json` provide local TypeScript checking.

## Verification

From the generated directory:

```sh
kardyn test --headless scene.toml
kardyn inspect scene.toml --ticks 120
# With TypeScript installed:
tsc --project tsconfig.json
```

The headless test checks the boundary assertion and repeats the simulation to verify determinism. Without a replay, no movement keys are held and the score stays at zero. The [v0.19.0 development checkout](v0.19.0.md) writes `replay.json` automatically. With the published v0.18.0 CLI, save the following as `replay.json` in the project created above.

```json
{
  "scene": "relay-garden",
  "seed": 1,
  "fixed_dt": 0.016666668,
  "frames": [
    { "tick": 1, "keys_down": ["KeyD"] },
    { "tick": 31, "keys_down": ["ArrowUp"] },
    { "tick": 61, "keys_down": [] }
  ]
}
```

```sh
kardyn test --headless scene.toml --replay replay.json
kardyn inspect scene.toml --ticks 120 --replay replay.json
```

The route collects two sparks; the final HUD contains `Score: 2`. The replay's `scene` must match the scene name, which defaults to the directory name and can be set with `--name`.

## Options and existing projects

`--template top-down-2d` accepts `--mode 2d`, which is already the default. Combining it with `--mode 3d` fails before any project files are written. Unknown template names are rejected.

Without `--template`, `kardyn init` keeps its existing gravity-and-floor 2D starter. `kardyn init my-game --mode 3d` keeps the existing 3D starter.

Existing scaffold files are protected. Use `--force` to replace them with the selected starter. Back up gameplay edits before doing this. Other files in the directory are retained.
