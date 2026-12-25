# Input profiles

Named input profiles live in Rust's `InputState`. Each profile maps digital action names to OR-combined keyboard, mouse, and controller buttons. The initial profile is `default`. Existing `bindAction` calls edit the active profile; existing raw keyboard, mouse, axis, action, and rumble APIs remain available.

## Scripting API

```ts
import type { InputBindings } from "kardyn";

// These methods are available on world.input.
interface ProfileMethods {
  defineProfile(name: string, bindings: InputBindings): boolean;
  switchProfile(name: string): boolean;
  rebindProfile(profile: string, action: string, keys: string[]): boolean;
  activeProfile(): string;
  profiles(): string[]; // sorted names
  exportProfiles(): string;
  importProfiles(json: string): boolean;
}
```

The declarations above show signatures; the complete runnable script below uses them. `defineProfile` replaces the entire named map. `rebindProfile` changes one action in an existing profile; `[]` removes that action. `switchProfile` replaces the complete active map immediately. Undefined actions are up, with no edges. Inactive edits do not affect live controls. Unknown profiles return `false`.

Updates validate completely before mutation. Limits are 16 profiles, 256 actions per profile, 16 keys per action, and 64 UTF-8 bytes per name/key. Profile names must contain a non-whitespace character and no control characters. Action and key names must be nonempty. Empty key lists are allowed only for removal through `bindAction` or `rebindProfile`; omit unbound actions in complete profile maps. Names remain case sensitive. Invalid maps or imports return `false` without changing bindings, active profile, or edge state. The native scripting bridge can throw on incorrectly typed arguments, as with the existing input methods.

## A complete keyboard, mouse, and controller example

Place this in a scene's `game.ts` script. It needs no entities. Call `remapJump(world, "KeyJ")` from your settings interface to change and persist a binding.

```ts
import type { WorldApi } from "kardyn";

const preferenceKey = "inputProfiles.v1";

export function onInit(world: WorldApi) {
  world.assert(world.input.defineProfile("standard", {
    jump: ["Space", "GamepadSouth"],
    fire: ["MouseLeft", "GamepadRB"],
    pause: ["Escape", "GamepadStart"],
  }), "define standard controls");
  world.assert(world.input.defineProfile("left-handed", {
    jump: ["Enter", "GamepadSouth"],
    fire: ["MouseRight", "GamepadRB"],
    pause: ["Escape", "GamepadStart"],
  }), "define alternate controls");
  world.input.switchProfile("standard");
  const saved = world.settings.get(preferenceKey);
  if (saved !== null && !world.input.importProfiles(saved)) {
    world.log("Saved controls are invalid; using standard controls");
  }
}

export function remapJump(world: WorldApi, key: string): boolean {
  if (!world.input.rebindProfile(world.input.activeProfile(), "jump", [key, "GamepadSouth"])) {
    return false;
  }
  // A failed disk write returns false. The live remap is still applied.
  return world.settings.set(preferenceKey, world.input.exportProfiles());
}

export function onFixedUpdate(world: WorldApi) {
  if (world.input.wasKeyPressed("F2")) {
    const next = world.input.activeProfile() === "standard" ? "left-handed" : "standard";
    world.input.switchProfile(next);
    if (!world.settings.set(preferenceKey, world.input.exportProfiles())) {
      world.log("Could not persist controls");
    }
  }
  if (world.input.wasActionPressed("jump")) world.log("jump");
  if (world.input.isActionDown("fire")) world.log("fire held");
  if (world.input.wasActionReleased("fire")) world.log("fire released");
}
```

`MouseLeft`, `MouseRight`, and `MouseMiddle` are binding names. Lowercase mouse aliases apply to the raw mouse-query methods only. Controller buttons are `GamepadSouth`, `GamepadEast`, `GamepadWest`, `GamepadNorth`, `GamepadLB`, `GamepadRB`, `GamepadBack`, `GamepadStart`, `GamepadHome`, `GamepadL3`, `GamepadR3`, and `GamepadDPadLeft/Right/Up/Down`.

## Held buttons and ticks

Actions aggregate all bound devices. Holding Space then pressing the mapped controller button does not produce a second press. Releasing one device while another bound device remains held does not release the action.

A changed active binding resynchronizes that action's edges for the remainder of the current tick: `isActionDown` immediately reflects the new map, while `wasActionPressed` and `wasActionReleased` return false. A newly mapped, already held key cannot fabricate a press, including when it was first pressed on the current tick. Removed actions immediately become up. Gameplay that caches its own held flags should refresh from `isActionDown` after editing controls. Unchanged bindings preserve genuine physical edges. The following simulation tick resumes ordinary edge detection. Raw key/mouse edges are unaffected. Disconnecting a controller releases its actions on the next input tick, unless another mapped device still holds them.

## Persistence and replay

Exports are versioned JSON containing only the active profile name and all profile maps:

```json
{"version":1,"active":"standard","profiles":{"default":{},"standard":{"jump":["Space","GamepadSouth"]}}}
```

`InputProfiles` describes this document in Rust (`kardyn_core::input::InputProfiles`) and TypeScript. Import atomically replaces all profiles and requires a supported version, valid maps, and an existing active profile. It rejects unknown document fields and inputs larger than 32 MiB. This bound accommodates the maximum valid profile set even with JSON-escaped names. Full-map scripting definitions accept JSON up to 2 MiB.

Persistence is explicit. Settings remain separate from save slots and are isolated for replays/tests by the existing runtime. A settings value is limited to 4096 bytes and the full settings file to 64 KiB; check `settings.set`'s return value. Larger profile sets can be exported to application-managed storage and later passed to `importProfiles`. InputState itself does not read files or automatically overwrite local preferences. Scene recreation starts with `default`; restore the exported document in `onInit`. Script hot reload retains the existing input state, subject to the script's initialization code.

Replay logs continue storing sparse resolved action-map changes, without copying profile names, inactive maps, or unrelated settings into shared logs. Legacy input logs and `bindAction` scripts remain supported. Profile metadata itself is a preference rather than replay state: scripts that need reproducible profile-switch logic should define their profiles deterministically during initialization.

## Native controller support

Linux reads nonblocking `/dev/input/js*` events, prefers joystick/gamepad devices over mouse-like devices, and retries discovery every two seconds when disconnected. Partial events survive polling boundaries; interrupted reads retry. Unplug clears buttons, axes, buffered bytes, and the rumble worker. Reconnecting starts with clean device state. The poller currently selects one controller and uses the existing conventional Xbox-style Linux joystick button/axis layout; arbitrary controller layouts and simultaneous multiple pads are not mapped.

Windows uses the system XInput 9.1.0 backend, available on Windows Vista and later, with no controller redistributable required. It selects the first connected XInput slot (0 through 3), retains that controller while connected, and retries discovery every two seconds after disconnection. Unplug clears all buttons and axes before another controller is selected. Standard Xbox buttons, shoulders, stick clicks, Start/Back, and D-pad use the same names as Linux. The standard XInput API does not expose the Guide button (`GamepadHome`). DirectInput-only devices are not supported by this backend.

Windows stick axes use the Linux normalized convention: X is positive right, Y is positive up, values are clamped to [-1, 1], and magnitudes below 0.15 become zero. Triggers are independent [0, 1] axes. Rumble uses both motors at the requested strength, replaces an active pulse, and stops on expiry, explicit zero strength/duration, disconnect, or poller teardown. As on Linux, nonfinite/negative requests are ignored, strength is capped at 1, and duration at five seconds. Rumble runs on a worker so its deadline does not depend on further window polling; device/driver support still determines whether it is felt.

macOS uses the native `IOKit` HID and `CoreFoundation` frameworks with no extra dependencies. It discovers GamePad and Joystick devices, polls standard HID buttons, Consumer Home/Back buttons, 8-way and 4-way hat switches, explicit D-pad usages, normalized sticks (with the same 0.15 deadzone and upward-positive Y convention as Linux and Windows), and analog triggers in `[0, 1]`. Disconnection clears all buttons and axes and retries discovery every two seconds. Force-feedback rumble on macOS remains a safe no-op.

Other desktop platforms currently have a no-op controller backend. Hardware-independent keyboard and mouse profiles still work there.

Profiles cover digital actions. Existing analog axes (`gamepad_lx/ly/rx/ry/lt/rt`, virtual `horizontal`/`vertical`, and host-specific axes) retain their existing behavior and are not rebound by a profile.
