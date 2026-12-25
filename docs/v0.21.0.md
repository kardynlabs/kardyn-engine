# Kardyn v0.21.0

Kardyn v0.21.0 closes the remaining desktop and browser Track 4 roadmap gaps across native controller support, browser audio streaming, and multi-client scripted multiplayer.

## Highlights

- **macOS controller backend.** Adds native non-blocking IOKit HID gamepad polling on macOS (`crates/kardyn-render/src/gamepad/macos.rs`) with zero extra dependencies. Maps standard HID GamePad and Joystick buttons, Consumer Home/Back, 8-way and 4-way hat switches, explicit D-pad usages, analog sticks (0.15 deadzone and upward-positive Y matching Linux and Windows), analog triggers in `[0, 1]`, and clean hot-unplug recovery. Force-feedback rumble on macOS remains a safe no-op.
- **Browser PCM WAV audio streaming.** Supports `stream = true` uncompressed 8-bit and 16-bit mono/stereo PCM RIFF WAV clips in web exports via `web/audio_stream.mjs`. Uses bounded HTTP `206 Partial Content` Range requests (4 KiB header probe, 8,192-frame chunks, 3-chunk lookahead) with sequential `200 OK` streaming fallback, gapless looping, `syncTime` seeks, `AbortController` cleanup, and full Web Audio bus, filter, aux, spatial, and music transition routing.
- **Multi-client scripted arena (`examples/relay-arena/`).** Ships a 2-to-4 player scripted relay arena that runs offline with deterministic bots (240-tick `replay.json`) and online over `kardyn host --players 4 --ws ...` with native and browser `?ws=` clients, verified for 4-client bit-identical WebSocket convergence and 240-tick native-to-browser parity.

## Upgrading from v0.20.0

- Scene TOML, replay JSON, save slots, and TypeScript SDK declarations remain compatible with v0.20.0 projects.
- Re-export web projects with the v0.21.0 CLI to include `audio_stream.mjs` and enable `stream = true` PCM WAV streaming in browser builds.

## Guides and checks

- [Relay Arena walkthrough](relay-arena.md)
- [Input profiles and native controller support](input-profiles.md#native-controller-support)
- [Audio streaming](audio-streaming.md)
- [Browser player](browser.md)
