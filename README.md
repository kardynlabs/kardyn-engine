<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/kardyn-on-dark.svg">
    <img alt="Kardyn Engine" width="315" src="docs/brand/kardyn-on-light.svg">
  </picture>
</p>

<p align="center">
  <strong>A lightweight, fast, agent-first, headless-first 2D and 3D game engine powered by Rust and TypeScript.</strong><br />
  Deterministic fixed-timestep core &middot; Box2D v3 + Jolt Physics 5.7 &middot; wgpu PBR &middot; QuickJS-ng scripting &middot; CLI, MCP, and WebAssembly
</p>

<p align="center">
  <a href="https://github.com/kardynlabs/kardyn-engine/releases/latest"><img src="https://img.shields.io/github/v/release/kardynlabs/kardyn-engine?style=flat-square&amp;color=38BDF8" alt="Latest release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-KCL%20v1.0-22C55E?style=flat-square" alt="Kardyn Community License" /></a>
  <a href="#core-capabilities"><img src="https://img.shields.io/badge/engine-wgpu%20%7C%20Box2D%20%7C%20Jolt-F97316?style=flat-square" alt="Engine Stack" /></a>
  <a href="https://kardynlabs.github.io/kardyn-engine/"><img src="https://img.shields.io/badge/live%20demo-play%20in%20browser-8B5CF6?style=flat-square" alt="Playable Browser Demos" /></a>
</p>

<p align="center">
  <a href="#install">Install CLI</a>
  &nbsp;&middot;&nbsp;
  <a href="https://kardynlabs.github.io/kardyn-engine/">Live Browser Demos</a>
  &nbsp;&middot;&nbsp;
  <a href="#showcase">Showcase</a>
  &nbsp;&middot;&nbsp;
  <a href="https://github.com/kardynlabs/kardyn-engine/releases/latest">Releases</a>
  &nbsp;&middot;&nbsp;
  <a href="#license">License</a>
</p>

## Install

Configured CLI builds report pseudonymous project activity to PostHog US by default. To opt out, tell your agent to run `kardyn telemetry disable` before creating a project. [What gets sent](#development-telemetry)

### Give your agent a game to build

Copy this prompt into a coding agent with terminal access in an empty workspace. The Kardyn CLI includes a playable starter, the TypeScript API and replay inputs.

```text
Build me a playable 2D arcade game called Neon Relay with Kardyn v0.29.0.
Use the terminal. Check kardyn --version first. If needed, install the CLI
for my OS using https://kardynlabs.github.io/docs/v0.29.0/guides/installation
and verify the version. Keep existing projects and other installs intact.
Run kardyn telemetry status and respect my existing telemetry settings.

Run kardyn init neon-relay --template signal-drift in a fresh workspace.
Enter neon-relay and read AGENTS.md. Rename the game, give it a neon palette
and add a FLAWLESS badge to the results screen for zero-hit wins.

Run kardyn validate . and playtest with the bundled inputs.
kardyn test --headless scene.toml --replay replay.json --ticks 420
kardyn inspect scene.toml --replay replay.json --ticks 420 --compact
Check for SIGNAL LOCKED, zero hits and the badge. Fix failures and rerun.

Launch kardyn run scene.toml --window for me if a display is available.
Give me the controls, project path, test results and command to play again.
```

### Install the CLI yourself

Run the block for your platform. It installs the stable CLI and adds it to the current shell. Check for `kardyn 0.29.0` before creating a game.

**Linux and macOS**

```sh
curl -fsSL https://raw.githubusercontent.com/kardynlabs/kardyn-engine/v0.29.0/install.sh | KARDYN_VERSION=v0.29.0 sh
export PATH="$HOME/.local/bin:$PATH"
kardyn --version
```

**Windows PowerShell**

```powershell
$env:KARDYN_VERSION="v0.29.0"; irm https://raw.githubusercontent.com/kardynlabs/kardyn-engine/v0.29.0/install.ps1 | iex
$env:Path = "$HOME\.kardyn\bin;$env:Path"
kardyn --version
```

### Play the starter

Use a fresh directory. These commands run Signal Drift with its original artwork and rules. Skip the last line on a machine without a display.

```sh
kardyn init neon-relay --template signal-drift
cd neon-relay
kardyn validate .
kardyn test --headless scene.toml --replay replay.json --ticks 420
kardyn run scene.toml --window
```

Press Enter to start. Move with WASD or the arrow keys, dash with Space and pause with P. [Customize the game](https://kardynlabs.github.io/docs/v0.29.0/guides/make-signal-drift) or see [installer options](#installer-options).

## See Kardyn in action

https://github.com/user-attachments/assets/6806f088-79d5-4bf5-8d5a-4797446c117a

---

Kardyn is built agent-first and headless-first, decoupling simulation from rendering so every scene can be inspected, driven, and tested over JSON/MCP or CI, render offscreen PNGs or 60 fps stereo videos, export directly to the browser or a standalone native binary, or launch in an interactive desktop window with live hot reload.

> **New in [v0.29.0](https://github.com/kardynlabs/kardyn-engine/releases/tag/v0.29.0)** Check that a desktop game still runs after you move it away from its source folder. Follow the [validation guide](docs/v0.29.0.md) to compare replays and track memory across a simulated day.

**[Try v1.0.0-rc.2](https://github.com/kardynlabs/kardyn-engine/releases/tag/v1.0.0-rc.2)** on a copy of your project. Test [desktop reflections, camera zoom and rounded HUD panels](docs/environment.md#desktop-planar-reflections-in-rc2) or [check interrupted saves on Linux](docs/upgrade-checks.md#test-interrupted-saves-on-linux). Stable installs stay on v0.29.0.

Ask your agent to install the preview with `KARDYN_VERSION=v1.0.0-rc.2` and a separate `KARDYN_INSTALL_DIR`. Verify the installed CLI prints `kardyn 1.0.0-rc.2`. Desktop CLI [telemetry](docs/fingerprints-and-telemetry.md) is on by default. Run `kardyn telemetry disable` before opening a project to opt out. Follow the [release candidate checklist](https://kardynlabs.github.io/docs/guide/road-to-1-0#release-candidate-rehearsal) and [share your results](https://github.com/kardynlabs/kardyn-engine/issues/85).

### Browser player and crossplay in v0.18.0

Export skeletal animation, menus and persistent scenes with the [browser player](docs/browser.md). Race a native Sparkshift host from a browser with the [WebSocket client](docs/browser.md#sparkshift-crystal-race). See the [v0.18.0 upgrade notes](docs/v0.18.0.md).

### Native gameplay systems in v0.12.0

Use [inventory and equipment](docs/inventory.md) to move items between owners, swap gear and save progress. Define [abilities and status effects](docs/abilities.md) with fixed-tick cooldowns. Use [`onAfterFixedUpdate`](docs/combat.md) to update the HUD and play impact sounds after combat and collision callbacks on the same tick.

### Project architecture in v0.13.0

Run `kardyn validate examples/citadel-3d --affected-by assets/sanctum_obelisk.glb` to [trace dependencies](docs/project-validation.md) through both levels. Run `kardyn test --headless examples/citadel-3d/scene.toml` to see the courtyard load the sanctum in the background and [carry a relic through the portal](docs/scene-transitions.md). Native projects can attach [components and send events](docs/components.md), reuse [entity pools](docs/entity-pools.md) and load [older save formats](docs/inventory.md).

### Native animation and physics in v0.14.0

Run `kardyn test --headless examples/third-person-3d/impact.toml` to verify [contact reactions](docs/impacts.md) with [blend trees and masked layers](docs/animation-mixing.md), [foot placement](docs/ik.md) and [animation cues](docs/animation-motion.md). Add `--physics-debug` to a capture to see collider outlines and contact normals.

### Rendering and profiling in v0.15.0

[Caldera](examples/sanctuary-3d/CALDERA.md) combines heightfield terrain, a local reflection probe and particle curves. Run `kardyn capture examples/sanctuary-3d/caldera.toml --ticks 60 --out caldera.png` with the native build. Use the [graphics settings](docs/quality.md), [profiler](docs/profiling.md) and [large-scene checks](docs/benchmarks/stress-scenes.md) to compare workloads on your machine.

### Native audio, menus and input in v0.16.0

See the [v0.16.0 upgrade notes](docs/v0.16.0.md) for compatibility and platform limits.

Try the [top-down 2D starter](docs/top-down-2d.md) and [Soundcheck](examples/soundcheck-2d/README.md). The native SDK adds [menu controls](docs/menu-controls.md), [input profiles](docs/input-profiles.md), [audio mixing with music transitions](docs/audio-mixing.md) and [WAV streaming](docs/audio-streaming.md). Use the [listener profile](examples/soundcheck-2d/README.md#listener-profile) for [text entry](docs/text-input.md), scrolling and [localization](docs/localization.md).

Run these commands from the extracted desktop archive. On Windows, use `.\kardyn.exe`.

```sh
./kardyn init relay-garden --template top-down-2d
./kardyn run examples/soundcheck-2d/scene.toml --window
```

### Native multiplayer in v0.17.0

From the extracted desktop archive, start a two-player Sparkshift Crystal Race against a bot.

- Linux and macOS: `./examples/sparkshift/sparkshift host --bot`
- Windows PowerShell: `.\examples\sparkshift\sparkshift.exe host --bot`

The native preview supports two to eight players on trusted private networks. The [multiplayer guide](docs/multiplayer.md) covers LAN play, 2D and 3D replication, [hosted TypeScript](docs/network-scripting.md) and loopback tests. The hosted maze remains single-player. A separate [browser race client](docs/browser.md#sparkshift-crystal-race) can join a v0.18.0 host. See the [v0.17.0 upgrade notes](docs/v0.17.0.md) for compatibility and limits.

## Try a 3D game

Create the third-person starter and inspect the combat result at tick 139.

```bash
kardyn init my-game --template third-person-3d
kardyn test --headless my-game/scene.toml --replay my-game/abilities.json
kardyn inspect my-game/scene.toml --replay my-game/abilities.json --ticks 139 --entity courier --entity drone --compact
kardyn capture my-game/scene.toml --replay my-game/abilities.json --ticks 139 --out preview.png
kardyn run my-game/scene.toml --window
```

## Installer options

- Set `KARDYN_VERSION` to a specific tag or use `KARDYN_VERSION=latest` for GitHub's latest stable release. To try a prerelease, specify its exact tag.
- `KARDYN_INSTALL_DIR=/custom/bin` changes the install location (defaults to `~/.local/bin` on Unix and `%USERPROFILE%\.kardyn\bin` on Windows).

For extra examples, the standalone SDK and offline guides, get the optional [full release archive](https://github.com/kardynlabs/kardyn-engine/releases/tag/v0.29.0).

Native downloads support Linux (x86_64), macOS (Apple silicon and Intel) and Windows (x86_64). The separate wasm32 archive contains the browser runtime and the Sparkshift Crystal Race web client. Use the matching native archive for the host executable. All archives have SHA-256 checksums. See [signature verification](docs/fingerprints-and-telemetry.md#release-signatures) for the native executables.

### Development telemetry

Check `kardyn telemetry status` to see whether your build is configured and enabled. On first use, the CLI shows a notice and queues events locally. A later command can upload them. Use `kardyn telemetry inspect` to review the queue or `kardyn telemetry disable` to clear it and opt out. Exported games do not send telemetry. See [project IDs, fingerprints and telemetry](docs/fingerprints-and-telemetry.md).

## Build and contribute

Building from source requires Rust 1.95 or newer, CMake and a C++ compiler.

```bash
cargo install --locked --git https://github.com/kardynlabs/kardyn-engine kardyn-cli
```

See [Contributing](CONTRIBUTING.md) for the branch and pull request workflow, local CI checks, and maintainer merge policy.

## Agent Skills

Kardyn ships reusable Agent Skills (`SKILL.md`) for coding agents and contributors:

- [`skills/kardyn-game-dev`](skills/kardyn-game-dev/SKILL.md): scaffold, script, visually verify, and package 2D/3D games.
- [`skills/kardyn-mcp-testing`](skills/kardyn-mcp-testing/SKILL.md): closed-loop testing and visual debugging through `kardyn mcp` and headless CLI commands.
- [`skills/kardyn-contribute`](skills/kardyn-contribute/SKILL.md): engine crate architecture, branch/PR workflow, local CI gates, and CLA checklist.

## Showcase

All previews below were rendered deterministically by `kardyn video` directly from plain-text TOML scenes and TypeScript scripts.

| **Flappy Bird 3D** ([scene](examples/flappy-bird-3d/scene.toml) &middot; [script](examples/flappy-bird-3d/script.ts)) | **Flappy Bird 2D** ([scene](examples/flappy-bird/scene.toml) &middot; [script](examples/flappy-bird/script.ts)) |
| :---: | :---: |
| ![Flappy Bird 3D](docs/media/flappy-bird-3d.gif) | ![Flappy Bird 2D](docs/media/flappy-bird-2d.gif) |
| PBR-textured glTF songbird with articulated flapping wings, bolted emerald pipes, milled gold coins, soft PCF shadows, OGG music, and genuine 6-DOF Jolt3D `convex_hull` pipe deflection, bounce, tumble, and roll physics. | Box2D v3 flight physics, multi-layer parallax skies and hills, spinning collectible coins in every pipe gap, particle bursts, WAV audio buses, anti-aliased TrueType HUD, and bit-exact deterministic replay. |
| **Sanctuary 3D** ([scene](examples/sanctuary-3d/scene.toml) &middot; [60 fps video](#60-fps-showcase-video)) | **Bastion 3D** ([scene](examples/bastion-3d/scene.toml) &middot; [Download MP4](https://github.com/kardynlabs/kardyn-engine/releases/download/v0.2.0/kardyn-v0.2.0-bastion-3d.mp4)) |
| :---: | :---: |
| ![Sanctuary 3D](docs/media/sanctuary-3d.gif) | ![Bastion 3D](docs/media/bastion-3d.gif) |
| 2-cascade CSM shadows, shadow-casting spotlight, equirectangular twilight skybox + prefiltered IBL, sorted translucent glass, alpha-masked bronze lattices, GPU skinning, and SSAO. | Static Jolt `trimesh` courtyard and ramp, upright `capsule` hero with parented attachments, animated `parent_bone` socket, collision layers/masks + CCD, and 6 GPU-instanced CAD turrets. |
| **Sentinel 3D** ([scene](examples/sentinel-3d/scene.toml) &middot; [Download MP4](https://github.com/kardynlabs/kardyn-engine/releases/download/v0.1.0/kardyn-v0.1.0-sentinel-3d.mp4)) | **Citadel 3D** ([scene](examples/citadel-3d/scene.toml) &middot; [Download MP4](https://github.com/kardynlabs/kardyn-engine/releases/download/v0.1.0/kardyn-v0.1.0-citadel-3d.mp4)) |
| ![Sentinel 3D](docs/media/sentinel-3d.gif) | ![Citadel 3D](docs/media/citadel-3d.gif) |
| Twin CAD `.glb` turrets, sweeping cone spotlights, sky-tinted PBR IBL, world-space debug gizmos, camera shake, EMP bloom, and save slots. | Live two-level transition (`world.loadScene`) carrying `world.state`, kinematic stair climbing, HDR bloom, distance fog, and spatial stereo audio. |
| **Foundry 3D** ([scene](examples/foundry-3d/scene.toml) &middot; [Download MP4](https://github.com/kardynlabs/kardyn-engine/releases/download/v0.1.0/kardyn-v0.1.0-foundry-3d.mp4)) | **Platformer 2D** ([scene](examples/platformer-2d/scene.toml) &middot; [Download MP4](https://github.com/kardynlabs/kardyn-engine/releases/download/v0.1.0/kardyn-v0.1.0-platformer-2d.mp4)) |
| ![Foundry 3D](docs/media/foundry-3d.gif) | ![Platformer 2D](docs/media/platformer-2d.gif) |
| CAD convex hull anvil, Jolt revolute/fixed pendulum joints, trigger sensors, skeletal crossfade blending, sparks, and camera-ray picking. | Box2D v3 merged tilemap colliders, sprite atlas rendering, deep-merged prefabs, multi-file TypeScript imports, and deterministic input replay. |

### 60 fps showcase video

[Beacon 03](examples/third-person-3d/README.md) is a native third-person course with sprinting, jumping, dodging and a collision-aware orbit camera. Arm a drone and land three punches in the [melee drill](docs/combat.md). Equip the [pulse gauntlet](docs/inventory.md) to clear it in two hits, or combine [Ignite and Overdrive](docs/abilities.md) for a burn followed by one boosted strike. The [animation state machine](docs/animation.md) blends six courier clips. In [Signal Duel](examples/third-person-3d/README.md#signal-duel), a [sentry](docs/npcs.md) patrols the rooftop, gives chase and fights back.

[East Dock 07](examples/fps-3d/README.md) is a first-person combat drill with Jolt capsule movement, a camera-relative carbine and five armored targets. [Watch the 720p60 replay](showcase/fps-3d-showcase.mp4).

<details>
<summary>Sanctuary 3D (60 fps)</summary>

https://github.com/user-attachments/assets/616bc484-7672-47db-8490-425e2b78a835

</details>

Additional examples live in [`examples/bounce-2d`](examples/bounce-2d), [`examples/stack-3d`](examples/stack-3d), [`examples/gltf-3d`](examples/gltf-3d), and [`examples/animated-3d`](examples/animated-3d).

## Core Capabilities

- **Deterministic Fixed-Timestep Core**: Simulation runs without a window or GPU, driven by a fixed clock, seeded PRNG, and sparse JSON keyboard/mouse/scroll/gamepad input logs. Re-running any scene verifies bit-exact parity across every tick, including across `world.loadScene` transitions and `world.saveSlot` / `world.loadSlot` checkpoints.
- **Unified 2D & 3D Physics**: Box2D v3 (2D) and Jolt Physics 5.7 (3D, cross-platform deterministic mode) share one API covering 6-DOF rigid bodies (`world.setAngularVelocity`, `world.applyAngularImpulse`), box/sphere/circle/capsule/plane colliders, 3D glTF/`UCX_*` convex hulls, static 3D glTF triangle-mesh (`trimesh`) level colliders, collision layers and bitmasks (`layer`, `mask`), continuous collision detection (`ccd`), trigger sensors (`is_sensor`), distance/revolute/fixed joints, collide-and-slide kinematic character movement (`world.moveCharacter`), merged tilemap colliders, collision events, and raycasts.
- **Scene Graph & Bone Sockets**: Parent-child transform hierarchies (`parent`, `world.setParent`) with topological world transform propagation and animated glTF skeletal bone sockets (`parent_bone`).
- **[Controls and preferences](docs/game-systems.md)**. Bind keyboard, mouse and controller buttons to named actions. Store player preferences separately from game saves. Trigger short rumble pulses on supported Linux and Windows XInput controllers.
- **[Desktop menus](docs/architecture.md#desktop-menus)**. Use flex and grid layouts, labels, buttons and sliders with keyboard focus, pointer input and [per-scene fonts](docs/architecture.md#native-hud-fonts). Try the pause menu in [Relay 07](examples/relay-3d/README.md).
- **Headless & Windowed `wgpu` Rendering**: 4x MSAA, 3-layer 2048x2048 shadow array (2-cascade CSM directional shadows + primary spotlight perspective shadow map with four bilinear PCF samples), retained static GPU mesh cache with hardware instancing, GPU skeletal skinning via joint-matrix storage buffers, equirectangular skybox dome with 5-mip prefiltered diffuse/specular IBL and grounded hemisphere ambient attenuation, Screen-Space Ambient Occlusion (SSAO), back-to-front sorted `blend` alpha transparency and `mask` alpha cutoff, 6-plane 3D frustum culling, up to 64 clustered Cook-Torrance PBR point and cone spotlights, atmospheric distance fog with solar in-scattering, `Rgba16Float` HDR separable bloom + ACES filmic tone-mapping, PBR albedo/normal/ORM/emissive maps, billboard particles, world-space debug gizmos (`world.debug.*`), anti-aliased TrueType HUD text and framed panels (`world.ui.*`), and interactive `--window` debug tools (`F1` free-fly camera, `F2` collider wireframes, [F3 frame-time graph](docs/frame-timing.md), `F5`/`F6` pause and single-step).
- **TypeScript Scripting on QuickJS-ng**: In-process TypeScript transpilation with relative imports, transactional hot reload, deterministic `Math.random`/`Date`/`performance.now`, memory and timeout guards, runtime entity/material/post-process/parent mutation, camera shake, and strict [`sdk/kardyn.d.ts`](sdk/kardyn.d.ts) types.
- **Spatial Stereo Audio**: WAV and OGG/Vorbis decoding, equal-power camera-oriented 3D panning (`world.playSoundAt`), [music fades and spatial sound radii](docs/game-systems.md#music-and-spatial-sound), runtime `master`/`sfx`/`music` bus volumes (`world.setAudioBusVolume`), offline stereo WAV export and video audio muxing, plus live PulseAudio/PipeWire, ALSA, CoreAudio (macOS), and WASAPI (Windows) stereo output in `--window` mode.
- **CLI, MCP, Exports, Signed Releases & WebAssembly**: Single signed `kardyn` binary (`kardyn verify` with built-in Ed25519 release public key), an eight-tool stdio MCP server, standalone project bundler (`kardyn package`), playable static web export (`kardyn export --web`), single-binary native game export (`kardyn export --native`), and a prebuilt `wasm32` browser runtime bundle (`kardyn-v0.18.0-wasm32.tar.gz`).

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
skybox = "assets/twilight_skybox.png"
ibl_intensity = 1.2

[post_process]
tonemap = true
bloom_intensity = 0.35
ssao_intensity = 0.9

[[scripts]]
path = "script.ts"

[[lights]]
name = "spot_main"
position = [-3.0, 5.5, 2.0]
direction = [0.4, -0.85, -0.3]
cone_deg = 30.0
shadow_caster = true
color = [0.35, 0.88, 1.0]
intensity = 18.0
range = 16.0

[[entities]]
name = "hero"
transform = { position = [0.0, 1.0, 0.0] }
body = { body_type = "kinematic", fixed_rotation = true }
collider = { shape = "capsule", radius = 0.38, half_height = 0.55, layer = 1, mask = 1 }
render = { primitive = "capsule", color = [0.32, 0.86, 1.0, 1.0] }
```

Gameplay scripts use strict TypeScript against [`sdk/kardyn.d.ts`](sdk/kardyn.d.ts):

```ts
import type { WorldApi } from "../../sdk/kardyn";

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const dx = world.input.axis("horizontal") * 4.0 * dt;
  const dz = -world.input.axis("vertical") * 4.0 * dt;
  const move = world.moveCharacter("hero", dx, -9.81 * dt, dz, {
    maxSlopeDeg: 45,
    stepHeight: 0.35,
  });

  if (move !== null) {
    world.debug.box([move.position.x, move.position.y, move.position.z], [0.5, 0.9, 0.5]);
  }
}
```

## Running the Included Examples

Use the CLI and examples from the same release. For a source checkout, run `cargo build --release --locked --bin kardyn` and use `target/release/kardyn` for the commands below.

```bash
# Native character scenes. In the duel, move with A/D, roll with Q and strike with J.
kardyn run examples/third-person-3d/scene.toml --window
kardyn run examples/third-person-3d/duel.toml --window
kardyn test --headless examples/third-person-3d/duel.toml --replay examples/third-person-3d/duel.json

# Play 3D or 2D Flappy Bird interactively with live audio and hot reload
kardyn run examples/flappy-bird-3d/scene.toml --window
kardyn run examples/flappy-bird/scene.toml --window

# Native timing game with a jointed target and three couriers
# Press P to pause and adjust the volume by keyboard or mouse.
kardyn run examples/relay-3d/scene.toml --window
kardyn test --headless examples/relay-3d/scene.toml --replay examples/relay-3d/replay.json

# Headless deterministic verification
kardyn test --headless examples/flappy-bird-3d/scene.toml --replay examples/flappy-bird-3d/replay.json
kardyn test --headless examples/flappy-bird/scene.toml --replay examples/flappy-bird/replay.json
kardyn test --headless examples/sanctuary-3d/scene.toml
kardyn test --headless examples/bastion-3d/scene.toml
kardyn test --headless examples/sentinel-3d/scene.toml
kardyn test --headless examples/citadel-3d/scene.toml
kardyn test --headless examples/foundry-3d/scene.toml
kardyn test --headless examples/platformer-2d/scene.toml --replay examples/platformer-2d/replay.json

# Capture an offscreen PNG or export a 60 fps stereo MP4
kardyn capture examples/flappy-bird-3d/scene.toml --ticks 206 --width 1280 --height 720 --out flappy3d.png
kardyn video examples/flappy-bird-3d/scene.toml --replay examples/flappy-bird-3d/replay.json --ticks 840 --width 1280 --height 720 --fps 60 --out flappy3d.mp4

# Package a standalone multi-scene project bundle and verify signature
kardyn package examples/sanctuary-3d/scene.toml --verify --out dist/sanctuary-3d
```

### Playable browser export

The [v0.18.0 browser player](docs/browser.md) adds skeletal animation, gameplay systems, menus, persistent scene changes and a WebSocket client for Sparkshift Crystal Race. Re-export existing games with the new CLI and [check seeded replays](docs/v0.18.0.md).

Export a scene as a static site with native browser ES modules, sprites, textured 3D meshes, fixed-step physics, keyboard/touch controls, and WebAudio. No npm install or bundler is needed.

```bash
kardyn export --web examples/flappy-bird/scene.toml --out site/flappy-2d --title "Flappy Kardyn 2D"
kardyn export --web examples/flappy-bird-3d/scene.toml --out site/flappy-3d
kardyn export --web examples/fps-3d/scene.toml --out site/fps-3d --title "East Dock 07"
python3 -m http.server -d site 8080
```

Open `http://localhost:8080/flappy-2d/`, `/flappy-3d/`, or `/fps-3d/` (or play them live at [kardynlabs.github.io/kardyn-engine](https://kardynlabs.github.io/kardyn-engine/)). For Flappy demos, Space, click, or touch flaps and R restarts. For East Dock 07, click to lock mouse aim, move with WASD, fire with LMB, aim with RMB, reload with R, jump with Space, crouch with C, and restart with F8. Audio starts on the first interaction. The output directory must be empty. Each export includes a resolved `scene.json`, transitive assets under `assets/`, transpiled `.js` modules, and a SHA-256 `manifest.json`. If `./scripts/build-web.sh` has been run, the built WASM module is also copied; gameplay runs independently of it.

Canvas draws sprites, tiles and the HUD. For 3D meshes the player tries WebGPU, WebGL and then Canvas. Browser physics uses a separate JavaScript solver and approximates mesh colliders by their bounds. Check gameplay on each target.

The `Playable web demos` workflow exports Flappy 2D, Flappy 3D, and East Dock 07 and publishes a switchable landing page using free GitHub Pages. The selector also links to [Sparkshift](https://kardynlabs.github.io/website/demo/sparkshift/), a portrait maze chase hosted on the Kardyn website. Swipe or use WASD or the arrow keys to steer. Select **GitHub Actions** as the repository's Pages source, then run the workflow or push changes to `web/`, `examples/flappy-bird*`, or `examples/fps-3d` on `main`.

Runtime checks can also run without a browser:

```bash
node --test web/tests/runtime.test.mjs
KARDYN_WEB_EXPORTS='["/absolute/site/flappy-2d","/absolute/site/flappy-3d","/absolute/site/fps-3d"]' node --test web/tests/runtime.test.mjs
```

## CLI & MCP Reference

| Command | Description |
| --- | --- |
| `kardyn run <scene> [--ticks N] [--audio-out mix.wav]` | Run headlessly and optionally export a deterministic stereo WAV mixdown. |
| `kardyn run <scene.toml> --editor` | [Select, move, rotate and scale scene entities](docs/architecture.md#desktop-scene-editor) in a native window. |
| `kardyn run <scene> --window [--mute] [--replay\|--record file]` | Open a `winit` + `wgpu` interactive window with live audio and hot reload. |
| `kardyn test --headless <scene> [--replay file]` | Step deterministically, run script assertions, and check bit-exact parity across two passes. |
| `kardyn capture <scene> --ticks N --out frame.png` | Render an offscreen PNG via `wgpu`. Add `--compare baseline.png` for a [visual regression check](#compare-captures). |
| `kardyn export --android <scene> --out <dir>` | Generate an [Android Gradle project](docs/android.md) with game assets, native Rust runtime and APK/AAB build tasks. |
| `kardyn export --ios <scene> --out <dir>` | Generate an [iOS project](docs/ios.md) with a Swift Metal host and an XCFramework build for ARM64 devices and simulators. |
| `kardyn export --web <scene> --out <dir> [--title <title>]` | Export a playable static browser site with assets and a SHA-256 manifest. |
| `kardyn export --native <scene> --out <binary> [--title <title>]` | Export a standalone single-binary native game with an embedded SHA-256 verified payload. |
| `kardyn video <scene> --out clip.mp4 [--ticks N] [--fps 60]` | Export deterministic MP4, WebM, MOV, MKV, GIF, or raw PNG sequences with stereo audio. |
| `kardyn inspect <scene> --ticks N` | Output structured JSON state (entities, lights, post-process, debug lines, audio, logs). |
| `kardyn import <file.gltf or file.glb> --out <dir>` | [Create or update a portable 3D scene](docs/architecture.md#portable-gltf-import) from Blender or Sculta. |
| `kardyn bench <scene> [--replay input.json] [--warmup N] [--samples N] [--render]` | [Benchmark complete runs](docs/benchmarks/README.md) with deterministic checks, JSON timings and optional offscreen frame percentiles. |
| `kardyn profile <scene> --ticks N` | Measure script ms, physics ms, and simulation throughput (ticks/sec). |
| `kardyn init <dir> --mode 2d\|3d` | Scaffold a runnable project with `scene.toml`, `script.ts`, `tsconfig.json`, `sdk/kardyn.d.ts`, `AGENTS.md`, `.mcp.json`, and `.agents/skills/`. |
| `kardyn skills install [dir] [--force]` | Install or update the bundled Kardyn agent skills, `AGENTS.md`, and `.mcp.json` in an existing project directory. |
| `kardyn package <scene> --out <dir> [--verify]` | Bundle scenes, linked levels, prefabs, scripts, meshes, skyboxes, textures, and audio with a SHA-256 manifest. |
| `kardyn validate <scene> [--target desktop\|web] [--json]` | Check dependencies and [platform support](docs/target-validation.md). |
| `kardyn upgrade [dir] [--apply] [--json]` | Preview a [metadata upgrade](docs/v0.24.0.md) or back up and migrate a project UUID. |
| `kardyn project-id [dir]` | Create or show the persistent project UUID. |
| `kardyn verify <dir> [--signature file]` | Check bundle contents, compare the packaging executable, and verify Ed25519 release signatures. |
| `kardyn telemetry <action>` | Show status, inspect pending events, enable or disable telemetry. |
| `kardyn order-check <scene> [--ticks N] [--replay FILE]` | Report competing state writes and melee requests from different scripts on the same tick. Available from v1.0.0-beta. |
| `kardyn mcp` | Start a JSON-RPC stdio MCP server exposing `inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, `order_check`, and `determinism_diff`. |

### Compare captures

Use the same renderer, resolution, scene, tick and input replay for both frames. The first comparison below passes. The second intentionally fails because the ball has moved. Both save the new image for inspection.

```sh
kardyn capture examples/bounce-2d/scene.toml --ticks 1 --out captures/base.png
kardyn capture examples/bounce-2d/scene.toml --ticks 1 --out captures/same.png --compare captures/base.png
kardyn capture examples/bounce-2d/scene.toml --ticks 45 --out captures/moved.png --compare captures/base.png
```

A pixel counts once if any red, green, blue or alpha channel changes by more than `--pixel-threshold` (0 to 255). The command reports the changed pixel count, total and ratio. It exits with an error if that ratio exceeds `--max-diff-ratio` (0 to 1). Both thresholds default to zero and require `--compare`. For example, `--pixel-threshold 2 --max-diff-ratio 0.001` allows up to 0.1% of pixels to exceed a two-level channel difference. The baseline must be a separate PNG with matching dimensions.

## Workspace Layout

| Path | Role |
| --- | --- |
| [`crates/kardyn-core`](crates/kardyn-core) | Entity handles, `glam` math, fixed clock, seeded RNG, input replay logs, stereo WAV mixer, prefabs, tilemaps, and TOML/JSON schema validation. |
| [`crates/kardyn-audio`](crates/kardyn-audio) | Pure-Rust 64-voice stereo polyphonic mixer with equal-power panning, looping music channel, and native Linux (PulseAudio/ALSA), macOS (CoreAudio), and Windows (WASAPI) output sinks. |
| [`crates/kardyn-physics`](crates/kardyn-physics) | Unified 2D (Box2D v3) and 3D (Jolt Physics 5.7) physics layer with trimeshes, heightfield terrains, capsules, collision layers/masks, CCD, sensors, joints, convex hulls, and character sweeps. |
| [`crates/kardyn-script`](crates/kardyn-script) | Embedded QuickJS-ng (`rquickjs`) runtime, in-process SWC TypeScript transpiler, relative imports, and transactional hot reload. |
| [`crates/kardyn-render`](crates/kardyn-render) | Shared `wgpu` renderer (MSAA, 2-cascade CSM + spotlight shadows, retained GPU instancing, GPU skinning with crossfades, heightfield terrain caching, ribbon trails, F4 entity inspector, equirectangular skybox IBL, SSAO, sorted alpha blend + mask, HDR bloom + ACES, fog, debug gizmos, HUD, gamepad). |
| [`crates/kardyn-runtime`](crates/kardyn-runtime) | Simulation runtime library uniting physics, scripting, parent-child hierarchies + bone sockets, persistent particle emitters and motion trails, multi-scene transitions, save slots, camera shake, hot reload, recording/replay, and determinism checks. |
| [`crates/kardyn-cli`](crates/kardyn-cli) | `kardyn` CLI binary, Ed25519 verification, and eight-tool stdio MCP server. |
| [`crates/kardyn-mobile`](crates/kardyn-mobile) | Android and iOS runtime with touch input, lifecycle handling and script error recovery. Stereo output on Android. |
| [`crates/kardyn-wasm`](crates/kardyn-wasm) | `wasm32-unknown-unknown` C-ABI crate exposing scene parsing/validation, deterministic RNG, tilemap collider merging, and stereo audio synthesis. |
| [`sdk/kardyn.d.ts`](sdk/kardyn.d.ts) | Strict TypeScript type definitions for gameplay scripts. |
| [`skills/`](skills/) | Reusable `SKILL.md` guides for coding agents building games, running MCP tests, and contributing PRs. |
| [`web/`](web/) | Dependency-free Canvas/WebGL/WebGPU + Web Audio player, optional WASM module, and demo landing page. |
| [`keys/`](keys/) | Official Ed25519 public key (`kardyn-release.pub`) for verifying signed release binaries. |
| [`scripts/`](scripts/) | `package-release.sh` (versioned signed release tarball + SHA-256), `sign-engine.sh`, and `build-web.sh` (WASM browser bundle). |

See [docs/architecture.md](docs/architecture.md) for deep technical details and completed Milestones 1 through 8.

## Roadmap

The [ordered roadmap](ROADMAP.md) covers rendering, physics and navigation, Android and iOS, production game systems, and creator tooling. Each track links to the GitHub issues for upcoming work.

## License

Kardyn is source-available under the [Kardyn Community License v1.0](LICENSE). It adapts [Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0) with different distribution and contribution terms. You can build and sell games for free. Your game code and assets stay yours.

If you modify the engine for a commercial game, [submit your engine changes](COMMERCIAL-USE.md) and sign the [CLA](CLA.md) before commercial distribution or monetization. You can ship without waiting for a merge. Standalone engine redistribution and rebranding are restricted.
