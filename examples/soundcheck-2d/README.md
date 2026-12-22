# Soundcheck

A native settings menu with three mixer levels, a preview toggle and a tone selector. The menu pauses gameplay while the ordinary HUD and input continue to update. The scene synthesizes both sounds locally.

From the extracted desktop archive, run either scene with the bundled CLI. On Windows, use `.\kardyn.exe` in place of `./kardyn`.

```sh
./kardyn run examples/soundcheck-2d/scene.toml --window
./kardyn run examples/soundcheck-2d/profile.toml --window
```

From a source checkout, use Cargo.

```sh
cargo run --locked -p kardyn-cli --bin kardyn -- run examples/soundcheck-2d/scene.toml --window
```

Use Tab or Up and Down to move focus. Press Left or Right to adjust a level or choose a tone. Enter and Space activate controls. On a supported Linux or Windows XInput controller, use the D-pad and South. You can also click or drag the sliders.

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

## Listener profile

Open the second scene from the engine checkout.

```sh
cargo run --locked -p kardyn-cli --bin kardyn -- run examples/soundcheck-2d/profile.toml --window
```

Type a display name of up to ten Unicode characters. Press Tab or Down to move to the language selector. Use Left or Right to choose English or Spanish. Tab through the remaining options to reveal controls below the fold, or use the mouse wheel. A controller can navigate with the D-pad and select with South.

Choose **Apply** to save the settings and open the preview. High contrast changes the menu palette and the HUD accent. Reduce motion freezes the level bars. Large HUD text enlarges the preview labels. Sound captions show a timed description of the confirmation chime. Press P or controller Start from the preview to edit again. **Cancel** discards the edits.

The scene uses [native menu controls](../../docs/menu-controls.md), [text input](../../docs/text-input.md) and [localization catalogs](../../docs/localization.md). Each preference belongs to this example. Other games choose how to apply these settings.

### Replay the profile

```sh
cargo run --locked -p kardyn-cli --bin kardyn -- test --headless examples/soundcheck-2d/profile.toml --replay examples/soundcheck-2d/profile.json
cargo test --locked -p kardyn-runtime --test listener_profile
```

The bundled replay enters Renée, switches to Spanish, enables high contrast, reduces motion and enlarges the HUD. The preview reads “Hola, Renée” and displays “[Campanilla]” for 75 ticks. Recordings contain committed text in plain sight. Use test names when sharing replay files.
