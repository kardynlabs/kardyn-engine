# Controls, preferences and audio

These APIs are available starting in v0.10.0. See the [SDK types](../sdk/kardyn.d.ts) and [Relay 07](../examples/relay-3d/script.ts) for a working example.

## Named actions

Bind actions in each scene's `onInit`. Use the same digital names as the input log. Use `world.input.axis` separately for analog values.

```ts
export function onInit(world: WorldApi) {
  const key = world.settings.get("fireKey") ?? "Space";
  world.input.bindAction("fire", [key, "MouseLeft", "GamepadSouth"]);
}

export function onFixedUpdate(world: WorldApi) {
  if (world.input.wasActionPressed("fire")) {
    world.playSound("shot");
    world.input.rumble(0.35, 0.1);
  }
}
```

An action stays down while any bound button is held. Switching from keyboard to controller in a single tick keeps the action held. Check `isActionDown` for continuous input and `wasActionReleased` for the final release. Rebinding evaluates the current and previous tick with the new keys. An empty array removes the action.

A scene can bind 256 actions with up to 16 inputs each. Names and keys must be nonempty and at most 64 UTF-8 bytes. Invalid bindings return `false` and leave the old binding intact.

### Controller rumble

On Linux, interactive windows scan `/dev/input/js*` and prefer gamepads. Vibration requires a matching writable input event device with rumble support. On Windows, the engine uses one [XInput controller](input-profiles.md#native-controller-support) and drives both vibration motors. The latest pulse replaces any active pulse. Strength caps at 1 and duration at 5 seconds. Zero cancels, and negative or non-finite arguments are ignored. Unsupported devices, other platforms, tests and replays skip vibration.

For a hardware check, run `kardyn run examples/relay-3d/scene.toml --window`. Press the south button as the marker enters the orange band. A hit should produce a short pulse. Unplug the pad and continue with Space, then reconnect and try again after the next device scan.

## Player preferences

Save a preference when the player confirms a change. Read it at scene startup. Calling `world.settings.set("fireKey", "KeyJ")` stores a string. Call `bindAction` again to apply the new mapping immediately. A missing key returns `null`. Check the boolean result of `set` before showing a saved indicator.

Native projects store preferences under the initial save directory in `preferences/settings.json`. The default directory is `.kardyn-saves` beside the entry scene. A successful write replaces the file atomically. A failed write keeps the last value. Keys are 1 to 128 UTF-8 bytes, values up to 4096 bytes, and the whole JSON file up to 64 KiB. Loading a save slot leaves preferences alone. Linked scenes share preferences. Browser exports use local storage scoped to the export directory, and writes return `false` when storage is unavailable.

Native tests and replays start with empty in-memory preferences. New recordings include resolved action bindings alongside raw buttons so remapped controls replay correctly. Other preferences stay out of the log. Older logs use the bindings set by the scene.

## Music and spatial sound

See [native audio mixing](audio-mixing.md) for separate voice, ambience and UI levels, per-bus filters, shared effects and music crossfades.

```ts
world.playMusic("theme", 0.5, true, 1, 0.75);
world.playSoundAt("bell", [3, 1, 0], 1, 1, 20, 2);
// When leaving the room
world.stopMusic(0.4);
```

The theme fades in over 0.75 seconds. Stopping fades from the current gain over 0.4 seconds, even during fade-in. Starting a new track immediately replaces the previous track. Missing, non-positive or non-finite durations switch instantly. Native playback and stereo export time the linear ramp in output frames, independent of pitch, loop points and bus volume. Browser exports use Web Audio gain ramps.

The bell stays at full volume within two scene units of the camera. Its gain then falls quadratically to silence at 20 units. Panning follows the camera's right vector. An omitted radius or a radius outside `[0, maxDistance)` uses zero. Try the [Citadel sanctum](../examples/citadel-3d/level2.ts) for a complete scene.

Press F3 in a desktop window to inspect [frame times](frame-timing.md) while testing.
