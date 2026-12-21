# Desktop graphics quality, anti-aliasing, and resolution scaling

Native desktop rendering in `kardyn-render` supports configurable quality presets, hardware anti-aliasing, and internal resolution scaling across both interactive desktop windows (`run_windowed`, `run_windowed_with_quality`) and headless offscreen rendering/capture (`HeadlessRenderer`).

Default behavior is unchanged: when no overrides are set, desktop rendering runs at the `high` preset (`4x` MSAA, `1.0` render scale, `2048` shadow maps, SSAO, contact shadows, and 2-pass HDR bloom).

## Quality presets

| Setting | `low` | `medium` | `high` (default) |
| --- | --- | --- | --- |
| Hardware MSAA (`sample_count`) | `1x` (off) | `1x` (off) | `4x` |
| Linear render scale | `0.5` (25% pixels) | `0.75` (56.25% pixels) | `1.0` (100% pixels) |
| Shadow map size (each of 3 layers) | `512x512` | `1024x1024` | `2048x2048` |
| SSAO (`ssao_intensity > 0`) | Disabled | Allowed | Allowed |
| Contact shadows (`contact_shadows > 0`) | Disabled | Disabled | Allowed |
| HDR bloom (`bloom_intensity > 0`) | Disabled | Allowed | Allowed |
| Bloom separable blur iterations | `0` | `1` | `2` |

Preset post-process flags act as caps on scene-configured effects. If a scene leaves SSAO, contact shadows, or bloom disabled, those passes remain off at every preset. ACES tone mapping and exposure adjustments defined by a scene stay active across all presets so scene brightness remains consistent.

## Environment overrides

Three desktop environment variables control native renderer initialization:

| Variable | Accepted values | Notes |
| --- | --- | --- |
| `KARDYN_QUALITY` | `low`, `medium`, `high` | Case-insensitive. Sets the base preset. Unset defaults to `high`. |
| `KARDYN_RENDER_SCALE` | Positive float in `0.25` to `2.0` | Overrides the preset's linear internal resolution scale. Values outside `0.25..=2.0` are clamped with a stderr warning. |
| `KARDYN_MSAA` | `1`, `1x`, `off`, `none`, `0`, `false` or `4`, `4x`, `msaa4x`, `on`, `true` | Case-insensitive. Overrides the preset's MSAA sample count. Preserves prior `KARDYN_MSAA=1` behavior when used alone. |

### Precedence and recovery

1. Start from `high` defaults.
2. Apply `KARDYN_QUALITY` if set and non-empty.
3. Apply `KARDYN_RENDER_SCALE` if set and non-empty.
4. Apply `KARDYN_MSAA` if set and non-empty.

Empty or whitespace-only values are treated as unset. Invalid values (for example an unknown preset name, non-finite/non-positive scale, or unsupported MSAA count such as `2` or `8`) log a diagnostic message to stderr and fall back to the resolved base value without aborting rendering.

Examples:

```sh
# Lower GPU load on integrated graphics while keeping output window or capture size unchanged
KARDYN_QUALITY=low kardyn run examples/fps-3d/scene.toml --window

# Medium preset with 4x MSAA re-enabled
KARDYN_QUALITY=medium KARDYN_MSAA=4 kardyn capture examples/fps-3d/scene.toml --out frame.png

# Legacy MSAA override only (keeps high shadow maps, 1.0 scale, and post-processing)
KARDYN_MSAA=1 kardyn capture examples/fps-3d/scene.toml --out frame.png

# Supersample a 1280x720 capture at 1.5x internal resolution (1920x1080 resampled to 1280x720)
KARDYN_RENDER_SCALE=1.5 kardyn capture examples/fps-3d/scene.toml --width 1280 --height 720 --out frame.png
```

## Real resolution scaling and resampling

For a target output size `(width, height)` and `render_scale`, internal render targets (color, MSAA color, depth, HDR resolve, and quarter-resolution SSAO/bloom buffers) are sized to:

```text
render_width  = max(1, round(width  * render_scale))
render_height = max(1, round(height * render_scale))
```

If supersampling (`render_scale > 1.0`) would exceed the GPU's `max_texture_dimension_2d` limit, both axes scale down uniformly to fit within the limit while preserving aspect ratio.

- Camera aspect ratio, window swapchain dimensions, mouse coordinate normalization, HUD layout, and headless PNG/RGBA capture dimensions all stay at the exact target `(width, height)`.
- Light cluster binning, render-pass viewports (including foreground `camera_space` passes), SSAO depth loads, and bloom blur steps use `(render_width, render_height)` so lighting and screen-space effects stay aligned at any scale.
- When `render_scale == 1.0` (and within device limits), no extra intermediate color texture or resampling pass is allocated in the LDR path.
- When `(render_width, render_height) != (width, height)`:
  - In the HDR post-process path, `post_composite_pipeline` samples the scaled HDR resolve buffer with linear filtering directly into the target-sized output view in the existing composite pass.
  - In the LDR path (2D and 3D without post-processing), the scene renders into a scaled single-sample color target matching the output format and resamples into the target-sized output view with linear filtering in a fullscreen pass.
- Screen-space HUD elements (text, panels, menus, debug overlays) render into the target-sized output view after resampling so UI stays sharp at native output resolution.

## Rust API

Desktop callers in Rust can also configure quality explicitly without environment variables:

- `kardyn_render::QualityPreset` (`Low`, `Medium`, `High`)
- `kardyn_render::AntiAliasing` (`Off`, `Msaa4x`)
- `kardyn_render::QualitySettings` (`from_preset`, `from_env`, `with_anti_aliasing`, `with_render_scale`, `scaled_dimensions`)
- `HeadlessRenderer::with_quality(settings)` (alongside `HeadlessRenderer::quality()` and `HeadlessRenderer::render_dimensions(w, h)`)
- `run_windowed_with_quality(cfg, host, settings)`

## Scope and limitations

- **Desktop native only**: Quality presets and environment overrides apply to desktop native rendering (`HeadlessRenderer` and `window.rs`). Mobile (`MobileRenderer` on Android and iOS) and Web/WASM renderers are unchanged.
- **No simulation or determinism impact**: Quality, MSAA, and render scale affect GPU rendering only. Fixed-timestep simulation, physics, collision counts, replays, and world snapshots are unaffected.
- **Pipeline lifetime**: MSAA sample count and shadow map resolution are chosen when `RenderCore` is created. Changing them requires creating a new renderer instance.
- **Supported MSAA counts**: Standard WebGPU device limits guarantee `1x` and `4x` multisampled color/depth attachments across desktop Vulkan, Metal, and DX12 without requesting adapter-specific format extensions. `2x` and `8x` MSAA are not supported.
- **Resampling filter**: Resolution scaling uses single-pass hardware bilinear resampling in linear color space (for sRGB surfaces). Temporal upscaling (TAA/FSR/DLSS) and post-process AA (FXAA/SMAA) are not included.
- **Independent controls**: Mesh LOD generation (`KARDYN_LOD=1`) remains controlled independently by the asset loader.

## Verification

Run unit and GPU quality tests with telemetry disabled:

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render quality::
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-render --test quality
```
