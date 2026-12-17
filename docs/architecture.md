# Kardyn Architecture

Kardyn separates deterministic simulation from rendering and exposes the engine loop through a reusable runtime crate, a headless CLI, and a structured JSON-RPC inspection server.

## Crate Layout

- `crates/kardyn-core`: Core types and simulation primitives. Provides generational entity handles, `glam` math re-exports, a fixed-timestep simulation clock, deterministic seeded RNG, sparse keyframe input logs, offline deterministic WAV audio mixing (decoding 8/16-bit PCM WAV files or synthesizing fallback tones), deep-merged prefabs, 2D tilemaps with horizontal collider merging, and plain-text TOML/JSON scene parsing with schema validation.
- `crates/kardyn-physics`: Unified 2D and 3D physics layer. Wraps Box2D v3 (`boxdd`) for 2D worlds and Jolt Physics 5.7 (`oxijolt` with `cross-platform-deterministic`) for 3D worlds behind a common simulation interface covering rigid bodies, colliders (box, sphere, circle, plane), gravity, fixed rotation, runtime spawn/despawn, fixed stepping, collision events, and raycasts.
- `crates/kardyn-script`: Embedded QuickJS-ng runtime via `rquickjs` and in-process SWC TypeScript transpilation. Supports relative `.ts`/`.js`/`.mjs` module imports, transactional hot reload, deterministic `Math.random`/`Date.now`/`performance.now` overrides, memory and execution timeout guards, strict `null` return semantics, and gameplay hooks.
- `crates/kardyn-render`: Rendering built on `wgpu`. Shares a single `RenderCore` (4x MSAA, 2048x2048 3x3 PCF directional shadows, Cook-Torrance PBR shading, persistent dynamic GPU batch buffers, textured sprites/atlases, frustum-culled 2D tilemaps, and glTF/GLB 3D scene hierarchies) across headless offscreen PNG captures and an interactive `winit` swapchain window loop.
- `crates/kardyn-runtime`: Reusable simulation runtime library coordinating `kardyn-core`, `kardyn-physics`, `kardyn-script`, and the `winit` `WindowHost` adapter. Owns entity lifecycle, tag indexing, replay validation, per-tick bit-exact determinism verification, profiling, and dependency-aware hot reload across scenes, prefabs, and imported TypeScript modules.
- `crates/kardyn-cli`: Binary entrypoint (`kardyn`) exposing headless and interactive commands plus a 7-tool stdio MCP server.

## Deterministic Fixed-Timestep Simulation

Simulation state has no dependency on windowing or GPU presentation. Time advances in discrete fixed ticks (for example 60 Hz) driven by a dedicated simulation clock, a seeded PRNG, and sparse keyframe input logs (`InputLog`). Replay files are validated against scene name, RNG seed, and `fixed_dt` at load time.

Running the same scene, scripts, seed, and input replay log for N ticks produces bit-identical entity transforms, velocities, camera state, collision events, audio triggers, and logs at every tick. Rendering reads immutable `WorldSnapshot` values produced from simulation state, separating static tilemap visual quads from gameplay entities.

## Unified 2D and 3D Physics

Games select a 2D or 3D physics backend per scene:

- **2D**: Box2D v3 handles 2D rigid bodies, circles, boxes, planes/segments, merged tilemap collider spans, contact manifolds/events, runtime body spawn/despawn, and raycasts.
- **3D**: Jolt Physics 5.7 handles 3D rigid bodies, boxes, spheres, planes, contact events, runtime body spawn/despawn, and raycasts with cross-platform deterministic settings enabled.

Both backends expose a uniform command and query surface to `kardyn-runtime` and `kardyn-script`.

## Rust and TypeScript Boundary

Gameplay logic is written in TypeScript and executed inside an embedded QuickJS-ng (`rquickjs`) context.

- **Coarse boundary**: Scripts do not call into Rust per vertex or per broadphase pair. Rust drives lifecycle hooks (`onInit`, `onFixedUpdate`, `onCollision`) and exposes entity, tag, input, physics, camera, and audio APIs.
- **Strict typing**: `sdk/kardyn.d.ts` defines the exact runtime API so editors and `tsc --noEmit --strict` catch mismatches statically.
- **Multi-file modules and transactional reload**: Relative TypeScript imports are resolved and transpiled in-process. Reloads compile and evaluate replacement modules before swapping active hooks, so syntax errors keep the previous working scripts running.
- **Sandboxed deterministic globals**: `Math.random()`, `Date.now()`, and `performance.now()` route through the simulation PRNG and fixed clock, backed by a 64 MiB runtime memory cap and a 2 second per-hook timeout interrupt.

## Plain-Text Scenes, Prefabs, and Tilemaps

Scenes, prefabs, and input replay logs live in plain-text TOML or JSON files designed for clean diffs and direct editing. Every scene file is validated against a strict schema at load time:

- Scene metadata (name, physics mode `2d` or `3d`, fixed timestep, gravity, RNG seed, background color).
- Camera definition (orthographic 2D or perspective 3D, plus optional entity follow with offset) and directional lighting/shadow settings.
- Reusable prefab files (`prefab = "prefabs/item.toml"`) deep-merged field-by-field with per-instance overrides.
- 2D grid tilemaps (`[[tilemaps]]`) supporting sprite atlases, separate visual rendering with camera frustum culling, and automatic horizontal run merging for static Box2D colliders.
- Entities with explicit transforms, tags, rigid body settings, colliders, render primitives (box, sphere, circle, plane, sprite/atlas, glTF/GLB mesh, PBR metallic/roughness), and scripts.

## Headless and Interactive CLI

- `kardyn run <scene> [--ticks N] [--replay input.json] [--audio-out mix.wav]`: Run headlessly and optionally export an offline deterministic WAV mixdown.
- `kardyn run <scene> --window [--replay input.json | --record input.json]`: Launch an interactive `winit` window with live input (or attached replay playback), brief key-press buffering between ticks, and automatic hot reload.
- `kardyn test --headless <scene> [--replay input.json]`: Step a scene deterministically, run script assertions, verify bit-exact parity across two independent passes at every tick, and exit non-zero on failure.
- `kardyn capture <scene> --ticks N [--replay input.json] --out frame.png`: Step the simulation and render a 4x MSAA offscreen PNG frame via `wgpu`.
- `kardyn inspect <scene> --ticks N [--replay input.json]`: Dump structured JSON state (tick count, camera, entity transforms, velocities, contacts, audio events, logs).
- `kardyn profile <scene> --ticks N [--replay input.json]`: Report per-subsystem timing breakdown (script ms, physics ms, ticks/sec).
- `kardyn init <dir> --mode 2d|3d [--force]`: Scaffold a standalone project with `scene.toml`, `script.ts`, `tsconfig.json`, and `sdk/kardyn.d.ts` without overwriting existing files unless `--force` is passed.
- `kardyn mcp`: Start a JSON-RPC stdio MCP server exposing `inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, and `determinism_diff`.

## Current Scope and Limitations

- **Audio**: `kardyn-core` mixes triggered audio events deterministically to offline 16-bit PCM WAV files (supporting PCM WAV clip assets and synthesized tones). Real-time audio device playback in `--window` mode is planned for Milestone 3.
- **3D Assets**: `kardyn-render` loads static glTF/GLB scene hierarchies, per-primitive materials, base color textures, and inverse-transpose normals for triangle meshes. Skeletal skinning, morph targets, and normal/metallic-roughness map sampling are planned for Milestone 3.

## Roadmap

### Milestone 1: Headless Vertical Slice (Complete)

- Core simulation clock, generational entity handles, seeded RNG, and TOML/JSON scene validation.
- Real Box2D (2D) and Jolt Physics (3D) backends with deterministic repeatability tests.
- Embedded QuickJS-ng runtime with TypeScript transpilation, `sdk/kardyn.d.ts`, and `onInit`/`onFixedUpdate`/`onCollision` hooks.
- Headless offscreen `wgpu` renderer outputting PNGs.
- Working CLI (`test --headless`, `capture`, `inspect`, `mcp`) with `examples/bounce-2d` and `examples/stack-3d`.

### Milestone 2: Interactive Runtime and Asset Pipeline (Complete)

- Reusable `kardyn-runtime` library and interactive window loop (`winit` + `wgpu` swapchain) with sparse keyframe input recording and metadata-validated replay.
- Multi-file TypeScript imports, transactional script hot reload, and dependency-aware scene/prefab hot reload.
- Deep-merged prefabs, glTF/GLB 3D scene hierarchies, sprite atlases, frustum-culled 2D tilemaps with merged colliders, camera follow, and deterministic offline WAV audio mixing.
- Upgraded `wgpu` renderer with 4x MSAA, 2048x2048 3x3 PCF directional shadows, Cook-Torrance PBR shading, and persistent GPU batch buffers.
- Showcase examples `examples/platformer-2d` and `examples/gltf-3d`.

### Milestone 3: Tooling, Packaging, and Ecosystem (In Progress)

- Implemented: 7-tool MCP server (`inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, `determinism_diff`), CLI profiler (`kardyn profile`), and project scaffolding (`kardyn init`).
- Planned: GitHub Actions CI workflow, real-time audio device sink, glTF skeletal animation and PBR texture maps, cross-platform release binaries (Linux, macOS, Windows), and WebAssembly target exploration.
