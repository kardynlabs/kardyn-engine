# Verify a desktop game package

Build the game with the CLI for the target operating system. A native export includes the runtime for the machine that exported it. Test Windows, Linux and macOS separately.

## Test a downloaded CLI

Use a matching engine source checkout with Python 3. Change the executable path for your installation. On Windows use `python` and the path to `kardyn.exe`.

```sh
python3 scripts/check-desktop.py --cli /path/to/kardyn --version 0.27.0
```

The check runs in a temporary directory with a private player data folder. Keep the report, including the host architecture and CLI digest, with the build you tested.

1. Scaffold Signal Drift and the third-person 3D starter. Upgrade each project and verify the backup against the original.
2. Validate the desktop targets and replay both games. Move the web exports of Signal Drift and Animated 3D. Check each manifest against every file size and checksum. Verify the scene mode, runtime modules, linked game scenes, animation buffers and audio.
3. Move the native builds to paths containing spaces and non-ASCII characters. Move their source folders out of the way, then start each game twice for 120 headless ticks.
4. Confirm that the games leave the source and installation files unchanged.

The desktop CI test runs this check on Linux and Windows. To run the same test locally against the development CLI, set `KARDYN_CHECK_DESKTOP=1` and run `cargo test --locked -p kardyn-cli --test packaging`.

## Check the player on the intended device

Launch each build with a window, exercise input, observe rendering and audio, and confirm progress survives a restart. Serve the web export over HTTP and repeat the checks in each target browser. See [browser support](browser.md) and [target validation](target-validation.md). An intact manifest alone gives no evidence of browser behavior.

### Browser checks to repeat

Serve the exports under a nested path containing a space. Use a new browser profile and record the browser version, OS and active renderer. Check the network log for failed asset requests.

- In Animated 3D, check that the initial wave changes to a salute at tick 120. Restart and check that the wave returns.
- In Signal Drift, use the keyboard to toggle High Contrast. Restart and reload the page, check the saved setting, then start a run with Enter. Verify movement and sound separately.
- Record software rendering separately from hardware results. A successful WebGL fallback leaves WebGPU unverified.

## Reusing a build cache

The CLI now resolves embedded template files relative to the current crate directory. This allows a moved source tree to reuse a Cargo target directory without depending on paths in the original checkout.
