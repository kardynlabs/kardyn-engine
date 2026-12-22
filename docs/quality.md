# Desktop graphics quality

Use the same scene and tick to compare graphics settings. This command renders Caldera at half the requested width and height, then outputs a 1280 by 720 PNG. It runs on a native desktop build.

```sh
KARDYN_QUALITY=low ./kardyn capture examples/sanctuary-3d/caldera.toml \
  --ticks 60 --width 1280 --height 720 --out caldera.png
```

Use `run --window` for interactive testing. On Windows set the variables in PowerShell before starting the executable, for example `$env:KARDYN_QUALITY = "medium"`.

## Presets

| Setting | Low | Medium | High (default) |
| --- | --- | --- | --- |
| MSAA | Off | Off | 4 samples |
| Linear render scale | 0.5 | 0.75 | 1.0 |
| Pixels relative to output | 25% | 56.25% | 100% |
| Shadow map per layer | 512 × 512 | 1024 × 1024 | 2048 × 2048 |
| Ambient occlusion | Off | Scene setting | Scene setting |
| Contact shadows | Off | Off | Scene setting |
| Bloom blur iterations when enabled | 0 | 1 | 2 |

Presets cap the effects requested by the scene. Tone mapping and exposure follow the scene at every preset. Mesh detail remains independent and uses `KARDYN_LOD`.

## Override a preset

Kardyn starts at high, applies `KARDYN_QUALITY` (`low`, `medium` or `high`) and then applies the two optional overrides. Case does not matter. Empty variables have no effect. Invalid values keep the previous setting and emit a warning to stderr.

- `KARDYN_RENDER_SCALE` accepts a positive finite number. Values outside 0.25 to 2.0 are clamped with a warning. Use 1.5 to render a 1280 by 720 capture at 1920 by 1080 before downsampling.
- `KARDYN_MSAA` accepts `1` or `off` to disable multisampling and `4` or `4x` to enable it. The renderer supports these two sample counts. Setting `KARDYN_MSAA=1` alone retains all other high settings.

```sh
KARDYN_QUALITY=medium KARDYN_MSAA=4 ./kardyn run examples/fps-3d/scene.toml --window
KARDYN_RENDER_SCALE=1.5 ./kardyn capture examples/fps-3d/scene.toml \
  --width 1280 --height 720 --out frame.png
```

Use `kardyn bench --render` to check the [resolved settings](benchmarks/README.md#comparing-graphics-settings) in the JSON report.

## Resolution and output

The renderer multiplies each target dimension by the scale and rounds to the nearest pixel, with a minimum of one pixel. If the scaled image would exceed the device texture limit, both axes shrink together to fit. Scene depth, color, lighting clusters and post-processing use the internal size. Projection, pointer coordinates and output files use the requested dimensions.

The HDR composite pass resamples the scene directly into the output. Without HDR, scaling uses a separate fullscreen pass only when the internal dimensions differ. Both use bilinear filtering. The HUD renders at output resolution. Fine pixel art may look soft below 1.0.

These settings affect desktop visuals. Replays, physics, simulation snapshots, mobile and browser rendering stay independent.

## Rust hosts

Build settings with `QualitySettings::from_env()` or construct them directly. Recreate the renderer to change MSAA or shadow map resolution. Manually constructed values are clamped to renderer bounds (`render_scale` in `0.25` to `2.0`, `shadow_map_size` in `256` to `4096`, and `bloom_blur_passes` up to `8` when bloom is enabled or `0` when disabled).

```rust
use kardyn_render::{AntiAliasing, HeadlessRenderer, QualityPreset};

let settings = QualityPreset::Medium.settings()
    .with_anti_aliasing(AntiAliasing::Msaa4x)
    .with_render_scale(0.75);
let renderer = HeadlessRenderer::with_quality(settings)?;
let internal_size = renderer.render_dimensions(1280, 720);
assert_eq!(internal_size, (960, 540));
```

Window hosts can call `run_windowed_with_quality(cfg, host, settings)`. Inspect the resolved settings with `HeadlessRenderer::quality()`.

## Verification

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render quality::
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render --test quality
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-cli --test caldera
```
