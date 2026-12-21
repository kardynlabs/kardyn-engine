# Beacon 03

Sprint down the dark lane and jump the orange hurdle. Try the stairs on the left, dodge sideways and circle the beacon with target lock on. Back up to a wall or turn beside the striped barrier to test camera clearance.

Run from the unpacked v0.11.0 native archive or the repository root. For a source checkout, build with `cargo build --locked -p kardyn-cli --bin kardyn` and use `target/debug/kardyn` in place of `./kardyn`. On Windows use `.\kardyn.exe`.

```sh
./kardyn run examples/third-person-3d/scene.toml --window
./kardyn test --headless examples/third-person-3d/scene.toml --replay examples/third-person-3d/replay.json
./kardyn test --headless examples/third-person-3d/scene.toml --replay examples/third-person-3d/combat.json
```

| Action | Keyboard and mouse | Linux gamepad |
| --- | --- | --- |
| Move | WASD or arrow keys | Left stick or D-pad |
| Orbit | Click in the window, then move the mouse | Right stick |
| Zoom | Scroll wheel | |
| Sprint | Hold Shift | Left bumper |
| Jump | Space | South button |
| Dodge | Q | East button |
| Arm or rearm drone | F | North button |
| Strike | J or left click | West button |
| Toggle beacon or drone lock | E | Right bumper |
| Reset or exit | F8 or Escape | |

## Training drill

Jump the hurdle and face the hovering drone to the right of the beacon. Press F within 3.2 units to arm it. The camera swings to the side. Hold W to close the gap and press J within 1.45 units. Each punch knocks the drone back, so step in again before the next attack. Three hits clear the drill. Press F near the drone to repeat it.

The [combat replay](combat.json) lands strikes on ticks 139, 172 and 205. The [movement replay](replay.json) covers the course without arming the drone. See [character interaction and melee](../../docs/combat.md) for targeting, attack timing and damage.

## Signal Duel

Run the second scene for a side-view fight on a rooftop. Both fighters have three health points. Move toward the red sentry to draw it off patrol. When the sentry glows and the warning tone sounds, roll backward. Close the gap during recovery and strike.

```sh
./kardyn run examples/third-person-3d/duel.toml --window
./kardyn test --headless examples/third-person-3d/duel.toml --replay examples/third-person-3d/duel.json
```

| Action | Keyboard and mouse | Linux gamepad |
| --- | --- | --- |
| Move | A or D | Left stick |
| Roll away | A and Q | Left and East button |
| Strike | J or left click | West button |
| Rematch | F8 | |

The [duel replay](duel.json) shows a counterattack, an evade and a final knockdown. The [script](duel.ts) uses the native [NPC controller](../../docs/npcs.md) for the sentry. Both characters use the same rig with additional flinch and knockdown clips.

## Animation

The [scene](scene.toml) declares six states for the original [courier rig](assets/courier.glb). The strike plays through windup, contact and recovery. A trail follows the right fist until recovery starts. A dodge takes priority over a jump. Grounded travel switches to a run at 4.5 units per second and returns to idle below 0.1. The HUD shows attack timing, movement state or CONTACT on a wall hit.

See [animation state machines](../../docs/animation.md) to use different clips or define a one-shot action.

## Reuse the controls

Use a root entity with a solid kinematic body and an upright capsule. Put a mesh on that entity or attach visuals as children. The [script](script.ts) selects the bindings and target. The Rust runtime handles movement, facing and camera placement.

```ts
import type { WorldApi } from "../../sdk/kardyn";

export function onFixedUpdate(w: WorldApi) {
  w.orbitCamera("courier", {
    height: 1.12,
    lookX: w.input.axis("lookX"),
    lookY: w.input.axis("lookY"),
  });
  const motion = w.moveThirdPerson("courier", {
    forward: w.input.axis("vertical"),
    right: w.input.axis("horizontal"),
    jump: w.input.isKeyDown("Space"),
  });
  if (motion?.hitWall) w.ui.text(0.5, 0.1, "Blocked", 1, [1, 1, 1, 1], "center");
}
```

Call each helper once per fixed tick. Request the camera first so movement uses the current heading. Both helpers require native 3D. They return `null` on unsupported hosts, unknown subjects or invalid numeric settings. The standalone web player lacks Jolt. The example uses desktop bindings.

### Movement with or without an orbit camera

Omit the camera call for a fixed view. The motor uses the active camera heading unless you supply `yaw` in radians. Zero faces negative Z. Positive yaw turns right. Analog values below full travel preserve their magnitude and diagonals stay within the speed limit.

- Walk and sprint default to 4 and 7 units per second. Acceleration and braking default to 32 units per second squared. Turning is limited to 12 radians per second. Set `turnSpeed` to zero to control rotation separately.
- Jump speed defaults to 6 units per second. The course uses 7. Gravity defaults to the scene's downward acceleration. The default step height is 0.3 units and the maximum slope is 45 degrees.
- Jump and dodge require a new press on the ground. Jump takes priority. A dodge holds the starting direction, or camera forward at rest, at 10 units per second for 0.18 seconds. The 0.6 second cooldown starts on the press. A wall stops the dodge.
- Read `velocity` for actual motion after collisions, plus `grounded`, `dodging`, `hitWall` and `hitCeiling`. A second move on the same character in one tick returns `null`. Teleporting with `setPosition` clears momentum.

### Orbit without a character

Follow any named entity, including a vehicle or an empty marker. Call `orbitCamera` in `onInit` for the initial view and in `onFixedUpdate` to keep following. A later `setCamera` takes over immediately.

- Set absolute `yaw` and `pitch` or pass per-tick `lookX` and `lookY` deltas in radians. Positive pitch looks down. Pitch stays within 1.45 radians of horizontal.
- By default the eye sits 4.5 units from a pivot 0.55 units above the subject. Raise `height` above the head to see a target past a tall character. Set `response` to zero to snap or use a positive smoothing rate in inverse seconds. The default is 14.
- A sphere of radius 0.22 sweeps from the pivot after physics. Solid geometry retracts the camera immediately. It eases out once clear. The query skips the subject and triggers. Set `layers` to a collision bitmask or zero to disable obstruction checks.
- Pass a name as `lockTarget` each tick to face it while strafing. The game decides which targets qualify. Pass `null` to release. A missing target or one directly above the pivot also returns to free orbit. Read `locked`, `yaw` and `pitch` from the result.
- Set `lockYawOffset` in radians to move the camera around a locked subject. Pass the returned `targetYaw` as movement yaw to keep forward movement aimed at the target even from a side view.

See the [SDK types](../../sdk/kardyn.d.ts) for the full options.
