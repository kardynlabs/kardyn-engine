# Environment lighting and reflections

The native 3D renderer uses a sky panorama to light surfaces and reflect their surroundings. [Caldera](../examples/sanctuary-3d/caldera.toml) combines a twilight sky with a local reflection probe. Set `ibl_specular` to zero in a copy of that scene to disable reflections, or change `environment_yaw_deg` to turn the panorama without moving the sun.

## Set up a sky

Use a 2:1 equirectangular PNG, relative to the scene file. These values use Caldera's sky and lighting controls.

```toml
[lighting]
skybox = "assets/twilight_skybox.png"
ibl_intensity = 1.12
ibl_diffuse = 0.75
ibl_specular = 1.7
environment_yaw_deg = 35
reflection_probe = { center = [0, 1, 0], half_extents = [10, 4, 10], fade = 0.35 }
```

| Setting | Default | Effect |
| --- | --- | --- |
| `ibl_intensity` | 1 | Scales both image-based lighting terms. |
| `ibl_diffuse` | 1 | Scales indirect lighting sampled along the surface normal. |
| `ibl_specular` | 1 | Scales reflections along the reflected view direction. |
| `environment_yaw_deg` | 0 | Turns the background, diffuse lookup and reflection together around world Y. A positive quarter turn moves a feature from +X to +Z. |
| `reflection_probe` | Absent | Enables one local box for parallax correction. |

The three multipliers must be finite and nonnegative. A master intensity of 2 and diffuse multiplier of 0.5 give the original diffuse brightness. Yaw accepts any finite angle and wraps every 360 degrees. These settings leave direct lights, material emission and the renderer's fill light unchanged. Use post-process exposure to adjust the whole image.

Without a PNG, `sky_top` or `sky_horizon` produces a procedural gradient. A gradient that is uniform around the horizon looks the same at every yaw. Without either kind of sky, the renderer uses its default hemisphere lighting and still honors both strength controls.

## Place a reflection probe

Use the probe for a room or other bounded space. Place `center` at the point where the panorama was captured. Set `half_extents` to the distances from that center to the walls along the world X, Y and Z axes. In the example, the box spans 20 by 8 by 20 world units. The center must be finite and each half extent must be finite and positive. A probe requires a 3D scene with a PNG or procedural sky.

For each surface point inside the box, the shader finds where the reflected ray exits it. The direction from the center to that exit point selects a color from the same panorama. This makes nearby features shift as the object or camera moves. Outside the box, reflections sample the distant sky directly.

`fade` ranges from 0 to 1 and defaults to 0.15. A value of 0.2 fades over the outer 20 percent of each half extent. Zero gives a hard boundary. Surface roughness selects progressively softer texture levels and reduces the local correction by a factor of `1 - roughness²`. A fully rough surface uses the distant lookup throughout the box.

The probe reuses the sky image. Moving characters, lights and geometry do not appear in the reflected image unless they were part of that capture. These controls apply to native rendering. The standalone browser player does not simulate local reflections.

## Desktop planar reflections in RC.2

Use one horizontal plane to reflect moving objects, the sky and opaque or alpha-tested scenery on water or a floor. A reflection probe samples a static panorama. Keep the probe for surfaces outside the plane. The plane does not create geometry. Place a visible, upward-facing surface inside its bounds.

```toml
[lighting.planar_reflection]
center = [0, 0, 0]
half_extents = [20, 0.04, 12]
strength = 0.8
water = true
ripple = 0.0013
```

The center sets the plane height. Each half extent must be positive. Keep the Y range tight to avoid reflecting on unrelated geometry. Set strength from 0 to 1. Water mode varies the reflection with the viewing angle. Ripple ranges from 0 to 0.1. Omit both for a still mirror. The capture uses half the internal width and height, rounded up, and excludes transparent objects and HUD overlays. [Check the GPU timings](profiling.md) with the same camera and replay, then compare with strength zero.

### Compatibility

- Existing scenes keep their original lighting. Omit the entire table for browser or mobile exports, and before opening a copy with an earlier engine. Older parsers reject the new field even when strength is zero.
- Call `world.setCameraFov?.(42)` with the RC.2 SDK for a vertical 3D angle in degrees. Values must be finite and strictly between 1 and 179. The optional call keeps the scene angle on a browser player or older runtime without the method.
- The optional eighth argument to `world.ui.panel` sets the corner radius as a fraction of the shorter side. Use 0 for square corners or 0.5 for a pill. The browser keeps square corners.
- Rust integrations that construct `LightingDesc` or `HudItem::Panel` directly should supply `planar_reflection: None` and `roundness: 0.0` respectively to retain the previous appearance. Existing scene and snapshot data load with those defaults.
