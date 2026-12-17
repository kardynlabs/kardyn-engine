# Kardyn

Kardyn is a lightweight, fast-compiling, headless-first 2D and 3D game engine with a Rust core and TypeScript gameplay scripting.

## Features

- Deterministic fixed-timestep simulation decoupled from rendering, with sparse JSON keyboard/mouse/scroll/gamepad input recording, metadata-validated replay, multi-scene transitions (`world.loadScene`), persistent deterministic state (`world.state`), named save slots (`world.saveSlot`, `world.loadSlot`), and per-tick bit-exact determinism checks.
- Unified 2D and 3D physics backed by Box2D v3 (2D) and Jolt Physics 5.7 (3D) with rigid bodies, trigger sensors (`is_sensor`), distance/revolute/fixed joints, 3D glTF/`UCX_*` convex hull colliders, collide-and-slide kinematic character controller (`world.moveCharacter` with slope climbing and stair step-up), raycasts, collision events, and runtime spawn/despawn.
- Headless and interactive `wgpu` rendering with 4x MSAA, 2048x2048 PCF directional shadows, 6-plane 3D frustum culling, up to 8 dynamic Cook-Torrance PBR point and cone spotlights (`direction`, `cone_deg`), procedural 3D sky gradients with sky-tinted hemisphere PBR IBL reflections, atmospheric distance fog, HDR `Rgba16Float` separable bloom with ACES filmic tone-mapping, PBR albedo/normal/ORM/emissive maps, glTF 2.0 skeletal animation with smooth crossfade blending, deterministic billboard particles, world-space 3D debug gizmos (`world.debug.*`), unbloomed 8x8 bitmap HUD overlays, sprite atlases, and frustum-culled 2D tilemaps with merged colliders.
- Embedded QuickJS-ng (`rquickjs`) runtime with in-process TypeScript transpilation, multi-file relative imports, transactional hot reload, memory/timeout guards, runtime entity transform/material mutation (`setRotation`, `setScale`, `setColor`, `setEmissive`), deterministic camera shake (`world.shakeCamera`), runtime post-process control (`world.setPostProcess`), camera-ray picking (`world.cameraRay`), and strict `sdk/kardyn.d.ts` bindings.
- Plain-text TOML/JSON scenes and deep-merged prefabs with schema validation, offline deterministic stereo spatial WAV audio mixing and looping music (`world.playSoundAt`, `world.playMusic`), and a real-time stereo polyphonic audio mixer (`kardyn-audio`) with PulseAudio/PipeWire and ALSA playback in `--window` mode.
- Built-in CLI (`run`, `run --window`, `test --headless`, `capture`, `video`, `inspect`, `profile`, `init`, `package`, `mcp`) plus a pure-Rust `wasm32-unknown-unknown` core module (`kardyn-wasm`) and zero-dependency browser web runner (`web/`).

## Workspace Layout

- `crates/kardyn-core`: entity handles, math, fixed-timestep clock, seeded RNG, keyboard/mouse/scroll/gamepad input replay logs, offline stereo spatial WAV audio mixer, deep-merged prefabs, tilemaps, post-process descriptors, and scene schema validation.
- `crates/kardyn-audio`: real-time stereo polyphonic mixer (equal-power spatial panning, looping music channel, WAV resampling, tone fallback, soft-limiting) and dynamic PulseAudio/ALSA stereo output sink with silent headless fallback.
- `crates/kardyn-physics`: unified deterministic 2D (Box2D) and 3D (Jolt Physics) physics layer with sensors, joints, 3D glTF/`UCX_*` convex hulls, and a shape-sweep kinematic character controller.
- `crates/kardyn-script`: embedded QuickJS-ng runtime, SWC TypeScript transpilation, multi-file module loader, transactional hot reload, and gameplay hooks.
- `crates/kardyn-render`: headless and `winit` windowed `wgpu` renderer (shadows, 6-plane 3D frustum culling, multi-light point/spotlight PBR, sky gradients and sky-tinted hemisphere IBL, atmospheric distance fog, HDR bloom + ACES filmic tone-mapping, MSAA, glTF skeletal animation crossfade, particles, world-space debug gizmos, bitmap HUD, sprite atlases, tilemaps, and non-blocking Linux gamepad polling).
- `crates/kardyn-runtime`: reusable simulation runtime library coordinating physics, scripting, character movement, multi-scene transitions with persistent state and save slots, dynamic entity/material/post-process mutation, deterministic camera shake, debug gizmos, animation playback/crossfade, deterministic particles, immediate-mode HUD, live stereo audio, camera follow/ray picking, hot reload, recording/replay, and determinism verification.
- `crates/kardyn-cli`: command-line tool (`run`, `test`, `capture`, `video`, `inspect`, `profile`, `init`, `package`, `mcp`) and 7-tool stdio MCP server.
- `crates/kardyn-wasm`: portable `wasm32-unknown-unknown` C-ABI module exposing scene TOML/JSON validation and parsing, deterministic RNG, tilemap collider merging, and stereo polyphonic audio synthesis.
- `web/`: zero-dependency browser runner loading `kardyn_wasm.wasm` with live TOML schema validation, 2D/3D canvas preview, and WebAudio stereo playback (built via `scripts/build-web.sh`).
- `sdk/kardyn.d.ts`: strict TypeScript declarations for gameplay scripts.
- `scripts/package-release.sh` and `scripts/build-web.sh`: build a versioned release tarball with SHA-256 checksum or compile the WebAssembly browser bundle.
- `examples/`: `bounce-2d`, `stack-3d`, `platformer-2d` (tilemap, sprite atlas, prefabs, multi-file TS, replay), `gltf-3d` (glTF mesh, PBR, shadows), `animated-3d` (3-bone skinned glTF animation, CAD pedestal `.glb`, normal/MR PBR maps, WAV audio), `foundry-3d` (CAD `convex_hull` anvil, Jolt revolute/fixed pendulum joints, sensor gate, dynamic point lights, sky gradient, skeletal crossfade blending, spark particles, HUD overlay, camera-ray picking), `citadel-3d` (two-level multi-scene transition with `world.state`, `world.moveCharacter` stair climbing, HDR bloom, ACES tone-mapping, atmospheric distance fog, stereo spatial audio, and looping music), and `sentinel-3d` (CAD twin turrets, sweeping cone spotlights, sky-tinted metallic PBR IBL, world-space debug gizmos, dynamic transform/emissive/post-process control, deterministic camera shake, and save slot checkpoints).

See [docs/architecture.md](docs/architecture.md) for architecture details, current scope, and the roadmap.

## Quickstart

```bash
cargo test --workspace

# Run headless deterministic scene tests
cargo run --bin kardyn -- test --headless examples/bounce-2d/scene.toml
cargo run --bin kardyn -- test --headless examples/stack-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/gltf-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/animated-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/foundry-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/citadel-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/sentinel-3d/scene.toml
cargo run --bin kardyn -- test --headless examples/platformer-2d/scene.toml --replay examples/platformer-2d/replay.json

# Capture offscreen PNG frames or export deterministic stereo videos (MP4/WebM/GIF/PNG sequence)
cargo run --bin kardyn -- capture examples/sentinel-3d/scene.toml --ticks 108 --out captures/sentinel-emp.png
cargo run --bin kardyn -- video examples/sentinel-3d/scene.toml --ticks 240 --width 960 --height 540 --out captures/sentinel-3d.mp4

# Launch an interactive window with live keyboard/mouse/gamepad input, real-time stereo audio, and hot reload
cargo run --bin kardyn -- run examples/sentinel-3d/scene.toml --window --record captures/my-run.json

# Bundle a verified standalone multi-scene project directory
cargo run --bin kardyn -- package examples/citadel-3d/scene.toml --verify --out dist/citadel-3d

# Profile simulation throughput or scaffold a new project
cargo run --bin kardyn -- profile examples/stack-3d/scene.toml --ticks 300
cargo run --bin kardyn -- init my-game --mode 3d

# Build and serve the WebAssembly browser runner
./scripts/build-web.sh
python3 -m http.server -d web 8080
```

For faster local incremental links on Linux, you can optionally configure `lld` or `mold` in your user `~/.cargo/config.toml`.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
