# Kardyn Architecture

Kardyn separates deterministic simulation from rendering and exposes the engine loop through a reusable runtime crate, a headless CLI, a portable WebAssembly core module, and a structured JSON-RPC inspection server.

## Crate Layout

- `crates/kardyn-core`: Core types and simulation primitives. Provides generational entity handles, `glam` math re-exports, a fixed-timestep simulation clock, deterministic seeded RNG, sparse keyframe keyboard/mouse/scroll/gamepad input logs, offline deterministic stereo spatial WAV audio mixing (decoding 8/16-bit PCM WAV files or synthesizing fallback tones, equal-power panning, and looping music tracks), deep-merged prefabs, 2D tilemaps with horizontal collider merging, HUD/particle/point-and-spotlight/post-process/debug-line snapshot types, and plain-text TOML/JSON scene parsing with schema validation.
- `crates/kardyn-audio`: Pure-Rust stereo polyphonic real-time mixer (64-voice cap with music-preserving voice stealing, equal-power stereo panning, dedicated looping music channel, WAV resampling, fractional pitch playback, tone synthesis fallback, soft limiting) and a background stereo output sink that dynamically loads PulseAudio/PipeWire (`libpulse-simple.so.0`) or ALSA (`libasound.so.2`) on Linux and degrades cleanly to a silent null backend on headless or non-Linux hosts.
- `crates/kardyn-physics`: Unified 2D and 3D physics layer. Wraps Box2D v3 (`boxdd`) for 2D worlds and Jolt Physics 5.7 (`oxijolt` with `cross-platform-deterministic`) for 3D worlds behind a common simulation interface covering rigid bodies, colliders (box, sphere, circle, plane, and 3D glTF/`UCX_*` convex hull), non-blocking trigger sensors (`is_sensor`), distance/revolute/fixed joints (with `collide_connected` filtering in both 2D and 3D), shape-sweep kinematic character movement (`move_character` with collide-and-slide, slope projection, stair step-up, and sensor exclusion), gravity, fixed rotation, runtime spawn/despawn, fixed stepping, collision events, and raycasts.
- `crates/kardyn-script`: Embedded QuickJS-ng runtime via `rquickjs` and in-process SWC TypeScript transpilation. Supports relative `.ts`/`.js`/`.mjs` module imports, transactional hot reload with candidate host isolation, deterministic `Math.random`/`Date`/`performance.now` overrides, memory and execution timeout guards, strict `null` return semantics, and gameplay hooks.
- `crates/kardyn-render`: Rendering built on `wgpu`. Shares a single `RenderCore` (optional 4x MSAA, two cached directional shadow cascades and one spotlight layer with bilinear PCF, 6-plane Gribb-Hartmann 3D frustum culling across camera and shadow frustums, up to 64 clustered Cook-Torrance PBR point and cone spotlights, procedural 3D sky gradients driving sky-tinted hemisphere diffuse and metallic specular IBL, atmospheric linear distance fog, optional `Rgba16Float` HDR scene target with separable quarter-resolution Gaussian bloom and ACES filmic tone-mapping, tangent-space normal maps, ORM/metallic-roughness maps, emissive maps and factors, anisotropic primitive scaling, persistent dynamic GPU batch buffers, textured sprites/atlases, frustum-culled 2D tilemaps, glTF 2.0 skeletal skinning and crossfade animation blending with `Step`/`Linear`/`CubicSpline` interpolation, `UCX_*` visual filtering, glowing billboard particles, world-space `LineList` 3D debug gizmos, and a crisp unbloomed TrueType HUD overlay pass) across headless offscreen captures, video export, and an interactive `winit` swapchain window loop with live mouse, scroll, and non-blocking gamepad polling on Linux and Windows (XInput).
- The [native multiplayer preview](multiplayer.md) in `crates/kardyn-net` handles fixed-tick UDP input, authoritative snapshots, prediction and interpolation. Sessions have two to eight fixed slots and optional reconnect reservations. The runtime can replicate selected transforms, components and manual animation playback. [Hosted scripts](network-scripting.md) exchange bounded input with a Rust driver.
- `crates/kardyn-runtime`: Reusable simulation runtime library coordinating `kardyn-core`, `kardyn-audio`, `kardyn-physics`, `kardyn-script`, and the `winit` `WindowHost` adapter. Owns entity lifecycle, dynamic entity transform/material mutation (`setRotation`, `setScale`, `setColor`, `setEmissive`), deterministic decaying camera shake (`shakeCamera`), runtime post-process updates (`setPostProcess`), kinematic character controller bridging, multi-scene transitions (`world.loadScene`) with continuous clock, persistent key-value state (`world.state`), and named save slots (`saveSlot`/`loadSlot`), deterministic animation playback and crossfade transitions, deterministic particle stepping, per-tick world-space debug gizmos (`world.debug.*`), immediate-mode HUD state, dynamic point/spot lights, spatial audio and looping music routing, tag indexing, camera follow and camera-ray picking, replay validation, per-tick bit-exact determinism verification, profiling, and dependency-aware hot reload across scenes, prefabs, and imported TypeScript modules.
- `crates/kardyn-cli`: Binary entrypoint (`kardyn`) exposing headless and interactive commands (`run`, `test`, `capture`, `video`, `inspect`, `order-check`, `profile`, `bench`, `import`, `init`, `project-id`, `package`, `verify`, `telemetry`, `mcp`) plus an eight-tool stdio MCP server.
- `crates/kardyn-mobile` shares simulation, touch and rendering between Android (JNI) and iOS (Swift through a C interface).
- `crates/kardyn-wasm`: Portable `wasm32-unknown-unknown` (`cdylib` + `rlib`) C-ABI module compiling `kardyn-core` and `kardyn-audio` to WebAssembly with Native == WASM parity for scene TOML/JSON validation and parsing, deterministic RNG, tilemap collider span merging, and stereo PCM audio synthesis, paired with the browser web runner in `web/` and `scripts/build-web.sh`.

## Native visibility and lighting

In 3D, Rust assigns each active point light or spotlight to a conservative range of screen tiles and depth slices. The forward shader visits only the lights in the fragment's cluster, in scene order. It still checks range and cone angle per fragment. The first eligible spotlight keeps its own shadow map. Scenes can declare up to 64 named local lights, including inactive entries. At capacity, `world.setLight` can update a name but returns `false` for a new one.

Each frame, opaque box faces can hide rigid glTF sections from the camera. Only untextured, solid boxes in world space qualify. The section's entire bounding sphere must be behind a face and inside all four planes through its edges and the eye. Clipped faces, animated meshes and camera-space geometry take the conservative path. A hidden section can still cast a shadow. See the [dense scene comparison](instance-passes.md#dense-scenes) for the reference path and counters.

## Deterministic Fixed-Timestep Simulation

The native runtime manages [entity components and queued events](components.md), [reusable pools](entity-pools.md) and [persistent actors with asynchronous scene preparation](scene-transitions.md). [Save slots](inventory.md) have a separate versioned format for game progress.

Simulation state has no dependency on windowing or GPU presentation. Time advances in discrete fixed ticks (for example 60 Hz) driven by a dedicated simulation clock, a seeded PRNG, and sparse keyframe input logs (`InputLog`) recording keyboard keys, gamepad buttons and analog axes, normalized mouse position, mouse buttons, and scroll deltas. Replay files are validated against scene name, RNG seed, and `fixed_dt` at load time.

Running the same scene, scripts, seed, and input replay log for N ticks (including across `world.loadScene` multi-scene transitions) produces bit-identical entity transforms, velocities, animation playback and crossfade state, point lights, post-process settings, particles, HUD draw items, persistent `world.state` entries, camera state, collision/sensor events, stereo audio triggers, and logs at every tick. Rendering reads immutable `WorldSnapshot` values produced from simulation state, separating static tilemap visual quads from gameplay entities.

## Unified 2D and 3D Physics

Games select a 2D or 3D physics backend per scene:

- **2D**: Box2D v3 handles 2D rigid bodies, circles, boxes, planes/segments, trigger sensors (`is_sensor = true`), distance/revolute/fixed joints, shape-sweep kinematic character movement (`move_character`), merged tilemap collider spans, contact manifolds/events, runtime body spawn/despawn, and raycasts.
- **3D**: Jolt Physics 5.7 handles 3D rigid bodies, boxes, spheres, planes, glTF/`UCX_*` convex hull and compound convex colliders (`shape = "convex_hull"`), trigger sensors (`is_sensor = true`), distance/revolute/fixed constraints with connected-pair contact filtering, shape-sweep kinematic character movement (`move_character`), contact events, runtime body spawn/despawn, and raycasts with cross-platform deterministic settings enabled.

Both backends expose a uniform command and query surface to `kardyn-runtime` and `kardyn-script`.

## Native queries, navigation and articulation

`world.raycastAll` uses the same arguments as the first-hit `world.raycast`. It returns the 3D solid intersections in entry order, skipping sensors and the optional excluded body. Rust pairs forward and reverse Jolt hits by body and convex leaf. An open surface or a range ending inside a solid has no known exit. `world.fireRound` handles material loss and point impulses in Rust. The strongest matching resistance tag applies. A missing tag or exit stops the round. See [East Dock](../examples/fps-3d/README.md#shooting-through-cover) for two replays.

### Third-person movement and cameras

The native 3D runtime keeps one motor per controlled entity and one orbit camera per scene. Scripts supply intent to `world.moveThirdPerson` and can request `world.orbitCamera` independently. The motor uses the existing Jolt character sweeps for steps, slopes and walls. The camera calculates its heading before movement, then resolves its pivot and sphere sweep after physics and hierarchy updates. See [Beacon 03](../examples/third-person-3d/README.md) for a playable course, bindings and tuning.

### Character interaction and melee

Native 2D and 3D games share a targeting arc for interactions and melee. Rust collects visible targets after navigation, resolves simultaneous attacks, then applies damage and knockback before physics. Scripts choose actions, animation inputs and defeat behavior. See [character interaction and melee](combat.md) for the fixed-tick contract.

### Abilities and status effects

Rust owns [ability targeting, cooldowns and status effects](abilities.md) on each combatant. Scripts request casts and display the result. Melee samples active modifiers at contact. The runtime then applies due damage pulses and expires effects, including on the final tick. Pausing the world freezes both timers.

### Inventory and equipment

The [inventory service](inventory.md) owns stack limits, transfers, slot swaps and modifier totals in Rust. Scripts select owners, define the items and connect modifiers to gameplay. Full simulation snapshots include each pack and its equipped slots. Render snapshots skip that data. Save slots store player progress and validate it against the game catalog on load.

### NPC behavior

After the script update, Rust chooses NPC goals in stable entity order. It uses the existing sight queries, navigation surface, crowd steering and melee passes. The NPC remembers the last observed point when sight is lost. A defeated character stops immediately. See [NPC behavior](npcs.md) for patrol, companion and sentry setup.

### Animation state machines

An animated mesh can declare named states and ordered transitions under `entities.animation.machine`. Rust resolves clip durations at scene load, evaluates typed inputs after the fixed update and advances playback before bone sockets. Snapshots include state names, parameters and interrupted blends. See the [animation guide](animation.md) for the scene format and manual playback controls.

### Perception

`overlapSphere` tests colliders, including sensors, against a sphere in 3D or a circle in 2D. Results are unique entity names sorted by center distance then name. `visionCone` tests centers within the inclusive half angle and range, then checks visibility. `layers` selects candidates and `occluders` selects blocking layers. For `hasLineOfSight`, `layers` selects blockers. Sensors never block a sight ray. Use `exclude` for the observer.

```ts
const visible = world.visionCone([0, 1, 0], [0, 0, -1], 12, 40, {
  exclude: "guard", layers: 2, occluders: 1,
});
```

### Routing and steering

Call `configureNavigation` once per scene. A 2D grid uses XY coordinates, a lower corner, cell size, dimensions and zero-based blocked cells. A 3D mesh uses authored world-space vertices and indexed triangles. Faces share a portal when they share an edge by index. Supply nondegenerate walkable faces and leave clearance around walls. The engine does not bake walkable surfaces from render geometry.

```ts
world.configureNavigation({
  kind: "grid", origin: [0, 0], size: [5, 3], cellSize: 1,
  blocked: [[2, 0], [2, 1]],
});
world.setDestination("runner", [4.5, 0.5, 0], { speed: 3, radius: 0.2 });
```

`findPath` returns waypoints or null. A* follows four-connected grid cells or traverses triangle centers and returns shared edge midpoints. On floors overlapping in XZ, the nearest surface in height wins. Movement preserves the starting offset above the floor. Radius rejects cells or portals narrower than the body diameter. This is a width check, so author margins for corners and steep terrain.

`setDestination` requires an unparented kinematic body. Rust advances the route on fixed ticks using character sweeps. A spatial hash checks at most 16 entries in each of nine nearby buckets. Dense groups can miss neighbors beyond that cap. Inspect `navigationStatus` for idle, moving, arrived, unreachable or blocked. A mover that makes no progress for 120 consecutive ticks reports blocked. Assign a new destination to retry or call `stopNavigation`. Replacing the surface clears active routes.

To measure steering alone, run `cargo test --release -p kardyn-runtime navigation::tests::steering_cost -- --ignored --nocapture`. On a Ryzen 9 9950X, seven batches of 200 ticks gave median costs of 5.93, 24.35, 114.18 and 400.69 microseconds per tick for 32, 128, 512 and 2,048 movers. This excludes path search, physics and rendering.

### Jointed bodies

For a Jolt `cone` or `swing_twist` joint, give one world-space `anchor_a` and a nonzero twist `axis`. The two `swing_deg` half angles default to 45 degrees and must be equal for a cone. A cone leaves twist free. A swing-twist joint takes a `limits_deg` range for twist, defaulting to -30 through 30 degrees. Use revolute joints for single-axis limbs. See [Relay 07](../examples/relay-3d/README.md) for a complete articulated rig and a playable navigation example.

## Rust and TypeScript Boundary

**Rust owns every hot loop. TypeScript is thin gameplay glue.** Apply this rule to every new engine feature and game example in the [roadmap](../ROADMAP.md).

Rust owns the work that scales with entity count, pixels, samples or packets. That includes math, rendering and GPU dispatch, physics, ballistics, navigation, crowd steering, perception, UI layout, audio DSP and networking. Rust can delegate work to shaders and native libraries such as Box2D and Jolt.

TypeScript runs in QuickJS-ng (`rquickjs`). Use it for game rules, triggers, state transitions, spawn requests, scoring and UI bindings. Keep tight per-entity math loops out of JavaScript. If a script needs to scan a whole crowd every tick, add a native query and return just the results the game needs.

For example, a guard script decides when to chase the player. Rust checks visibility, finds a path and steers around obstacles. The script reacts when the guard arrives or loses sight of the player. Keep the search and steering data in Rust across ticks.

### Editing a game

Run `kardyn run scene.toml --window` with the prebuilt release binary. Edit a TypeScript module or a TOML scene or prefab and save it. The window keeps running the same release-optimized Rust engine during development. These edits require **zero Rust compilation**. Rebuild the binary only when changing the engine itself.

For small edits, the reload target is roughly **10 to 50 ms after change detection**. The [window loop](../crates/kardyn-render/src/window.rs) polls for changes at 150 ms intervals. Allow for that delay and the next frame when timing a save. The [runtime](../crates/kardyn-runtime/src/lib.rs) reloads scripts in isolation, while a scene or prefab edit rebuilds the simulation from disk. Large scenes and assets can take longer.

### Script API guarantees

- **Coarse boundary**: Scripts do not call into Rust per vertex or per broadphase pair. Rust drives lifecycle hooks (`onInit`, `onFixedUpdate`, `onCollision`, `onAfterFixedUpdate`) and exposes entity, tag, keyboard/mouse/scroll/gamepad input, physics, character controller (`moveCharacter`), multi-scene loading (`loadScene`), persistent state (`world.state`), skeletal animation crossfade, point light, particle burst, HUD drawing, camera-ray picking, and spatial audio/music APIs.
- **Strict typing**: `sdk/kardyn.d.ts` defines the exact runtime API so editors and `tsc --noEmit --strict` catch mismatches statically.
- **Multi-file modules and transactional reload**: Relative TypeScript imports are resolved and transpiled in-process. Reloads compile and evaluate replacement modules in an isolated candidate VM before swapping active hooks, so syntax or evaluation errors leave the live simulation untouched.
- **Sandboxed deterministic globals**: `Math.random()`, `Date`, and `performance.now()` route through the simulation PRNG and fixed UTC clock, backed by a 64 MiB runtime memory cap and a 2 second per-hook timeout interrupt.

## Plain-Text Scenes, Prefabs, and Tilemaps

Scenes, prefabs, and input replay logs live in plain-text TOML or JSON files designed for clean diffs and direct editing. Every scene file is validated against a strict schema at load time:

- Scene metadata (name, physics mode `2d` or `3d`, fixed timestep, gravity, RNG seed, background color, and optional linked `scenes = [...]` list for multi-scene bundling).
- Camera definition (orthographic 2D or perspective 3D, plus optional entity follow with offset), directional lighting/shadow settings with optional `sky_top`/`sky_horizon` gradient colors, optional `[post_process]` HDR bloom/ACES tone-mapping/distance fog settings, and dynamic `[[lights]]` point lights.
- Physics `[[joints]]` connecting named rigid-body entities (`distance`, `revolute`, `fixed`) with anchors, axes, limits, motors, and `collide_connected`.
- Reusable prefab files (`prefab = "prefabs/item.toml"`) deep-merged field-by-field with per-instance overrides.
- 2D grid tilemaps (`[[tilemaps]]`) supporting sprite atlases, separate visual rendering with camera frustum culling, and automatic horizontal run merging for static Box2D colliders.
- Entities with explicit transforms, tags, rigid body settings, colliders (including `is_sensor` and 3D `convex_hull`), render primitives (box, sphere, circle, plane, sprite/atlas, glTF/GLB mesh, PBR albedo/normal/metallic-roughness textures, emissive factors), skeletal animation descriptors (`[entities.animation]`), and scripts.

### Portable glTF import

Build the native CLI from source after v0.8.0. Export glTF 2.0 or GLB from Blender or Sculta. Use an empty folder for the first import. These commands use two exports already in the repository.

```sh
kardyn import examples/fps-3d/assets/bolt.glb --out bolt
kardyn import examples/animated-3d/assets/cad_pedestal.glb --out pedestal
kardyn test --headless bolt/scene.toml
kardyn capture pedestal/scene.toml --ticks 1 --out pedestal.png
kardyn bench bolt/scene.toml --render --ticks 60 --samples 3 > bolt.json
```

The scene contains one mesh entity named `imported`. The first camera frames its rest pose. The original file retains its node hierarchy, transforms, materials, embedded images and clips. The native renderer applies its usual glTF feature limits. Mesh nodes named `UCX_*` in the active scene supply static convex collision hulls. Without those nodes the importer creates a visual entity only. The JSON result lists the generator, relative mesh path, image and external file counts, animation names, helper count and whether the scene changed.

Keep external buffers and images below the source file's folder. Relative paths such as `maps/panel%20color.png` resolve to local files. Missing dependencies, parent traversal, absolute paths, remote URLs and links that escape the folder stop the import. Use GLB with embedded resources when the original layout spans several directories.

**Reimport.** Export again and run the same import command. Kardyn checks the previous asset files, stages the new revision under `assets/<hash>/` and updates the first-line marker and owned mesh references in `scene.toml`. It preserves comments, camera settings, transforms, scripts and additional entities. It validates the scene and checks for intervening text changes before replacing the file. The importer never runs project scripts. Avoid simultaneous writers during a save.

Keep the first-line marker and the `imported` name. If the asset files or managed mesh paths have local edits, or an export adds or removes hull support, import to a new folder and reconcile the changes manually. Prior asset folders are retained, including unused revisions. Use `kardyn package` to collect only the current scene's dependencies for distribution.

### Desktop scene editor

Use the native CLI built from source after v0.8.0. Try a fresh import so your first edit stays in a separate project.

```sh
kardyn import examples/animated-3d/assets/cad_pedestal.glb --out pedestal
kardyn run pedestal/scene.toml --editor --width 1280 --height 720
kardyn test --headless pedestal/scene.toml
```

The editor loads the authored entities in a 2D or 3D TOML scene. Gameplay scripts, physics stepping, audio playback and hot reload stay off. The preview camera is temporary. Changes to a parent update the child preview. Run the saved scene separately to rebuild colliders and test gameplay.

| Action | Control |
| --- | --- |
| Select | Click a name or a pivot marker. Tab cycles through the list. |
| Move, rotate, scale | Choose a tool or press 1, 2 or 3. Drag a colored axis handle or drag a numeric row horizontally to adjust that local component. |
| Snap | Hold Shift while dragging for 0.1 units or 15 degrees. |
| Inspect | F centers the selected pivot. Use the wheel to zoom, middle drag to pan and right drag to orbit in 3D. |
| Undo or redo | U or Y, or use the buttons. Each drag makes one change. |
| Save | S or Save. An asterisk marks an edited entity. |
| Close | Escape or the window close button. With unsaved changes, save or close a second time to discard. |

Transform values are local to the parent. Rotation edits use Euler degrees. In 2D, drag X and Y to move or scale and Z to rotate. Use the numeric rows for a hidden axis, camera-space entity or bone attachment.

The editor changes individual transform components and adds missing fields as needed. Editing an inherited transform writes an override on the scene entity and leaves its prefab intact. The save checks the resolved transforms before replacing the scene. If the scene text changed on disk, save stops. Keep the window open to note the intended changes, then reopen the updated scene before editing again. Use one writer at a time.

This first version edits existing `[[entities]]` in regular TOML files. It supports explicit transform tables and inline tables. To add a missing property to a dotted transform definition, convert it to an explicit table first. Create entities, change assets and edit scripts in the project files.

### Native HUD fonts

Set `font` in the scene that displays the HUD. The path is relative to that scene, including after a transition to a different folder.

```toml
[scene]
name = "scoreboard"
mode = "2d"
font = "assets/score.ttf"
```

Native windows, PNG captures and video share one pre-rasterized `R8Unorm` atlas per scene (512 to 2048 px per side, 1024x1024 for the embedded Liberation Sans) with no per-frame glyph rasterization. Omit `font` to use the embedded Liberation Sans. At load time, the renderer packs supported codepoints that have a real glyph in the font across printable ASCII (`U+0020..=U+007E`), Latin-1 Supplement (`U+00A0..=U+00FF`), Latin Extended-A and Extended-B (`U+0100..=U+024F`), Greek and Coptic (`U+0370..=U+03FF`), Cyrillic (`U+0400..=U+04FF`), and selected punctuation and symbols (`U+2000..=U+200A`, `U+2010..=U+2026`, `U+202F..=U+203A`, `U+20AC`, `U+2116`, `U+2122`, `U+2212`). Characters absent from the font or outside these ranges are skipped instead of rasterizing `.notdef` and fall back to `?`. Complex text shaping, combining marks, right-to-left layout, CJK scripts, Arabic, and emoji are not shaped into the native HUD atlas and fall back to `?`. Changes to the file refresh the atlas. Missing and unreadable fonts report the file path when rendering. Keep the file inside the project so `kardyn package` and `kardyn export --native` can include it. List transition scenes in `scene.scenes` to bundle their fonts too. The standalone browser player uses its own text renderer.

### Controls, preferences and audio

Rust aggregates digital actions across devices and keeps player preferences independent of game save slots. The native audio mixer and offline stereo exporter share a frame-based music envelope. See [game systems](game-systems.md) for script examples and [desktop frame timing](frame-timing.md) for the F3 diagnostics.

### Desktop menus

Call `world.ui.setMenu(spec)` once to open a menu and `world.ui.setMenu(null)` to close it. The menu draws above the per-tick HUD. Clearing the HUD leaves the menu intact. A scene change or successful script reload closes it. See the [Relay settings menu](../examples/relay-3d/script.ts) and [typed controls](../sdk/kardyn.d.ts).

Rust lays out a centered panel using its logical pixel `width` and `height`, the viewport and the display scale. The same rectangles drive drawing and hit testing. A `flex` node divides space vertically or horizontally (`row: true`). Supply one positive integer weight per child or omit `weights` for equal shares. A `grid` fills equal cells left to right. Both accept a pixel `gap`. Leaf controls use the scene font and clip text to their cells.

Use unique IDs for interactive controls. The [listener profile](../examples/soundcheck-2d/README.md#listener-profile) combines a [scroll container](menu-controls.md), [single-line text entry](text-input.md) and [localization](localization.md). Invalid specs return false and keep the current menu. Tab and Shift+Tab cycle focus in declaration order. Up and Down also move focus. Enter, Space or a click presses a button. Left and Right adjust a slider by its integer step (default 5). Dragging sets the nearest whole percent. The window records the physical `uiWidth` and `uiHeight` while the menu is open. It records non-default `uiScale` even on the opening tick. Handwritten frames default to 800 by 600 at scale 1.

Read `world.ui.menuAction()` in the fixed update. It returns one action for that tick or null. The typed actions are `press`, `change`, `toggle`, `select`, `edit` and `submit`. With `pause: true`, physics, navigation, animation and effects stop while the menu is open. Input, scripts, audio and the tick counter continue. Return early from gameplay code while paused and exclude those ticks from gameplay timers.

## iOS runtime

The [iOS export](ios.md) bundles the entry scene and its dependencies in `GameData`. The Swift host supplies a Metal layer, pixel dimensions, safe insets and touch IDs to the Rust runtime. A display link drives the fixed-step simulation. Pausing releases the graphics surface while preserving the game. A failed startup or frame closes the game and offers a manual restart. The Swift host currently has no audio output.

## Android runtime

The [Android export](android.md) runs a Rust `cdylib` from a Java activity. The activity sends surface dimensions, density, system insets and stable pointer IDs on the UI thread. Rust maps contacts to the normal fixed-tick input and uses the same safe bounds for menu drawing and hit testing. A scripted menu gets a single pointer for buttons and sliders. The host pause button freezes simulation ticks and the mixer until Resume.

The activity drives frames through `Choreographer`. Rust processes at most six fixed steps per callback. Detaching releases the surface and native window and clears contacts and elapsed time. The game keeps its simulation, GPU device and renderer in memory during suspension. Reattaching reuses compatible pipelines and resizes render targets as needed. A lost device, incompatible surface or failed reuse triggers fresh graphics setup. Switching from downlevel 2D to 3D automatically requests a device with standard limits. Process death starts a fresh game.

Rust mixes stereo PCM at 48 kHz. The host feeds a nonblocking `AudioTrack` sized for the device and releases it on suspension.

When a script fails, its hook may already have changed the world. The activity stops callbacks, closes the native game handle and offers a manual restart through Android UI independent of the renderer. A surface change cannot resume the failed tick. JNI logs the original error for debugging.

2D uses one color pass with the shared sprite batcher and font atlas, preferring Vulkan with a GLES fallback. Sprites and tiles use nearest-neighbor sampling to preserve the source pixels and keep adjacent atlas cells separate. Font glyphs retain linear filtering. 3D needs a WebGPU-capable adapter and standard limits. On Android and iOS the 3D renderer uses one sample per pixel and 1024-pixel shadow maps. A 2D session created with downlevel limits cannot switch to 3D without recreating the device.

The native animation pipeline combines [blend trees and masks](animation-mixing.md), [motion extraction and events](animation-motion.md), [inverse kinematics](ik.md) and [physics reactions](impacts.md). Use `--physics-debug` with `capture` or `inspect` to export the F2 overlay.

For native scene rendering, see [terrain](terrain.md), [environment lighting](environment.md) and [particle profiles](particles.md). For desktop graphics setup, see [quality settings](quality.md), [shader caching](shader-cache.md), [asset streaming](streaming.md) and [profiling](profiling.md).

## Headless and Interactive CLI

- `kardyn run <scene> [--ticks N] [--replay input.json] [--audio-out mix.wav]`: Run headlessly and optionally export an offline deterministic stereo WAV mixdown.
- `kardyn run <scene> --window [--mute] [--save-dir PATH] [--replay input.json | --record input.json]`: Launch an interactive `winit` window with live keyboard/mouse/scroll/gamepad input (or attached replay playback), real-time stereo audio playback, brief key-press buffering between ticks, and automatic hot reload.
- `kardyn validate <scene> [--json] [--affected-by PATH]` checks [project dependencies](project-validation.md) before packaging.
- `kardyn test --headless <scene> [--replay input.json]`: Step a scene deterministically (including across `world.loadScene` transitions), run script assertions, verify bit-exact parity across two independent passes at every tick, and exit non-zero on failure.
- `kardyn capture <scene> --ticks N [--replay input.json] --out frame.png`: Step the simulation and render an offscreen PNG with the selected desktop quality settings.
- `kardyn video <scene> --out clip.mp4 [--ticks N | --duration S] [--start-tick K] [--fps N] [--replay input.json] [--no-audio]`: Deterministically render a scene animation (including live multi-scene transitions) to `.mp4`, `.webm`, `.mov`, `.mkv`, or `.gif` via `ffmpeg` (with synchronized stereo muxed audio for video containers), or to a numbered `.png` frame sequence without external dependencies.
- `kardyn inspect <scene> --ticks N [--replay input.json]`: Dump structured JSON state (tick count, camera, lighting, post-process, point lights, entity transforms, animation state, particles, HUD items, persistent `state`, velocities, contacts, stereo audio events, logs).
- `kardyn bench <scene> [--replay input.json] [--render]` repeats the same workload using the runtime profiler. See [timing boundaries and reference reports](benchmarks/README.md).
- `kardyn profile <scene> --ticks N [--replay input.json]`: Report per-subsystem timing breakdown (script ms, physics ms, ticks/sec).
- `kardyn init <dir> --mode 2d|3d [--force]`: Scaffold a standalone project with `scene.toml`, `script.ts`, `tsconfig.json`, and `sdk/kardyn.d.ts` without overwriting existing files unless `--force` is passed.
- `kardyn package <scene> --out <dir> [--replay input.json] [--verify] [--force]`: Bundle a scene, any linked transition scenes declared in `scene.scenes`, and all transitive prefabs, scripts, glTF meshes (visual and `convex_hull`) and external buffers/images, PBR textures, and WAV audio clips into a self-contained directory with a SHA-256 `kardyn-bundle.json` manifest.
- `kardyn order-check scene.toml --ticks 120 --replay replay.json` reports competing requests from distinct script entries in a fresh headless test. Scripts run in declaration order. Combat resolves before physics. On simulated ticks, collision callbacks run before after-fixed callbacks. Replays repeat that order, so a later overwrite can hide an earlier conflict.
- Both the CLI and the isolated MCP tool `order_check` return schema version 1 with `ticks_checked`, `truncated` and `conflicts`. Each conflict identifies the source scene, tick, operation and key, and the first two distinct callers in execution order. Each caller has a scene-relative script declaration, zero-based index and hook. Melee requests include `accepted`. No state values are recorded. Initialization, other operations and underlying physics ordering are outside this check.
- The scan defaults to 120 ticks and accepts 1 to 100000. It tracks up to 256 distinct operation/key pairs per tick, keys up to 256 bytes and up to 128 conflicts per report. Any skipped key or excess record sets `truncated`. A conflict is advisory. Use `world.assert` for required outcomes.
- `kardyn mcp`: Start a JSON-RPC stdio MCP server exposing `inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, `order_check`, and `determinism_diff`.

### Saves and failed commands

- `kardyn run` reads and writes `.kardyn-saves` beside the scene, including when run without a window. Input replays, tests, inspection, profiling, captures, video, packaging, export and MCP use in-memory slots. Scripts can save and reload within a simulation without changing player progress.
- Native games store saves under `kardyn/games/<id>/saves` in the OS local data directory, separate from the temporary asset cache. Keep the same `kardyn.project` UUID across builds. Without one, the game uses the bundled data hash and changed content can start a new save directory. Use `kardyn project-id <dir>` before the first export. Existing cache files are not migrated. Set `KARDYN_GAME_DATA_HOME` to an absolute directory to isolate game data during native tests. The project ID still separates games within that directory.
- `kardyn run --save-dir PATH` shares save slots between level folders. Recording and replay use isolated in-memory saves and preferences from startup, including after a reset. See [save compatibility](inventory.md).
- During scene initialization, slot and preference writes share a [recovery plan](v0.25.0.md). During gameplay, `world.saveSlot` stages a file beside its destination and returns false on a write failure. Handle that result before telling the player their progress was saved.
- Packages, mobile projects and web exports stage complete files before publication. On supported Linux and macOS filesystems, `package --force` swaps the directories atomically. Other filesystems keep the old tree under `.<output>.kardyn-recovery/previous` during replacement. If the process exits while the output is missing, retrying the same command restores the old tree before checking the inputs. If both copies survive, inspect them and move the backup to a safe location before retrying. Use a dedicated output directory. Successful replacement discards its previous contents.
- MCP defaults apply to omitted values. A step requires at least one tick. Inspection and capture accept zero ticks for the initial state. Supplying ticks creates a temporary view unless `reset: true` requests a replacement. A failed PNG write leaves the active session intact.
- After a script failure, MCP reconstructs the last committed state using recorded scene requests, resolved levels and script sources for each visit. Live transitions still see new edits. Keep external assets such as mesh colliders available. If reconstruction fails, use `reset: true` to start over.
- Each session keeps up to 1,024 recent command records in memory. Earlier batches move to a private temporary file that closes with the session. Each binary batch stores repeated names and input combinations once and preserves the original floating-point bits. Recovery checks the batch length and checksum before replaying it. MCP requests and responses still use JSON. The initial scripts and latest successful reload can stay in memory. Before the next reload, MCP archives each distinct source once per session and verifies its checksum on replay. If archiving fails, the current scripts stay active. Scene visits, per-generation paths and import mappings still use memory. Recovery time and temporary storage grow with the amount of work replayed. Reset between independent workloads.

## Current Scope and Platform Notes

- **Native graphics**. Windowed and headless rendering use Vulkan, Metal or Direct3D 12. On Linux without hardware Vulkan, install a software Vulkan driver such as Mesa Lavapipe. The desktop shaders require depth loads and sampler combinations unavailable through the OpenGL backend. Browser exports use a separate player.

- **Live audio sink**: `kardyn-audio` dynamically loads PulseAudio/PipeWire (`libpulse-simple.so.0`) with ALSA (`libasound.so.2`) fallback on Linux for stereo playback without requiring native C audio dev headers at compile time. Headless Linux hosts and non-Linux targets fall back cleanly to a silent null backend; offline stereo WAV export and video audio muxing work identically on every platform.
- **Gamepad input**: `kardyn-render` polls `/dev/input/js0..js3` non-blockingly on Linux with zero external dependencies and degrades to a no-op on non-Linux or headless hosts.
- **3D glTF assets**: `kardyn-render` loads glTF/GLB hierarchies, triangle meshes, skins (`JOINTS_0`, `WEIGHTS_0`, `inverseBindMatrices`), TRS node and skeletal animations (`Step`, `Linear`, `CubicSpline`) with smooth crossfade blending, base color, tangent-space normal maps, metallic-roughness/ORM occlusion maps, and emissive factors, while skipping `UCX_*` collision-hull helper nodes from visual rendering. `kardyn-physics` reads `UCX_*` nodes (or visual vertices as fallback) into Jolt convex/compound hull shapes. Morph targets are currently skipped.
- **WebAssembly target**: `kardyn-core`, `kardyn-audio`, and `kardyn-wasm` build natively for `wasm32-unknown-unknown` with zero C/C++ dependencies. Native Box2D/Jolt C++ physics and embedded QuickJS-ng remain native-host crates.

## Roadmap

See the [ordered roadmap](../ROADMAP.md) for upcoming work. The milestones below record what has already shipped.

### Milestone 1: Headless Vertical Slice (Complete)

- Core simulation clock, generational entity handles, seeded RNG, and TOML/JSON scene validation.
- Real Box2D (2D) and Jolt Physics (3D) backends with deterministic repeatability tests.
- Embedded QuickJS-ng runtime with TypeScript transpilation, `sdk/kardyn.d.ts`, and `onInit`/`onFixedUpdate`/`onCollision`/`onAfterFixedUpdate` hooks.
- Headless offscreen `wgpu` renderer outputting PNGs.
- Working CLI (`test --headless`, `capture`, `inspect`, `mcp`) with `examples/bounce-2d` and `examples/stack-3d`.

### Milestone 2: Interactive Runtime and Asset Pipeline (Complete)

- Reusable `kardyn-runtime` library and interactive window loop (`winit` + `wgpu` swapchain) with sparse keyframe input recording and metadata-validated replay.
- Multi-file TypeScript imports, transactional script hot reload, and dependency-aware scene/prefab hot reload.
- Deep-merged prefabs, glTF/GLB 3D scene hierarchies, sprite atlases, frustum-culled 2D tilemaps with merged colliders, camera follow, and deterministic offline WAV audio mixing.
- Upgraded `wgpu` renderer with 4x MSAA, 2048x2048 3x3 PCF directional shadows, Cook-Torrance PBR shading, and persistent GPU batch buffers.
- Showcase examples `examples/platformer-2d` and `examples/gltf-3d`.

### Milestone 3: Tooling, Animation, Video Export, and Packaging (Complete)

- Eight-tool stdio MCP server (`inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, `order_check`, `determinism_diff`), CLI profiler (`kardyn profile`), and project scaffolding (`kardyn init`).
- Real-time polyphonic audio mixer and dynamic OS audio output sink (`kardyn-audio`) wired into `kardyn run --window` with `--mute`.
- glTF 2.0 skeletal animation and skinning (`world.setAnimation`), tangent-space normal maps, ORM/metallic-roughness maps, emissive materials, `UCX_*` hull filtering, and `examples/animated-3d`.
- Deterministic offline video export (`kardyn video`) supporting MP4, WebM, MOV, MKV, GIF, and raw PNG sequences with synchronized audio muxing.
- Standalone project bundler (`kardyn package`) with SHA-256 manifests and release packaging script (`scripts/package-release.sh`).
- Portable WebAssembly core crate (`crates/kardyn-wasm`) verified on `wasm32-unknown-unknown`.

### Milestone 4: Production Gameplay Foundations (Complete)

- Non-blocking trigger sensors (`is_sensor = true` with `CollisionEvent.isSensor`) and distance/revolute/fixed joints (`[[joints]]`) across both Box2D (2D) and Jolt Physics (3D), plus 3D glTF/`UCX_*` convex hull colliders (`shape = "convex_hull"`).
- Multi-light Cook-Torrance PBR shading (up to 8 dynamic `[[lights]]` point lights), procedural 3D sky gradients (`sky_top`, `sky_horizon`), skeletal animation crossfade blending (`blendDuration`), deterministic billboard particle bursts (`world.spawnParticles`), and an immediate-mode 8x8 bitmap HUD overlay (`world.ui.*`).
- Full keyboard, mouse pointer, mouse button, and scroll wheel recording/replay plus `world.cameraRay` screen-to-world picking.
- End-to-end showcase example `examples/foundry-3d` with a CAD `forge_anvil.glb` convex hull, Jolt revolute/fixed pendulum, sensor gate, dynamic lights, skeletal crossfade, sparks, and live HUD.

### Milestone 5: Spatial Audio, Character Controller, HDR Post-Processing, and Multi-Scene Runtime (Complete)

- Stereo spatial 3D audio (`world.playSoundAt` with equal-power panning and quadratic distance attenuation) and dedicated looping music channel (`world.playMusic`, `world.stopMusic`) across offline stereo WAV/video export and real-time stereo OS audio output.
- Unified 2D and 3D shape-sweep kinematic character controller (`world.moveCharacter`) supporting collide-and-slide, slope projection, stair step-up, ceiling detection, ground probing, and sensor pass-through.
- Optional `Rgba16Float` HDR rendering pipeline with separable half-resolution Gaussian bloom, ACES filmic tone-mapping, exposure control, atmospheric 3D distance fog (`[post_process]`), and crisp unbloomed HUD compositing.
- Deterministic multi-scene transitions (`world.loadScene`), persistent JSON key-value state (`world.state`), transitive multi-scene bundling in `kardyn package`, and zero-dependency non-blocking gamepad polling on Linux and Windows (XInput).
- Two-level showcase example `examples/citadel-3d` transitioning live from Courtyard to Inner Sanctum with carried relic state, CAD portal and obelisk models, HDR bloom, distance fog, stair climbing, and stereo spatial audio.

### Milestone 6: Rendering Polish, Dynamic Gameplay APIs, Debug Gizmos, Save Slots, and Web Runner (Complete)

- Cone spotlights (`direction`, `cone_deg` on `[[lights]]` and `world.setLight`), 6-plane 3D frustum culling across camera and shadow passes, sky-tinted hemisphere diffuse and metallic specular PBR IBL reflections, and anisotropic scaling across 2D and 3D render primitives.
- World-space 3D debug gizmo line pass (`world.debug.line`, `box`, `sphere`, `clear`) composited cleanly across both standard and HDR pipelines and verified bit-for-bit in snapshots.
- Runtime entity transform and material mutation (`world.setRotation`, `setScale`, `setColor`, `setEmissive`), deterministic RNG-driven decaying camera shake (`world.shakeCamera`), live post-process adjustments (`world.setPostProcess`), and path-safe persistent save slots (`world.saveSlot`, `world.loadSlot`, kept strictly in-memory during `--headless` test runs).
- Extended `kardyn-wasm` ABI (`kardyn_parse_scene_toml_json`, `kardyn_mix_stereo_tone_f32`) with the zero-dependency browser web runner (`web/index.html`, `web/kardyn.js`, `scripts/build-web.sh`).
- End-to-end showcase example `examples/sentinel-3d` combining twin CAD `sentinel_turret.glb` units, sweeping cone spotlights, metallic sky-IBL reflections, debug gizmos, EMP shockwave bloom/shake, spatial stereo chimes, and save slot checkpoint verification.

### Milestone 7: 3D Physics Depth, Scene Graph Hierarchy, Bone Sockets, and GPU Instancing (Complete)

- Static 3D glTF triangle-mesh (`shape = "trimesh"`) level colliders in Jolt Physics, upright capsule colliders and procedural 2D/3D capsule rendering (`shape = "capsule"`, `primitive = "capsule"`), 32-bit collision category/mask filtering (`layer`, `mask`), and Continuous Collision Detection (`ccd = true` via Jolt `LinearCast` and Box2D `is_bullet`).
- Deterministic parent-child transform hierarchy (`parent`, `world.setParent`) with topological world transform propagation, cycle validation, kinematic child physics sync, and animated glTF skeletal bone sockets (`parent_bone`).
- Retained static GPU mesh vertex/index cache with hardware instanced rendering across both shadow and main/HDR passes.
- Showcase example `examples/bastion-3d` combining a watertight CAD `trimesh` courtyard and ramp, upright capsule hero with parented visor and pack, animated `ElbowJoint` bone-socket energy blade, CCD bolt vs. layer-2 ghost drone barrier test, and 6 GPU-instanced CAD turrets.

### Milestone 8: 3D Visual Fidelity (Complete)

- 3-layer 2048x2048 shadow map array (`texture_depth_2d_array`) combining 2-cascade directional Cascaded Shadow Maps (near + far cascades with smooth edge/distance blending) and a dedicated perspective shadow map for the primary shadow-casting spotlight (`shadow_caster = true`).
- Real 3D equirectangular skybox dome (`lighting.skybox`, `sky.wgsl`) with a 5-mip prefiltered linear-space roughness mip chain driving diffuse irradiance and glossy metallic specular IBL (`lighting.ibl_intensity`).
- Material alpha pipelines supporting `alpha_mode = "mask"` (`alpha_cutoff` fragment discard), back-to-front camera-sorted `alpha_mode = "blend"` translucency (`depth_write = false`), and `double_sided` normal orientation, automatically extracted from glTF materials and overridable per entity.
- Hardware GPU skeletal skinning (`skinned_vs.wgsl`, `skinned_shadow.wgsl`) caching bind-pose skinned mesh buffers and deforming joints via per-frame storage buffers across shadow and main/HDR passes.
- Screen-Space Ambient Occlusion (`ssao.wgsl` reading MSAA scene depth with separable blur, `ssao_intensity`, `ssao_radius`) composited in the HDR post-process pass.
- Showcase example `examples/sanctuary-3d` featuring a CAD colonnade sanctuary hall, equirectangular twilight skybox, chrome IBL mirror sphere, alpha-masked bronze diamond lattices, sorted translucent stained-glass panes, GPU-skinned guardian under a shadow-casting spotlight, 2-cascade CSM, and SSAO.

## Project identity and telemetry

The CLI owns [project IDs, bundle verification and development telemetry](fingerprints-and-telemetry.md). Simulation, rendering and gameplay scripting do not depend on the analytics client.
