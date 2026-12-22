# Soundcheck

A native settings menu with three mixer levels, a preview toggle and a tone selector. The menu pauses gameplay while the ordinary HUD and input continue to update. The scene synthesizes both sounds locally.

From the engine checkout, run the development build.

```sh
cargo run --locked -p kardyn-cli --bin kardyn -- run examples/soundcheck-2d/scene.toml --window
```

Use Tab or Up and Down to move focus. Press Left or Right to adjust a level or choose a tone. Enter and Space activate controls. On a supported Linux controller, use the D-pad and South. You can also click or drag the sliders.

- **Apply** saves all five settings. If writing fails, the menu stays open with the edited values so you can retry.
- **Reset** previews the defaults. Choose Apply to save them.
- **Cancel** restores the last saved mix. P or controller Start closes the menu without saving and opens it again when closed.

The three levels are percentages. Master scales both Music and Effects. With Preview enabled, changing a slider plays the selected tone through the corresponding bus. The master preview uses the music bus.

## Verify the example

```sh
cargo run --locked -p kardyn-cli --bin kardyn -- test --headless examples/soundcheck-2d/scene.toml --replay examples/soundcheck-2d/replay.json
cargo test --locked -p kardyn-runtime --test soundcheck
cargo run --locked -p kardyn-cli --bin kardyn -- run examples/soundcheck-2d/scene.toml --replay examples/soundcheck-2d/replay.json --audio-out soundcheck.wav
```

The bundled replay applies 75% master, 65% music and 65% effects, disables previews and selects Bass. The last command writes the preview tones to a stereo WAV without opening an audio device. Recording and replay use isolated preferences. Tests also rotate the viewport during a touch drag and simulate a failed save in a temporary directory. These tests use synthetic inputs. See [native menu controls](../../docs/menu-controls.md) for the layout rules and platform limits.
