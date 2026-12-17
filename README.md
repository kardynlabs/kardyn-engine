<p align="center">
  <a href="https://github.com/youhanasheriff/kardyn/releases/download/v0.1.0/kardyn-v0.1.0-release.mp4">
    <img src="docs/media/kardyn-hero.jpg" alt="Kardyn v0.1.0 Release" width="880" />
  </a>
</p>

<h1 align="center">Kardyn</h1>

<p align="center">
  <strong>A lightweight, fast, headless-first 2D and 3D game engine powered by Rust and TypeScript.</strong><br />
  Deterministic fixed-timestep core &middot; Box2D v3 + Jolt Physics 5.7 &middot; wgpu PBR &middot; QuickJS-ng scripting &middot; CLI, MCP, and WebAssembly
</p>

<p align="center">
  <a href="https://github.com/youhanasheriff/kardyn/releases/tag/v0.1.0"><img src="https://img.shields.io/badge/release-v0.1.0%20early%20preview-38BDF8?style=flat-square" alt="Release v0.1.0" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-KCL%20v1.0-22C55E?style=flat-square" alt="Kardyn Community License" /></a>
  <a href="#core-capabilities"><img src="https://img.shields.io/badge/engine-wgpu%20%7C%20Box2D%20%7C%20Jolt-F97316?style=flat-square" alt="Engine Stack" /></a>
  <a href="web/index.html"><img src="https://img.shields.io/badge/target-native%20%2B%20wasm32-8B5CF6?style=flat-square" alt="Native and WASM" /></a>
</p>

<p align="center">
  <a href="https://github.com/youhanasheriff/kardyn/releases/download/v0.1.0/kardyn-v0.1.0-release.mp4">Watch v0.1.0 Release Video (1080p)</a>
  &nbsp;&middot;&nbsp;
  <a href="#install">Install</a>
  &nbsp;&middot;&nbsp;
  <a href="https://github.com/youhanasheriff/kardyn/releases/tag/v0.1.0">Releases</a>
  &nbsp;&middot;&nbsp;
  <a href="#license">License</a>
</p>

---

Kardyn decouples simulation from rendering so every scene can run headlessly in CI, render offscreen PNGs or 60 fps stereo videos, expose live state over JSON/MCP, or launch directly in an interactive desktop window with live hot reload.

> **Status (`v0.1.0` Early Preview):** Kardyn v0.1.0 ships a complete deterministic vertical engine with 8 runnable examples. It is not `1.0` yet; deeper 3D features (triangle-mesh level colliders, capsules, transform hierarchies, GPU instancing, GPU skinning, CSM, and HDRI skyboxes) are tracked in the [post-v0.1.0 roadmap](#roadmap-post-v010).

## Install

Install the prebuilt `kardyn` binary in one command:

```bash
curl -fsSL https://raw.githubusercontent.com/youhanasheriff/kardyn/main/install.sh | sh
```

Scaffold and run a 3D or 2D game right away:

```bash
kardyn init my-game --mode 3d
kardyn test --headless my-game/scene.toml
kardyn capture my-game/scene.toml --ticks 60 --out preview.png
kardyn run my-game/scene.toml --window
```

Installer options:
- `KARDYN_VERSION=latest` installs the newest published release tag (defaults to `v0.1.0`).
- `KARDYN_INSTALL_DIR=/custom/bin` changes the install location (defaults to `~/.local/bin`).
- Prebuilt binaries currently ship for **Linux x86_64** on the [v0.1.0 release](https://github.com/youhanasheriff/kardyn/releases/tag/v0.1.0) with SHA-256 verification.

### Development telemetry

The development CLI after v0.1.0 reports pseudonymous usage to PostHog US
by default when configured. Run `kardyn telemetry disable` before opening
a project to opt out. Exported games do not send telemetry.
See [project IDs, fingerprints and telemetry](docs/fingerprints-and-telemetry.md).

## Build and contribute

Install from source with Rust, CMake and a C++ compiler.

```bash
cargo install --locked --git https://github.com/youhanasheriff/kardyn kardyn-cli
```

See [Contributing](CONTRIBUTING.md) for local builds, tests and pull requests.

## Showcase

All four previews below were rendered deterministically by `kardyn video` directly from plain-text TOML scenes and TypeScript scripts.

| **Sentinel 3D** ([scene](examples/sentinel-3d/scene.toml) &middot; [60 fps MP4](https://github.com/youhanasheriff/kardyn/releases/download/v0.1.0/kardyn-v0.1.0-sentinel-3d.mp4)) | **Citadel 3D** ([scene](examples/citadel-3d/scene.toml) &middot; [60 fps MP4](https://github.com/youhanasheriff/kardyn/releases/download/v0.1.0/kardyn-v0.1.0-citadel-3d.mp4)) |
| :---: | :---: |
| ![Sentinel 3D](docs/media/sentinel-3d.gif) | ![Citadel 3D](docs/media/citadel-3d.gif) |
| Twin CAD `.glb` turrets, sweeping cone spotlights, sky-tinted PBR IBL, world-space debug gizmos, camera shake, EMP bloom, and save slots. | Live two-level transition (`world.loadScene`) carrying `world.state`, kinematic stair climbing, HDR bloom, distance fog, and spatial stereo audio. |
| **Foundry 3D** ([scene](examples/foundry-3d/scene.toml) &middot; [60 fps MP4](https://github.com/youhanasheriff/kardyn/releases/download/v0.1.0/kardyn-v0.1.0-foundry-3d.mp4)) | **Platformer 2D** ([scene](examples/platformer-2d/scene.toml) &middot; [60 fps MP4](https://github.com/youhanasheriff/kardyn/releases/download/v0.1.0/kardyn-v0.1.0-platformer-2d.mp4)) |
| ![Foundry 3D](docs/media/foundry-3d.gif) | ![Platformer 2D](docs/media/platformer-2d.gif) |
| CAD convex hull anvil, Jolt revolute/fixed pendulum joints, trigger sensors, skeletal crossfade blending, sparks, and camera-ray picking. | Box2D v3 merged tilemap colliders, sprite atlas rendering, deep-merged prefabs, multi-file TypeScript imports, and deterministic input replay. |

Additional examples live in [`examples/bounce-2d`](examples/bounce-2d), [`examples/stack-3d`](examples/stack-3d), [`examples/gltf-3d`](examples/gltf-3d), and [`examples/animated-3d`](examples/animated-3d).

## Core Capabilities

- **Deterministic Fixed-Timestep Core**: Simulation runs without a window or GPU, driven by a fixed clock, seeded PRNG, and sparse JSON keyboard/mouse/scroll/gamepad input logs. Re-running any scene verifies bit-exact parity across every tick, including across `world.loadScene` transitions and `world.saveSlot` / `world.loadSlot` checkpoints.
- **Unified 2D & 3D Physics**: Box2D v3 (2D) and Jolt Physics 5.7 (3D, cross-platform deterministic mode) share one API covering rigid bodies, trigger sensors (`is_sensor`), distance/revolute/fixed joints, 3D glTF/`UCX_*` convex hull colliders, collide-and-slide kinematic character movement (`world.moveCharacter` with slope projection and stair step-up), merged tilemap colliders, collision events, and raycasts.
- **Headless & Windowed `wgpu` Rendering**: 4x MSAA, 2048x2048 PCF directional shadows, 6-plane 3D frustum culling, up to 8 dynamic Cook-Torrance PBR point and cone spotlights, sky gradients with sky-tinted hemisphere PBR IBL, atmospheric distance fog, optional `Rgba16Float` HDR separable bloom + ACES filmic tone-mapping, PBR albedo/normal/ORM/emissive textures, glTF 2.0 skeletal animation with crossfade blending, billboard particles, world-space 3D debug gizmos (`world.debug.*`), and unbloomed 8x8 bitmap HUD overlays.
- **TypeScript Scripting on QuickJS-ng**: In-process TypeScript transpilation with relative imports, transactional hot reload (failed reloads leave live state untouched), deterministic `Math.random`/`Date`/`performance.now`, memory and timeout guards, runtime entity/material/post-process mutation, camera shake, and strict [`sdk/kardyn.d.ts`](sdk/kardyn.d.ts) types.
- **Spatial Stereo Audio**: Equal-power 3D panning (`world.playSoundAt`), looping music channel (`world.playMusic`), offline stereo WAV export and video audio muxing, plus live PulseAudio/PipeWire and ALSA stereo output in `--window` mode.
- **CLI, MCP, Packaging & WebAssembly**: Single `kardyn` binary, a 7-tool stdio MCP server, standalone project bundler (`kardyn package` with SHA-256 manifest), and a prebuilt `wasm32` browser runtime bundle (`kardyn-v0.1.0-wasm32.tar.gz`).

## Scene & Script Example

Scenes live in plain-text TOML (or JSON) validated against a strict schema at load time:

```toml
[scene]
name = "hello-3d"
mode = "3d"
fixed_dt = 0.016666668
gravity = [0.0, -9.81, 0.0]
seed = 42

[lighting]
sky_top = [0.02, 0.05, 0.18]
sky_horizon = [0.34, 0.14, 0.22]

[[scripts]]
path = "script.ts"

[[lights]]
name = "spot_main"
position = [-3.0, 2.5, -2.0]
direction = [0.5, -0.5, 0.7]
cone_deg = 24.0
color = [0.22, 0.88, 1.0]
intensity = 7.0
range = 14.0

[[entities]]
name = "runner"
[entities.transform]
position = [0.0, 0.6, 0.0]
[entities.body]
body_type = "kinematic"
[entities.collider]
shape = "sphere"
radius = 0.5
[entities.render]
primitive = "sphere"
color = [0.32, 0.86, 1.0, 1.0]
```

Gameplay scripts use strict TypeScript against [`sdk/kardyn.d.ts`](sdk/kardyn.d.ts):

```ts
import type { WorldApi } from "../../sdk/kardyn";

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const dx = world.input.axis("horizontal") * 4.0 * dt;
  const dz = -world.input.axis("vertical") * 4.0 * dt;
  const move = world.moveCharacter("runner", dx, -9.81 * dt, dz, {
    maxSlopeDeg: 45,
    stepHeight: 0.35,
  });

  if (move !== null) {
    world.debug.box([move.position.x, move.position.y, move.position.z], [0.6, 0.6, 0.6]);
  }
}
```

## Running the Included Examples

Clone this repository (or unpack the `v0.1.0` archive) and run any example directly with `kardyn`:

```bash
# Headless deterministic verification
kardyn test --headless examples/sentinel-3d/scene.toml
kardyn test --headless examples/citadel-3d/scene.toml
kardyn test --headless examples/foundry-3d/scene.toml
kardyn test --headless examples/platformer-2d/scene.toml --replay examples/platformer-2d/replay.json

# Capture an offscreen PNG or export a 60 fps stereo MP4
kardyn capture examples/sentinel-3d/scene.toml --ticks 108 --out sentinel.png
kardyn video examples/sentinel-3d/scene.toml --ticks 240 --width 960 --height 540 --fps 60 --out sentinel.mp4

# Launch an interactive desktop window with live input, stereo audio, and hot reload
kardyn run examples/sentinel-3d/scene.toml --window --record run.json

# Package a standalone multi-scene project bundle
kardyn package examples/citadel-3d/scene.toml --verify --out dist/citadel-3d
```

### WebAssembly Browser Runner

Download `kardyn-v0.1.0-wasm32.tar.gz` from the [v0.1.0 release](https://github.com/youhanasheriff/kardyn/releases/tag/v0.1.0), unpack it, and serve `web/`:

```bash
tar -xzf kardyn-v0.1.0-wasm32.tar.gz
python3 -m http.server -d kardyn-v0.1.0-wasm32/web 8080
```

## CLI & MCP Reference

| Command | Description |
| --- | --- |
| `kardyn run <scene> [--ticks N] [--audio-out mix.wav]` | Run headlessly and optionally export a deterministic stereo WAV mixdown. |
| `kardyn run <scene> --window [--mute] [--replay\|--record file]` | Open a `winit` + `wgpu` interactive window with live audio and hot reload. |
| `kardyn test --headless <scene> [--replay file]` | Step deterministically, run script assertions, and check bit-exact parity across two passes. |
| `kardyn capture <scene> --ticks N --out frame.png` | Render a 4x MSAA offscreen PNG frame via `wgpu`. |
| `kardyn video <scene> --out clip.mp4 [--ticks N] [--fps 60]` | Export deterministic MP4, WebM, MOV, MKV, GIF, or raw PNG sequences with stereo audio. |
| `kardyn inspect <scene> --ticks N` | Output structured JSON state (entities, lights, post-process, debug lines, audio, logs). |
| `kardyn profile <scene> --ticks N` | Measure script ms, physics ms, and simulation throughput (ticks/sec). |
| `kardyn init <dir> --mode 2d\|3d` | Scaffold a runnable project with `scene.toml`, `script.ts`, `tsconfig.json`, and `sdk/kardyn.d.ts`. |
| `kardyn package <scene> --out <dir> [--verify]` | Bundle scenes, linked levels, prefabs, scripts, meshes, textures, and audio with a SHA-256 manifest. |
| `kardyn project-id [dir]` | Create or show the persistent project UUID. |
| `kardyn verify <dir>` | Check bundle contents and compare the packaging executable. |
| `kardyn telemetry <action>` | Show status, inspect pending events, enable or disable telemetry. |
| `kardyn mcp` | Start a JSON-RPC stdio MCP server exposing `inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, and `determinism_diff`. |

## Workspace Layout

| Path | Role |
| --- | --- |
| [`crates/kardyn-core`](crates/kardyn-core) | Entity handles, `glam` math, fixed clock, seeded RNG, input replay logs, stereo WAV mixer, prefabs, tilemaps, and TOML/JSON schema validation. |
| [`crates/kardyn-audio`](crates/kardyn-audio) | Pure-Rust 64-voice stereo polyphonic mixer with equal-power panning, looping music channel, and dynamic Linux PulseAudio/ALSA output sink. |
| [`crates/kardyn-physics`](crates/kardyn-physics) | Unified 2D (Box2D v3) and 3D (Jolt Physics 5.7) physics layer with sensors, joints, glTF/`UCX_*` convex hulls, and kinematic character sweeps. |
| [`crates/kardyn-script`](crates/kardyn-script) | Embedded QuickJS-ng (`rquickjs`) runtime, in-process SWC TypeScript transpiler, relative imports, and transactional hot reload. |
| [`crates/kardyn-render`](crates/kardyn-render) | Shared `wgpu` renderer (MSAA, PCF shadows, frustum culling, point/spot PBR lights, sky IBL, HDR bloom + ACES, fog, skeletal crossfade, debug gizmos, HUD, gamepad). |
| [`crates/kardyn-runtime`](crates/kardyn-runtime) | Simulation runtime library uniting physics, scripting, multi-scene transitions, save slots, camera shake, hot reload, recording/replay, and determinism checks. |
| [`crates/kardyn-cli`](crates/kardyn-cli) | `kardyn` CLI binary and 7-tool stdio MCP server. |
| [`crates/kardyn-wasm`](crates/kardyn-wasm) | `wasm32-unknown-unknown` C-ABI crate exposing scene parsing/validation, deterministic RNG, tilemap collider merging, and stereo audio synthesis. |
| [`sdk/kardyn.d.ts`](sdk/kardyn.d.ts) | Strict TypeScript type definitions for gameplay scripts. |
| [`web/`](web/) | Zero-dependency HTML5 Canvas + WebAudio runner loading `kardyn_wasm.wasm`. |
| [`scripts/`](scripts/) | `package-release.sh` (versioned release tarball + SHA-256) and `build-web.sh` (WASM browser bundle). |

See [docs/architecture.md](docs/architecture.md) for deep technical details and completed milestones 1 through 6.

## Roadmap (Post-v0.1.0)

Planned work toward `v0.2` / `v0.5` for large, complex 3D games:

- **3D Physics & Scene Graph**: Static glTF triangle-mesh (`trimesh`) level colliders, capsule colliders, collision layers/masks, continuous collision detection (CCD), and parent-child transform hierarchies with skeletal bone sockets.
- **3D Rendering & Scale**: Retained GPU static mesh buffers and instancing, GPU skeletal skinning, Cascaded Shadow Maps (CSM) + spotlight shadows, HDRI/cubemap IBL skyboxes, sorted alpha transparency and `MASK` alpha cutoff, and SSAO.
- **Platforms, Audio & Tooling**: Prebuilt macOS and Windows release binaries, OGG/Vorbis streaming alongside WAV, and an interactive free-fly debug camera with collider overlays in `--window` mode.

## License

Kardyn is source-available under the [Kardyn Community License v1.0](LICENSE).
It adapts [Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0) with
different distribution and contribution terms.
You can build and sell games for free. Your game code and assets stay yours.

If you modify the engine for a commercial game, [submit your engine changes](COMMERCIAL-USE.md)
and sign the [CLA](CLA.md) before commercial distribution or monetization.
You can ship without waiting for a merge. Standalone engine redistribution
and rebranding are restricted.

The installer defaults to [v0.1.0](https://github.com/youhanasheriff/kardyn/tree/v0.1.0).
That release and its video predate the community license. Its source remains
available under MIT or Apache-2.0.
