# Kardyn

Kardyn is a lightweight, fast-compiling, headless-first 2D and 3D game engine with a Rust core and TypeScript gameplay scripting.

## Features

- Deterministic fixed-timestep simulation decoupled from rendering, with sparse JSON input recording and replay.
- Unified 2D and 3D physics backed by Box2D v3 (2D) and Jolt Physics 5.7 (3D) with raycasts, collision events, and runtime spawn/despawn.
- Headless and interactive `wgpu` rendering with 4x MSAA, 2048x2048 PCF directional shadows, Cook-Torrance PBR shading, glTF/GLB 3D meshes, sprite atlases, and 2D tilemaps with auto-merged colliders.
- Embedded QuickJS-ng (`rquickjs`) runtime with in-process TypeScript transpilation, hot reload, strict `sdk/kardyn.d.ts` bindings, and deterministic audio event mixing.
- Plain-text TOML/JSON scenes and prefabs with schema validation.
- Built-in CLI (`run`, `run --window`, `test --headless`, `capture`, `inspect`, `profile`, `init`, `mcp`).

## Workspace Layout

- `crates/kardyn-core`: entity handles, math, fixed-timestep clock, seeded RNG, input replay logs, audio event mixer, prefabs, tilemaps, and scene schema validation.
- `crates/kardyn-physics`: unified deterministic 2D (Box2D) and 3D (Jolt Physics) physics layer.
- `crates/kardyn-script`: embedded QuickJS-ng runtime, SWC TypeScript transpilation, hot reload, and gameplay hooks.
- `crates/kardyn-render`: headless and `winit` windowed `wgpu` renderer (shadows, PBR, MSAA, glTF meshes, sprite atlases).
- `crates/kardyn-cli`: command-line tool and 7-tool stdio MCP server (`inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, `determinism_diff`).
- `sdk/kardyn.d.ts`: strict TypeScript declarations for gameplay scripts.
- `examples/`: `bounce-2d`, `stack-3d`, `platformer-2d` (tilemap + sprite atlas + prefabs + replay), and `gltf-3d` (glTF mesh + PBR + shadows).

See [docs/architecture.md](docs/architecture.md) for architecture details and the roadmap.

## Quickstart

```bash
cargo test --workspace

# Run headless deterministic scene tests
cargo run --bin kardyn -- test --headless examples/bounce-2d/scene.toml
cargo run --bin kardyn -- test --headless examples/stack-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/gltf-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/platformer-2d/scene.toml --replay examples/platformer-2d/replay.json

# Capture offscreen PNG frames
cargo run --bin kardyn -- capture examples/gltf-3d/scene.toml --ticks 90 --out captures/gltf-3d.png
cargo run --bin kardyn -- capture examples/platformer-2d/scene.toml --replay examples/platformer-2d/replay.json --ticks 105 --out captures/platformer-2d.png

# Launch an interactive window with live input and hot reload
cargo run --bin kardyn -- run examples/platformer-2d/scene.toml --window --record captures/my-run.json

# Profile simulation throughput
cargo run --bin kardyn -- profile examples/stack-3d/scene.toml --ticks 300

# Scaffold a new project
cargo run --bin kardyn -- init my-game --mode 2d
```

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
