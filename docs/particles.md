# Native particle profiles

An optional `profile` gives a continuous emitter or a single burst a direction, wind, drag and lifetime curves. The native runtime samples the profile on fixed simulation ticks, including headless tests and replays. Existing effects keep their original spread and linear fades when the profile is omitted.

## A torch with a burst of sparks

Place a `torch` entity at the origin. The emitter follows its transform. The burst starts at the specified world position.

```ts
import type { ParticleProfile, WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  const sparks: ParticleProfile = {
    coneDeg: 25,
    wind: [0.6, 0, 0],
    drag: 1.5,
    sizeCurve: [{ at: 0.2, value: 0.15 }],
    colorCurve: [{ at: 0.65, value: [1, 0.3, 0, 0.5] }],
  };
  w.assert(w.setEmitter("torch", {
    rate: 60, velocity: [0, 3, 0], spread: 0.4, lifetime: 1,
    sizeStart: 0.04, sizeEnd: 0, profile: sparks,
  }), "Check torch and emitter settings");
  w.assert(w.spawnParticles({
    count: 16, position: [0, 0, 0], velocity: [0, 4, 0],
    spread: 1, size: 0.06, gravityScale: 0.3, profile: sparks,
  }), "Check burst settings");
}
```

Use `w.setEmitter("torch", null)` to stop new particles. Live particles retain their original settings through emitter replacement or removal.

For a scene-authored emitter, put the profile under the entity's emitter table.

```toml
[[entities]]
name = "torch"

[entities.emitter]
rate = 60
velocity = [0, 3, 0]
spread = 0.4
lifetime = 1
size_start = 0.04
size_end = 0

[entities.emitter.profile]
cone_deg = 25
wind = [0.6, 0, 0]
drag = 1.5
size_curve = [{ at = 0.2, value = 0.15 }]
color_curve = [{ at = 0.65, value = [1, 0.3, 0, 0.5] }]
```

## Direction and motion

- `coneDeg` is the half-angle from the initial velocity axis, from 0 for a straight jet to 180 for all directions. Supply a nonzero velocity. In 3D, directions are uniform in solid angle. In 2D, use a velocity with zero Z for a uniform arc in the XY plane.
- With a cone, speed varies uniformly by up to `spread` above or below the length of the velocity vector. Negative speeds clamp to zero. Set `spread: 0` for constant launch speed. Omitting the cone keeps each effect's original jitter. The cone uses the same number of seeded random draws as the original effect.
- Emitter offset and velocity use the entity's local coordinates. Once launched, particles move independently. `wind` adds constant acceleration in world units per second squared, independent of `gravityScale`. Camera-space bursts use camera coordinates for wind and launch velocity.
- Each fixed tick adds gravity and wind to velocity, multiplies velocity by `exp(-drag * dt)`, then advances position. Drag is nonnegative and measured in inverse seconds. Both wind and drag default to zero.

## Lifetime curves

Each curve accepts up to eight keys. Use strictly increasing `at` values between 0 and 1, excluding both endpoints. Values are absolute nonnegative sizes or four-channel RGBA colors. Each channel interpolates linearly between neighboring keys. All numbers must be finite.

Emitters use their existing start and end values at ages 0 and 1. Bursts start at `size` and `color` and finish at 45% of the starting size with the starting RGB and zero alpha. Each burst particle uses its own randomized lifetime for the normalized age.

Invalid profiles fail scene validation. Script calls return `false` before replacing an emitter or consuming random numbers. Native bursts retain the existing limit of 128 particles per call. The simulation keeps the newest 1,024 live particles across both types of effects.

Rust callers can use `kardyn_core::particles::{ParticleProfile, CurveKey}` and attach the profile to `ParticleEmitterDesc` or `kardyn_script::ParticleBurstSpec`. Call `is_valid_for` before sampling a profile directly.

The browser player currently supports basic bursts only. It ignores burst profiles. Guard `setEmitter` calls when sharing scripts with the browser.
