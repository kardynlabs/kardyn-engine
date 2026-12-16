# Kardyn Architecture

Kardyn separates deterministic simulation from rendering and exposes the entire engine loop through a headless CLI and structured inspection protocol.

## Crate Layout

- `crates/kardyn-core`: Core types and simulation primitives. Provides generational entity handles, `glam` math re-exports, a fixed-timestep simulation clock, deterministic seeded RNG, and plain-text TOML/JSON scene parsing with schema validation.
- `crates/kardyn-physics`: Unified 2D and 3D physics layer. Wraps Box2D for 2D worlds and Jolt Physics for 3D worlds behind a common simulation interface covering rigid bodies, colliders (box, sphere, circle, plane), gravity, fixed stepping, collision events, and raycasts.
- `crates/kardyn-script`: Embedded QuickJS-ng runtime via `rquickjs`. Handles fast TypeScript-to-JavaScript transpilation, hot reload, and gameplay lifecycle callbacks.
- `crates/kardyn-render`: Rendering built on `wgpu`. Supports headless offscreen rendering to PNG buffers as well as interactive window surfaces.
- `crates/kardyn-cli`: Binary entrypoint (`kardyn`) wiring simulation, scripting, rendering, headless test execution, frame capture, state inspection, and a stdio MCP server.

## Deterministic Fixed-Timestep Simulation

Simulation state (`sim`) has no dependency on windowing or GPU presentation. Time advances in discrete fixed ticks (for example 60 Hz) driven by a dedicated simulation clock and a seeded PRNG. Running the same scene, scripts, seed, and input log for N ticks produces identical transforms, velocities, and collision events across runs.

Rendering reads immutable snapshots of simulation state. A scene can run headless at maximum CPU speed for automated tests and verification without creating a window.

## Unified 2D and 3D Physics

Games select a 2D or 3D physics backend per scene:

- **2D**: Box2D handles 2D rigid bodies, circles, boxes, planes/segments, contact events, and raycasts.
- **3D**: Jolt Physics handles 3D rigid bodies, boxes, spheres, planes, contact events, and raycasts.

Both backends expose a uniform command and query surface to `kardyn-core` and `kardyn-script`: body creation, transform/velocity reads and writes, impulse application, fixed-dt stepping, collision event collection, and raycast queries.

## Rust and TypeScript Boundary

Gameplay logic is written in TypeScript and executed inside an embedded QuickJS-ng (`rquickjs`) context.

- **Coarse boundary**: Scripts do not call into Rust per vertex or per broadphase pair. Instead, Rust drives lifecycle hooks (`onInit`, `onFixedUpdate`, `onCollision`) and exposes batch-friendly entity, physics, and scene APIs.
- **Strict typing**: A shipped `sdk/kardyn.d.ts` declaration file defines the exact runtime API so editors and `tsc` catch mistakes statically.
- **Fast reload**: TypeScript source is stripped/transpiled in-process and reloaded in milliseconds without recompiling Rust.

## Plain-Text Scenes and Prefabs

Scenes and prefabs live in plain-text TOML or JSON files designed for clean diffs and direct editing. Every scene file is validated against a strict schema at load time:

- Scene metadata (name, physics mode `2d` or `3d`, fixed timestep, gravity, RNG seed).
- Camera definition for headless captures and viewport rendering.
- Entities with explicit transforms, rigid body settings, colliders, render primitives, and optional script paths.
- Clear validation errors naming the entity and field when something is invalid.

## Headless CLI

The `kardyn` CLI treats headless execution as a first-class workflow:

- `kardyn run <scene>`: Run a scene interactively or headless for a given tick count.
- `kardyn test --headless <scene>`: Step a scene deterministically, run script assertions, and exit non-zero on failure.
- `kardyn capture <scene> --ticks N --out frame.png`: Step the simulation and render an offscreen PNG frame via `wgpu`.
- `kardyn inspect <scene> --ticks N`: Dump structured JSON state (tick count, entity transforms, velocities, contacts).
- `kardyn mcp`: Start a JSON-RPC stdio MCP server exposing `inspect`, `step`, and `capture` tools for automated inspection and testing.

## Roadmap

### Milestone 1: Headless Vertical Slice

- Core simulation clock, generational entity handles, seeded RNG, and TOML/JSON scene validation.
- Real Box2D (2D) and Jolt Physics (3D) backends with deterministic repeatability tests.
- Embedded QuickJS-ng runtime with TypeScript transpilation, `sdk/kardyn.d.ts`, and `onInit`/`onFixedUpdate`/`onCollision` hooks.
- Headless offscreen `wgpu` renderer (2D primitives and 3D shaded primitives) outputting PNGs.
- Working CLI (`test --headless`, `capture`, `inspect`, minimal `mcp`) with `examples/bounce-2d` and `examples/stack-3d`.

### Milestone 2: Interactive Runtime and Asset Pipeline

- Interactive window loop (`winit` + `wgpu` swapchain) with input recording and deterministic replay.
- Hot-reloading TypeScript scripts and scene files while running.
- Prefab instancing, glTF 3D meshes, sprite atlases, and basic audio playback.
- Richer lighting (directional shadows, PBR materials) and 2D camera/tilemap helpers.

### Milestone 3: Tooling, Packaging, and Ecosystem

- Expanded MCP tools (live scene mutation, profiling, determinism diffing).
- Cross-platform packaging (Linux, macOS, Windows, and WebAssembly exploration).
- Stable `kardyn` crate API and project scaffolding (`kardyn init`).
