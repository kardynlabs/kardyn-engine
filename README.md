# Kardyn

Kardyn is a lightweight, fast-compiling, headless-first 2D and 3D game engine with a Rust core and TypeScript gameplay scripting.

## Features

- Deterministic fixed-timestep simulation decoupled from rendering, with sparse JSON input recording, metadata-validated replay, and per-tick bit-exact determinism checks.
- Unified 2D and 3D physics backed by Box2D v3 (2D) and Jolt Physics 5.7 (3D) with rigid bodies, raycasts, collision events, and runtime spawn/despawn.
- Headless and interactive `wgpu` rendering with 4x MSAA, 2048x2048 PCF directional shadows, Cook-Torrance PBR shading (albedo, tangent-space normal maps, ORM/metallic-roughness maps, emissive), glTF 2.0 skeletal animation and skinning, `UCX_*` collision-node filtering, sprite atlases, and frustum-culled 2D tilemaps with merged colliders.
- Embedded QuickJS-ng (`rquickjs`) runtime with in-process TypeScript transpilation, multi-file relative imports, transactional hot reload, memory/timeout guards, and strict `sdk/kardyn.d.ts` bindings.
- Plain-text TOML/JSON scenes and deep-merged prefabs with schema validation, offline deterministic WAV audio mixing, and a real-time polyphonic audio mixer (`kardyn-audio`) with PulseAudio/PipeWire and ALSA playback in `--window` mode.
- Built-in CLI (`run`, `run --window`, `test --headless`, `capture`, `video`, `inspect`, `profile`, `init`, `package`, `mcp`) plus a pure-Rust `wasm32-unknown-unknown` core crate (`kardyn-wasm`).

## Workspace Layout

- `crates/kardyn-core`: entity handles, math, fixed-timestep clock, seeded RNG, input replay logs, offline WAV audio mixer, deep-merged prefabs, tilemaps, and scene schema validation.
- `crates/kardyn-audio`: real-time polyphonic mixer (WAV resampling, tone fallback, soft-limiting) and dynamic PulseAudio/ALSA output sink with silent headless fallback.
- `crates/kardyn-physics`: unified deterministic 2D (Box2D) and 3D (Jolt Physics) physics layer.
- `crates/kardyn-script`: embedded QuickJS-ng runtime, SWC TypeScript transpilation, multi-file module loader, transactional hot reload, and gameplay hooks.
- `crates/kardyn-render`: headless and `winit` windowed `wgpu` renderer (shadows, PBR normal/ORM/emissive maps, MSAA, glTF skeletal animation, sprite atlases, tilemaps).
- `crates/kardyn-runtime`: reusable simulation runtime library coordinating physics, scripting, animation playback, live audio, camera follow, hot reload, recording/replay, and determinism verification.
- `crates/kardyn-cli`: command-line tool (`run`, `test`, `capture`, `video`, `inspect`, `profile`, `init`, `package`, `mcp`) and 7-tool stdio MCP server.
- `crates/kardyn-wasm`: portable `wasm32-unknown-unknown` C-ABI module exposing scene validation, deterministic RNG, tilemap collider merging, and polyphonic audio mixing.
- `sdk/kardyn.d.ts`: strict TypeScript declarations for gameplay scripts.
- `scripts/package-release.sh`: builds and packages a versioned release tarball and SHA-256 checksum.
- `examples/`: `bounce-2d`, `stack-3d`, `platformer-2d` (tilemap, sprite atlas, prefabs, multi-file TS, replay), `gltf-3d` (glTF mesh, PBR, shadows), and `animated-3d` (3-bone skinned glTF animation, CAD pedestal `.glb`, normal/MR PBR maps, WAV audio).

See [docs/architecture.md](docs/architecture.md) for architecture details, current scope, and the roadmap.

## Quickstart

```bash
cargo test --workspace

# Run headless deterministic scene tests
cargo run --bin kardyn -- test --headless examples/bounce-2d/scene.toml
cargo run --bin kardyn -- test --headless examples/stack-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/gltf-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/animated-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/platformer-2d/scene.toml --replay examples/platformer-2d/replay.json

# Capture offscreen PNG frames or export deterministic videos (MP4/WebM/GIF/PNG sequence)
cargo run --bin kardyn -- capture examples/animated-3d/scene.toml --ticks 30 --out captures/animated-3d.png
cargo run --bin kardyn -- video examples/animated-3d/scene.toml --ticks 240 --width 960 --height 540 --out captures/animated-3d.mp4

# Launch an interactive window with live input, real-time audio, and hot reload
cargo run --bin kardyn -- run examples/platformer-2d/scene.toml --window --record captures/my-run.json

# Bundle a verified standalone project directory
cargo run --bin kardyn -- package examples/animated-3d/scene.toml --verify --out dist/animated-3d

# Profile simulation throughput or scaffold a new project
cargo run --bin kardyn -- profile examples/stack-3d/scene.toml --ticks 300
cargo run --bin kardyn -- init my-game --mode 3d

# Build the portable WebAssembly core module
cargo build --target wasm32-unknown-unknown --release -p kardyn-wasm
```

For faster local incremental links on Linux, you can optionally configure `lld` or `mold` in your user `~/.cargo/config.toml`.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
