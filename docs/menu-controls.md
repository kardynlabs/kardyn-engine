# Native menu controls

`world.ui.setMenu(spec)` installs a retained native menu. It returns `false` for an invalid spec and keeps the current menu. Pass `null` to close. Install once on opening: replacing a menu resets focus and edited values. Poll `world.ui.menuAction()` in the fixed update; it returns at most one action for that tick or `null`. Consume each tick once.

The existing dark palette, button press timing, slider range and pause behavior remain the defaults. With `pause: true`, scripts and input still tick while world simulation pauses. Gameplay scripts must respect `world.isPaused()` as described in the architecture guide.

## Schema

`MenuSpec` has positive integer `width` and `height` in logical pixels, optional `pause` (default false), and a `root` widget. All widget objects reject unknown fields.

| Kind | Fields | Behavior |
| --- | --- | --- |
| `flex` | `children`, optional `row`, `gap`, `weights` | Column by default. Equal allocation or positive weights, one per child. Default gap 12. |
| `grid` | `columns`, `children`, optional `gap` | Row-major equal cells. Columns must be between 1 and child count. |
| `label` | `text`, optional `size` | Single line, default size 18, allowed 8 to 96. |
| `button` | `id`, `text` | Emits `press`. |
| `slider` | `id`, `text`, `value`, optional `step` | Integer percent from 0 to 100, step from 1 to 100, default 5. Emits `change`. |
| `toggle` | `id`, `text`, `value`, optional `onText`, `offText` | Boolean initial state. Emits `toggle`. |
| `choice` | `id`, `text`, `value`, `options` | Inline cyclic selection. Initial string must match an option value. Emits `select`. |
| `input` | `id`, `text`, `value`, optional `maxLength` | Single-line editable value. Emits `edit` and `submit`. |
| `scroll` | `height`, `child` | Vertical viewport with logical content height; clips descendants. |
| `panel` | `child`, optional `theme`, `disabled` | Theme and enabled-state scope without extra layout space. Default theme `dark`, disabled false. |

A choice option is `{ value: string, text: string }`. There must be 1 to 256 options with unique, nonblank values of at most 64 UTF-8 bytes and display text of at most 256 bytes. A single-option choice produces no action when activated. Selection actions carry the stable option value, independent of its display text.

Input `maxLength` defaults to 256 and accepts integers from 1 to 4096, counted in Unicode scalar values. Initial values must fit this limit and contain no control characters. Committed text filters control characters and truncates to the remaining capacity at character boundaries. Caret movement and deletion operate on Unicode scalar values, without splitting UTF-8 encodings; grapheme-cluster editing and selection are not supported. The default atlas displays unsupported glyphs as `?`, while values and events retain the original Unicode text.

Toggle `onText` and `offText` are optional state captions, rendered as `[ caption ]`, defaulting to `ON` and `OFF`. Each caption allows at most 16 UTF-8 bytes and no control characters.

IDs must be unique across the entire tree, nonblank and at most 64 UTF-8 bytes. Caption text is limited to 256 bytes. Trees allow at most 256 nodes and depth 12 (root depth 0), including panel and scroll scopes. Dimensions, gaps, weights, columns and font sizes use unsigned 16-bit integers; slider values and steps use unsigned 8-bit integers with the narrower ranges above. TypeScript uses `number`; runtime validation enforces integer bounds.

A root panel sets the outer menu background and accent. Themes are `dark`, `light` and `contrast`. A nested panel scopes its palette to descendant controls; each panel defaults to dark. `disabled: true` dims every descendant and excludes controls from focus, hits and actions. An inner panel cannot re-enable a disabled ancestor. Wrap an individual control to disable it without altering its schema.

## Input and layout

- Tab and Down move focus forward; Shift+Tab and Up move backward, wrapping in tree order and skipping labels and disabled controls. Both host `Shift` and physical `ShiftLeft`/`ShiftRight` codes work.
- Enter or Space activates buttons, flips toggles and advances choices.
- Left/Right adjusts sliders by their step, selects the previous/next choice with wraparound, or sets a toggle off/on. Unchanged values emit no action.
- `GamepadDPadUp`/`Down` move focus; `GamepadDPadLeft`/`Right` adjust values; `GamepadSouth` activates. These use the existing input/replay codes. Holding a code does not auto-repeat.
- A left pointer press focuses and activates the hit control. Sliders capture a drag and clamp to their range even outside the control, ending on release. Choice and toggle pointer holds produce one action per press.
- Text inputs consume committed host text, including spaces. Left/Right move the caret, Home/End jump to either end, Backspace/Delete remove the preceding/following character. Pointer activation places the caret at the end. Enter or GamepadSouth emits `submit`; edits emit `edit` with the complete value. An edit takes precedence if text and submission arrive in the same tick. When typing and changing focus in one tick, the original field receives the text. Navigation or a click can move focus, but a second control cannot also fire that tick.
- Wheel scrolling moves the deepest enabled hovered viewport, bubbling to its ancestor when it reaches an edge. Positive wheel deltas move upward; each unit moves 40 logical pixels. Keyboard and controller focus changes reveal controls through every scroll ancestor. Overflowing viewports reserve a narrow gutter with a clipped noninteractive position indicator. Short content fills the viewport without an indicator. Offscreen control portions cannot receive pointer hits. Scroll position survives menu serialization.
- Touch uses the existing captured primary menu pointer. Other contacts do not activate controls. Cancellation releases capture without another action. Button and toggle changes already emitted on touch-down are not rolled back by cancellation.

Layout uses `uiWidth`/`uiHeight` physical viewport axes, `uiScale` (DPI, clamped to 0.5 to 8), and physical `uiInsetLeft`, `uiInsetTop`, `uiInsetRight`, `uiInsetBottom`. Hosts synchronize these before updating and painting. Panels shrink to fit the available rectangle and retain a margin. Layout and hit testing share the same control bounds. Glyph geometry and texture coordinates clip together; all control primitives clip to their hit region and the viewport. A zero viewport or fully exhausted safe area has no controls. Label text clips rather than wrapping. Flex/grid gaps shrink with available space.

## Typed example

Use this script in a generated project. The repository also includes a runnable Soundcheck example under `examples/soundcheck-2d`.

```ts
import type { MenuSpec, WorldApi } from "./sdk/kardyn";

const settings: MenuSpec = {
  width: 480, height: 360, pause: true,
  root: {
    kind: "panel", theme: "contrast",
    child: { kind: "flex", children: [
      { kind: "label", text: "Settings", size: 24 },
      { kind: "toggle", id: "sound", text: "Sound", value: true },
      { kind: "choice", id: "quality", text: "Quality", value: "medium",
        options: [
          { value: "low", text: "Low" },
          { value: "medium", text: "Medium" },
          { value: "high", text: "High" }
        ] },
      { kind: "slider", id: "volume", text: "Volume", value: 70 },
      { kind: "button", id: "back", text: "Back" }
    ] }
  }
};
export function onInit(world: WorldApi) {
  world.assert(world.ui.setMenu(settings), "valid settings menu");
}

export function onFixedUpdate(world: WorldApi) {
  const action = world.ui.menuAction();
  if (action?.kind === "toggle" && action.id === "sound") {
    world.setAudioBusVolume("sfx", action.value ? 1 : 0);
  }
  if (action?.kind === "select" && action.id === "quality") {
    world.log("Selected quality " + action.value);
  }
  if (action?.kind === "change" && action.id === "volume") {
    world.setAudioBusVolume("master", action.value / 100);
  }
  if (action?.kind === "press" && action.id === "back") world.ui.setMenu(null);
}
```

Action union:

```ts
type MenuAction =
  | { kind: "press"; id: string }
  | { kind: "change"; id: string; value: number }
  | { kind: "toggle"; id: string; value: boolean }
  | { kind: "select"; id: string; value: string }
  | { kind: "edit"; id: string; value: string }
  | { kind: "submit"; id: string; value: string };
```

The native bridge serializes this union directly. No additional host or script binding is needed. Edited values persist inside the installed menu and survive menu serialization, but settings persistence and application belong to game code.

## Current limitations

Choices are inline selectors, without an expanding dropdown, popup or scroll list. Menus have no text selection, clipboard shortcuts, IME preedit display, touch swipe scrolling, custom palettes/fonts, automatic responsive breakpoints or minimum touch target enforcement. Very small layouts shrink and clip unless an explicit scroll container is provided. Focus follows tree order rather than spatial nearest-neighbor rules. There is no analog-stick navigation, auto-repeat, remapped action navigation, hover state, screen reader bridge, spoken label integration or per-option disabled state. High-contrast colors, visible focus, text state labels, keyboard access and disabled scopes provide the current accessibility support. Closing/back behavior belongs to game code. Native menus remain unavailable in the WASM host. Mobile integration and device validation are separate from the deterministic touch tests.
