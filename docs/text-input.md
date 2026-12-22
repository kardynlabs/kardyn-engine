# Desktop committed text input

Native menu input fields receive committed Unicode text from winit keyboard text and IME commit events. Capture is enabled only while the application window and an enabled menu input field have focus. Preedit composition stays outside simulation state and recordings. While composition is active, keyboard text is ignored; winit supplies the final commit. Key repeat can append text, while menu control keys retain tick-based edge detection.

The window buffer retains text across render frames with no simulation step, then drains it into one fixed tick. Catch-up ticks receive empty text. Focus loss, focus leaving the text field, reset and free-camera mode discard pending text. IME is enabled only for focused text fields. Control and Super keyboard shortcuts do not insert text or trigger plain menu editing commands; Control+Alt text remains available for AltGr layouts. Native reset, debug and Escape-to-close shortcuts also require no Control or Super shortcut chord. IME enablement alone does not suppress keyboard text: X11 can deliver ordinary text with the IME enabled. Preedit and commit events remain authoritative for composition.

`InputState::text_input() -> &str` exposes only the current tick's committed text. Existing `advance` and `advance_full` methods clear it. Hosts may call `set_text_input` after advancing, or use `Simulation::step_once_with_text_input`. The runtime accepts text only when `Menu::accepts_text()` is true. After menu processing it masks gameplay key, action, motion, scroll and axis queries while editing, preserving physical key history for menu edge detection. Keys and buttons consumed while editing stay captured until release, so moving focus to a button cannot activate a held gameplay action or produce a gameplay release edge. The runtime calls `prepare_gameplay_input` after menu processing to select this separate gameplay history; menu processing continues to use physical key history after each advance. Display metrics and safe-area insets remain available to menus opened during scripts. Native reset, debug and Escape-to-close shortcuts are suppressed while editing.

Each native buffer and each tick accepts at most 4096 UTF-8 bytes. Truncation respects code point boundaries and removes control characters. Fields apply their own character limit. This supports committed single-line input; clipboard access, preedit rendering, selection, platform text services and mobile/web text entry are outside this pipeline.

## Recording and replay

`InputLog` adds an optional sparse `text` map from exact simulation tick to committed string:

```json
{
  "scene": "example",
  "seed": 1,
  "fixed_dt": 0.016666668,
  "frames": [],
  "text": { "3": "é漢🙂", "4": "é漢🙂" }
}
```

Identical commits at consecutive ticks are distinct events. Missing ticks produce empty text, irrespective of the active held-key keyframe. Older logs default to an empty text map and empty maps are omitted when serialized. Text is accepted and recorded only for a focused enabled field. Typing outside fields and IME preedit text are discarded. Text intentionally entered into a field is present in its recording; recordings are not suitable for secret entry.

## Verification

Core tests cover control filtering, Unicode bounds, old log defaults, exact-tick samples, identical consecutive commits, tick clearing and physical edge preservation under gameplay masking. Native protocol and scheduler tests cover key text, IME composition and commit, modifier filtering, zero-step buffering, catch-up tick draining, focus-loss clearing and the pending buffer bound. Runtime tests cover focused-field recording, rejection of unrelated text, Unicode replay equivalence, gameplay suppression, a held Tab across two ticks, and captured controls across a transition from an input to a button, including replay. Protocol tests also cover IME disable/re-enable and shortcut control filtering with AltGr preserved.

The regular tests exercise the protocol adapter and fixed-step path without opening an OS window. Their IME events and Unicode commits are synthetic.

The opt-in Linux test `text_input_isolated_x11_keyboard_transport` opens a native winit window and uses xdotool to send repeated ASCII characters and Control+R. The window and X11 event delivery are real. The injected keys are synthetic. Run on a dedicated Xvfb display only. The ignored test checks that `DISPLAY` and `KARDYN_ISOLATED_X11_DISPLAY` match.

A separate Linux check used IBus XIM with Cangjie 3 in a private Xvfb session. The listener profile recorded a single committed `日` without the composition keystrokes. Headless replay restored that exact field value. The default [font atlas](architecture.md#native-hud-fonts) displays this character as `?`. This check covers X11 only. Candidate selection, keyboard layout switching, Wayland and other desktop input services still need verification.
