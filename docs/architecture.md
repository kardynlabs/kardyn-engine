# Kardyn Architecture

Kardyn separates deterministic simulation from rendering and exposes the entire engine loop through a headless CLI and structured inspection protocol.

## Crate Layout

- `crates/kardyn-core`: Core types and simulation primitives. Provides generational entity handles, `glam` math re-exports, a fixed-timestep simulation clock, deterministic seeded RNG, sparse keyframe input logs, deterministic audio event mixing, prefabs, 2D tilemaps with horizontal collider merging, and plain-text TOML/JSON scene parsing with schema validation.
- `crates/kardyn-physics`: Unified 2D and 3D physics layer. Wraps Box2D v3 (`boxdd`) for 2D worlds and Jolt Physics 5.7 (`oxijolt` with `cross-platform-deterministic`) for 3D worlds behind a common simulation interface covering rigid bodies, colliders (box, sphere, circle, plane), gravity, fixed rotation, runtime spawn/despawn, fixed stepping, collision events, and raycasts.
- `crates/kardyn-script`: Embedded QuickJS-ng runtime via `rquickjs` and in-process SWC TypeScript transpilation. Handles fast hot reload, gameplay lifecycle callbacks, input queries, dynamic entity spawning, camera control, and audio cue triggers.
- `crates/kardyn-render`: Rendering built on `wgpu`. Shares a single `RenderCore` (4x MSAA, 2048x2048 3x3 PCF directional shadows, Cook-Torrance PBR shading, textured sprites/atlases, and glTF/GLB 3D mesh loading) across headless offscreen PNG captures and an interactive `winit` swapchain window loop.
- `crates/kardyn-cli`: Binary entrypoint (`kardyn`) wiring simulation, scripting, rendering, interactive windowing, hot reload, headless test execution, frame capture, state inspection, profiling, project scaffolding, and a 7-tool stdio MCP server.

## Deterministic Fixed-Timestep Simulation

Simulation state (`sim`) has no dependency on windowing or GPU presentation. Time advances in discrete fixed ticks (for example 60 Hz) driven by a dedicated simulation clock, a seeded PRNG, and sparse keyframe input logs (`InputLog`). Running the same scene, scripts, seed, and input replay log for N ticks produces identical transforms, velocities, collision events, and audio triggers across runs.

Rendering reads immutable `WorldSnapshot` values produced from simulation state. Scenes run headless at tens of thousands of ticks per second for automated tests and verification without creating a window.

## Unified 2D and 3D Physics

Games select a 2D or 3D physics backend per scene:

- **2D**: Box2D v3 handles 2D rigid bodies, circles, boxes, planes/segments, merged tilemap collider spans, contact events, runtime body spawn/despawn, and raycasts.
- **3D**: Jolt Physics 5.7 handles 3D rigid bodies, boxes, spheres, planes, contact events, runtime body spawn/despawn, and raycasts with cross-platform deterministic settings enabled.

Both backends expose a uniform command and query surface to `kardyn-core` and `kardyn-script`.

## Rust and TypeScript Boundary

Gameplay logic is written in TypeScript and executed inside an embedded QuickJS-ng (`rquickjs`) context.

- **Coarse boundary**: Scripts do not call into Rust per vertex or per broadphase pair. Rust drives lifecycle hooks (`onInit`, `onFixedUpdate`, `onCollision`) and exposes batch-friendly entity, tag, input, physics, camera, and audio APIs.
- **Strict typing**: `sdk/kardyn.d.ts` defines the exact runtime API so editors and `tsc` catch mistakes statically.
- **Fast reload**: TypeScript source is transpiled in-process and reloaded in place in milliseconds without resetting physics state or recompiling Rust.

## Plain-Text Scenes, Prefabs, and Tilemaps

Scenes, prefabs, and input replay logs live in plain-text TOML or JSON files designed for clean diffs and direct editing. Every scene file is validated against a strict schema at load time:

- Scene metadata (name, physics mode `2d` or `3d`, fixed timestep, gravity, RNG seed, background color).
- Camera definition (orthographic 2D or perspective 3D, plus optional entity follow with offset) and directional lighting/shadow settings.
- Reusable prefab files (`prefab = "prefabs/item.toml"`) merged with per-instance overrides.
- 2D grid tilemaps (`[[tilemaps]]`) supporting sprite atlases and automatic horizontal run merging for static Box2D colliders.
- Entities with explicit transforms, tags, rigid body settings, colliders, render primitives (box, sphere, circle, plane, sprite/atlas, glTF/GLB mesh, PBR metallic/roughness), and scripts.

## Headless and Interactive CLI

- `kardyn run <scene> [--window] [--replay input.json] [--record input.json] [--audio-out mix.wav]`: Run headlessly or in an interactive `winit` window with live input recording and file hot reload.
- `kardyn test --headless <scene> [--replay input.json]`: Step a scene deterministically, run script assertions, verify bit-identical repeatability across two independent passes, and exit non-zero on failure.
- `kardyn capture <scene> --ticks N [--replay input.json] --out frame.png`: Step the simulation and render a 4x MSAA offscreen PNG frame via `wgpu`.
- `kardyn inspect <scene> --ticks N [--replay input.json]`: Dump structured JSON state (tick count, camera, entity transforms, velocities, contacts, audio events, logs).
- `kardyn profile <scene> --ticks N`: Report per-subsystem timing breakdown (script ms, physics ms, ticks/sec).
- `kardyn init <dir> --mode 2d|3d`: Scaffold a standalone project with `scene.toml`, `script.ts`, `tsconfig.json`, and `sdk/kardyn.d.ts`.
- `kardyn mcp`: Start a JSON-RPC stdio MCP server exposing `inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, and `determinism_diff`.

## Roadmap

### Milestone 1: Headless Vertical Slice (Complete locally)

- Core simulation clock, generational entity handles, seeded RNG, and TOML/JSON scene validation.
- Real Box2D (2D) and Jolt Physics (3D) backends with deterministic repeatability tests.
- Embedded QuickJS-ng runtime with TypeScript transpilation, `sdk/kardyn.d.ts`, and `onInit`/`onFixedUpdate`/`onCollision` hooks.
- Headless offscreen `wgpu` renderer outputting PNGs.
- Working CLI (`test --headless`, `capture`, `inspect`, minimal `mcp`) with `examples/bounce-2d` and `examples/stack-3d`.

### Milestone 2: Interactive Runtime and Asset Pipeline (Complete locally)

- Interactive window loop (`winit` + `wgpu` swapchain) with sparse keyframe input recording and deterministic replay.
- Hot-reloading TypeScript scripts in place and reloading scene files on disk change.
- Prefab instancing, glTF/GLB 3D meshes, sprite atlases, 2D tilemaps with merged colliders, camera follow, and deterministic audio event mixing with WAV export.
- Upgraded `wgpu` renderer with 4x MSAA, 2048x2048 3x3 PCF directional shadows, and Cook-Torrance PBR shading.
- Showcase examples `examples/platformer-2d` and `examples/gltf-3d`.

### Milestone 3: Tooling, Packaging, and Ecosystem (In progress locally)

- Expanded 7-tool MCP server (`inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, `determinism_diff`), CLI profiler (`kardyn profile`), and project scaffolding (`kardyn init`).
- Next: live audio device sink, skeletal animation / normal maps, cross-platform release packaging (Linux, macOS, Windows), and WebAssembly target exploration.
