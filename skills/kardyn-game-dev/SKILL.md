---
name: kardyn-game-dev
description: Build, script, verify, capture, and package 2D and 3D games with the Kardyn game engine. Use when scaffolding a Kardyn project, editing scene.toml files or TypeScript gameplay scripts, configuring Box2D/Jolt physics or wgpu PBR lighting/skyboxes/animations/audio, or verifying gameplay headlessly.
---

# Kardyn Game Development

Kardyn is a deterministic, headless-first 2D and 3D game engine (Rust core, Box2D v3 for 2D, Jolt Physics 5.7 for 3D, `wgpu` PBR renderer, QuickJS-ng TypeScript scripting). Every scene runs deterministically without a window, renders offscreen PNGs or 60 fps MP4s, and runs interactively in `--window` mode with live hot reload.

## Project Workflow

1. **Scaffold a project:**
   ```sh
   kardyn init my-game --mode 3d   # or --mode 2d
   ```
   Generates `scene.toml`, `script.ts`, `tsconfig.json`, `sdk/kardyn.d.ts`, `AGENTS.md`, `.mcp.json`, and `.agents/skills/` (ready for coding agents out of the box). For an existing project, run `kardyn skills install` to install or refresh the bundled skills and `.mcp.json`.

2. **Iterate in a tight headless loop (no window needed):**
   ```sh
   # Verify schema, assertions, and bit-exact determinism across two passes
   kardyn test --headless my-game/scene.toml

   # Inspect structured JSON state at tick N
   kardyn inspect my-game/scene.toml --ticks 60

   # Capture a 4x MSAA offscreen PNG frame for visual review
   kardyn capture my-game/scene.toml --ticks 60 --out preview.png

   # Export a deterministic video with stereo audio
   kardyn video my-game/scene.toml --ticks 180 --width 960 --height 540 --fps 60 --out preview.mp4

   # Measure script, physics, and total throughput
   kardyn profile my-game/scene.toml --ticks 240
   ```

3. **Run interactively with hot reload, debug overlays, and input recording:**
   ```sh
   kardyn run my-game/scene.toml --window --record replay.json
   kardyn test --headless my-game/scene.toml --replay replay.json
   ```
   Interactive `--window` debug hotkeys:
   - `F1`: toggle free-fly debug camera (`WASD`/`QE` move, `Shift` sprint, right-drag look, scroll speed/zoom)
   - `F2`: toggle live physics collider, sensor, and joint wireframe overlay
   - `F3`: toggle live FPS, frame-time, entity count, and audio backend stats HUD
   - `F5` / `F6`: pause/resume simulation and single-step one fixed tick while paused
   - `R`: reset scene from tick 0; `Esc`: quit and save recording

4. **Type-check scripts strictly against `sdk/kardyn.d.ts`:**
   ```sh
   npx --yes -p typescript tsc --noEmit --strict --target ES2022 --module ESNext --moduleResolution bundler --allowImportingTsExtensions --lib ES2022 sdk/kardyn.d.ts my-game/script.ts
   ```

5. **Package a standalone bundle:**
   ```sh
   kardyn package my-game/scene.toml --verify --out dist/my-game
   ```

## Scene File (`scene.toml`) Reference

Scenes are plain-text TOML (or JSON) validated at load time:

- `[scene]`: `name`, `mode` (`"2d"` or `"3d"`), `fixed_dt` (default `0.016666668`), `gravity = [x, y, z]`, `seed`, `test_ticks` (optional default tick count for `kardyn test`).
- `[camera]`: `position`, `target`, `fov_deg` (3D), `ortho_height` (2D), `follow` (optional entity name), `follow_offset`.
- `[lighting]`: `sun_direction`, `sun_color`, `sun_intensity`, `ambient_color`, `ambient_intensity`, `sky_top`, `sky_horizon`, `sky_ground`, `skybox` (optional equirectangular PNG/JPG/HDR path for dome + 5-mip prefiltered IBL).
- `[post_process]`: `tonemap`, `exposure`, `bloom_intensity`, `bloom_threshold`, `fog_color`, `fog_start`, `fog_end`, `ssao_intensity`, `ssao_radius`.
- `[[lights]]`: dynamic point lights and cone spotlights (`name`, `position`, `color`, `intensity`, `range`, optional `direction`, `cone_deg`, `shadow_caster`). The native renderer supports 64 named lights. The first `shadow_caster` spotlight gets a dedicated perspective shadow map alongside the 2-cascade sun CSM.
- `[[scripts]]`: `{ path = "script.ts" }`. Relative TypeScript imports (for example `import { SPEED } from "./constants.ts"`) are transpiled in-process and tracked for hot reload.
- `[[audio]]`: declared clips (`name`, optional `path = "sound.wav"` or `"music.ogg"` for PCM WAV / OGG Vorbis, or synthesized `frequency_hz`, `duration_secs`, `gain`). Adjust mix levels at runtime with `world.setAudioBusVolume("master" | "sfx" | "music", volume)`.
- `[[tilemaps]]` (2D): grid tilemaps with automatic merged Box2D colliders and sprite atlas support.
- `[[joints]]`: physics constraints (`name`, `kind` = `"distance"` / `"revolute"` / `"fixed"`, `entity_a`, `entity_b`, anchors, axis, limits).
- `[[entities]]`:
  - Identity and hierarchy: `name`, `tags`, optional `prefab`, optional `parent`, optional `parent_bone` (attaches to an animated glTF skeletal bone on `parent`).
  - `transform`: `position`, `rotation_deg`, `scale`.
  - `body`: `body_type` (`"static"`, `"dynamic"`, `"kinematic"`), `mass`, `friction`, `restitution`, `fixed_rotation`, `ccd`, `linear_velocity`.
  - `collider`: `shape` (`"box"`, `"circle"`, `"sphere"`, `"capsule"`, `"plane"`, `"convex_hull"`, `"trimesh"`), `half_extents`, `radius`, `half_height`, `mesh` (for `convex_hull` / `trimesh`), `is_sensor`, `layer` (0..31), `mask` (u32 bitmask).
  - `render`: `primitive` (`"box"`, `"sphere"`, `"capsule"`, `"plane"`, `"sprite"`, `"mesh"`), `mesh` (`.glb`/`.gltf`), `color = [r, g, b, a]`, `emissive = [r, g, b]`, `metallic`, `roughness`, `albedo_texture`, `normal_texture`, `orm_texture`, `emissive_texture`, `alpha_mode` (`"opaque"`, `"mask"`, `"blend"`), `alpha_cutoff`, `unlit`, `sprite_atlas`.
  - `animation`: `clip`, `playing`, `looping`, `speed`, `blend_duration`.

Study the bundled examples before building complex scenes:
- 3D PBR + CSM + skybox IBL + SSAO + translucency + GPU skinning: `examples/sanctuary-3d/`
- 3D trimesh level + capsule hero + hierarchy + bone socket + instancing: `examples/bastion-3d/`
- 3D spotlights + gizmos + camera shake + save slots: `examples/sentinel-3d/`
- 3D multi-level transitions + kinematic character + spatial audio: `examples/citadel-3d/`
- 3D convex hulls + joints + sensors + skeletal crossfade + mouse ray picking: `examples/foundry-3d/`
- 2D tilemaps + prefabs + multi-file TypeScript + input replay: `examples/platformer-2d/`

## TypeScript Scripting Rules (`sdk/kardyn.d.ts`)

Export any combination of these lifecycle hooks:

```ts
export function onInit(world: WorldApi): void { /* initial setup */ }
export function onFixedUpdate(world: WorldApi, dt: number): void { /* fixed-step gameplay */ }
export function onCollision(world: WorldApi, event: CollisionEvent): void { /* contact/sensor events */ }
export function onAfterFixedUpdate(world: WorldApi, dt: number): void { /* same-tick feedback */ }
```

Critical rules:
- **Stay deterministic:** Always use `world.rand()`, `world.tick`, `world.dt`, and `world.elapsedSecs` (QuickJS globals `Math.random`, `Date`, and `performance.now` are also seeded deterministically, but prefer `world.*` APIs). Never depend on wall-clock time or external I/O.
- **Check nullable returns:** `world.getEntity(name)`, `world.raycast(...)`, `world.moveCharacter(...)`, and `world.state.get(key)` return `null` when missing. Handle `null` explicitly under `--strict`.
- **Keep physics and transforms consistent:** Use `world.moveCharacter(...)` for kinematic controllers, `world.setVelocity(...)` / `world.applyImpulse(...)` for dynamic bodies, and `world.setPosition(...)` / `world.setRotation(...)` for kinematic or visual-only entities.
- **Persist state across `world.loadScene(...)`:** Store carry-over data in `world.state.set(key, value)` before calling `world.loadScene("level2.toml")`.
- Check `world.isPaused()` before applying gameplay input in `onFixedUpdate`. Use `onAfterFixedUpdate` for impact audio and HUD values after collision callbacks.
- For native 2D and 3D, configure [inventory catalogs](../../docs/inventory.md) before loading a slot. Use [fixed-tick abilities](../../docs/abilities.md) for cooldowns and expiring effects.
- **Assert invariants in tests:** Call `world.assert(condition, "clear failure reason")` inside `onFixedUpdate` (guarded by `world.isTest` if test-only) so `kardyn test --headless` catches regressions automatically.

## Common Pitfalls

- **Always verify visually after 3D changes:** A passing physics test does not guarantee good camera framing, lighting exposure, or alpha sorting. Run `kardyn capture` and inspect the PNG.
- **Keep asset paths relative to `scene.toml`:** `kardyn package` resolves scenes, linked levels, prefabs, scripts, textures, meshes, skyboxes, and audio relative to the scene directory and rejects path traversal outside the project root.
- **Collision masks default to all layers:** Set explicit `layer` and `mask` bitmasks when separating player, projectiles, sensors, and level geometry.
- **Static geometry cannot be moved dynamically:** Avoid `applyImpulse` or `setVelocity` on `body_type = "static"` entities; switch to `"kinematic"` or `"dynamic"`.
