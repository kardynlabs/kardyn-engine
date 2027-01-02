# Kardyn roadmap

Stability comes first. Fix broken CI, crashes, data loss and reproducible bugs before expanding features. The latest stable release is [v0.29.0](docs/v0.29.0.md). Defer mobile stability work and further editor changes.

Kardyn v0.29.0 adds [production validation checks](docs/v0.29.0.md) for 2D and 3D games. Test relocated builds, compare repeated replays and track memory through scene changes.

1. Protect save files, source assets and the last successful build. Check failure paths with temporary projects.
2. Keep CLI and MCP runs repeatable. Compare replay state across builds and check that failed commands preserve the active session.
3. Test clean installs, native launches and playable web exports. Check resource use with bounded runs and exercise regressions on Linux, macOS and Windows.

## Path to 1.0

The goal is a general-purpose 2D and 3D engine that developers can upgrade without losing projects, builds or player progress. Use games to check the engine. Keep performance-critical work in Rust and gameplay scripts in TypeScript.

- **v0.24.0, compatibility (released).** Validate supported targets, classify SDK capabilities, version project metadata and run games created with the previous CLI. See the [migration guide](docs/v0.24.0.md).
- **v0.25.0, stability (released).** Test interrupted writes, recover the last good state, and track memory and loaded assets through repeated scene changes.
- **v0.26.0, performance (released).** Measure and optimize CPU and GPU work on representative hardware. Check large scenes against repeatable baselines.
- **v0.27.0, platform reliability (released).** Verify installation, packaging and gameplay on Linux, Windows and macOS. Exercise the supported browser subset in real browsers.
- **v0.28.0, developer experience (released).** Improve diagnostics, migration tools, debugging, SDK and guides based on integration failures.
- **v0.29.0, production validation (released).** Exercise complete 2D and 3D projects and extended runs. Collect external developer results and resolve blocking failures.
- **[v1.0.0-beta](https://github.com/kardynlabs/kardyn-engine/releases/tag/v1.0.0-beta) (prerelease).** Test the [frozen CLI, SDK and MCP contracts](CONTRIBUTING.md#check-the-proposed-10-contract) and [replay and restore previous projects](docs/upgrade-checks.md).
- **[v1.0.0-rc](https://github.com/kardynlabs/kardyn-engine/releases/tag/v1.0.0-rc) (prerelease).** Rehearse signed packaging, clean installation and [upgrades from v0.29.0 and v1.0.0-beta](docs/upgrade-checks.md). Check recovery and rollback on each desktop target.
- **[v1.0.0-rc.2](https://github.com/kardynlabs/kardyn-engine/releases/tag/v1.0.0-rc.2) (prerelease).** Validate [desktop rendering](docs/environment.md#desktop-planar-reflections-in-rc2), check upgrades from all three published baselines, interrupt saves during publication, verify CLI opt-out and test the agent quickstart on a clean installation.
- **v1.0.0.** Review [independent developer feedback](https://github.com/kardynlabs/kardyn-engine/issues/85) and resolve blocking issues before the stable release. Publish the verified API, support matrix, compatibility policy and recovery guarantees.

Keep stable downloads pinned until each release is verified. Update the versioned developer documentation and landing page together. Publish prereleases separately from stable downloads.

## Feature tracks

For feature work, follow the tracks and numbered items in order. Pick the first eligible open issue with work remaining. For a large issue, ship one testable step at a time and keep the issue open until its acceptance criteria are met.

Follow the [Rust and TypeScript boundary](docs/architecture.md#rust-and-typescript-boundary) throughout. Rust owns every hot loop. TypeScript connects game rules to native operations. The [completed milestones](docs/architecture.md#roadmap) describe the starting point.

## Track 1. GPU performance and rendering realism

Completed in v0.6.0 for native rendering. See [measurements and limits](docs/instance-passes.md).

1. **Draw calls** [#16](https://github.com/kardynlabs/kardyn-engine/issues/16). The renderer batches compatible instances independently for each camera and shadow pass.
2. **Detail at scale** [#21](https://github.com/kardynlabs/kardyn-engine/issues/21). Rigid meshes support opt-in automatic LODs, and KTX2 textures use BC7 where supported. Decals and contact shadows complement SSAO.
3. **Dense scenes**. Clustered forward lighting and box occlusion culling reduce shading and geometry work. The headless renderer reports lights per cluster and hidden sections.

## Track 2. Rust physics, ballistics and navigation

Completed for native games in v0.7.0. See [the native APIs](docs/architecture.md#native-queries-navigation-and-articulation) and [Relay 07](examples/relay-3d/README.md).

1. **Multi-hit ballistics** [#14](https://github.com/kardynlabs/kardyn-engine/issues/14). Shots lose energy through cover and transfer momentum at impact. First-hit raycasts remain available.
2. **Navigation and perception** [#17](https://github.com/kardynlabs/kardyn-engine/issues/17). Rust handles sphere overlaps, vision cones, sight rays, 3D NavMesh paths, 2D A* and crowd steering.
3. **Articulated bodies**. Cone and swing-twist joints work alongside hinges for articulated ragdolls.

## Track 3. Android and iOS support

Deferred. Revisit mobile save persistence and device verification in a later milestone.

1. **Android** [#19](https://github.com/kardynlabs/kardyn-engine/issues/19). The [Android export](docs/android.md) builds APKs and app bundles with native touch controls, a safe-area layout and Vulkan or GLES for 2D. Verify gameplay, audio, frame timing and lifecycle recovery on physical devices.
2. **iOS** [#20](https://github.com/kardynlabs/kardyn-engine/issues/20). Verify the [Swift Metal host and XCFramework](docs/ios.md) on a simulator and hardware. Add stereo output.

## Track 4. Production game systems

1. **Responsive UI** [#18](https://github.com/kardynlabs/kardyn-engine/issues/18). [Desktop menus](docs/architecture.md#desktop-menus) use Rust flex and grid layouts, keyboard and pointer input and per-scene fonts [#5](https://github.com/kardynlabs/kardyn-engine/issues/5). The [Soundcheck example](examples/soundcheck-2d/README.md) exercises [toggles, choices and controller focus](docs/menu-controls.md) alongside the HUD. Check physical devices separately from synthetic touch tests. The [listener profile](examples/soundcheck-2d/README.md#listener-profile) demonstrates scrolling, [text entry](docs/text-input.md), [localization](docs/localization.md), contrast, captions and reduced motion. Screen reader integration and complex text shaping remain open.
2. **Controls and persistence**. [Named actions and preferences](docs/game-systems.md) support keyboard, mouse and controller bindings, Linux and Windows XInput rumble [#7](https://github.com/kardynlabs/kardyn-engine/issues/7), native macOS IOKit HID controller polling and player settings independent of save slots. [Input profiles](docs/input-profiles.md) add digital rebinding and map switching. Verify physical disconnects, reconnects and rumble on Linux and Windows. macOS force-feedback rumble remains open.
3. **Audio**. The [Rust mixer](docs/game-systems.md#music-and-spatial-sound) supports music fades [#6](https://github.com/kardynlabs/kardyn-engine/issues/6) and full-volume radii for spatial sounds. The [native audio guide](docs/audio-mixing.md) covers filters, shared delay or room effects and music transitions. Live playback supports [opt-in PCM WAV streaming](docs/audio-streaming.md). The [browser player](docs/browser.md) mixes file-backed clips, synthesized `frequency_hz` cues and opt-in `stream = true` PCM WAV tracks over bounded HTTP Range requests through Web Audio.
4. **Character gameplay**. [Beacon 03](examples/third-person-3d/README.md) covers third-person movement, camera collision and [animation transitions](docs/animation.md). [Signal Duel](examples/third-person-3d/README.md#signal-duel) exercises [melee timing](docs/combat.md) and [NPC decisions](docs/npcs.md). The controller requires native 3D. Native 2D and 3D games share combat, NPCs, [inventory and equipment](docs/inventory.md) and [abilities and status effects](docs/abilities.md).
5. **Multiplayer**. The [native preview](docs/multiplayer.md) supports two to eight players on trusted networks. Sparkshift exercises two-player prediction and reconnects, including [browser crossplay](docs/browser.md#sparkshift-crystal-race) over an opt-in WebSocket listener. [Relay Arena](docs/relay-arena.md) exercises four-player scripted synchronization over `kardyn host --players 4` and browser `?ws=` clients, alongside four- and eight-player native loopback tests. Replication covers selected transforms, component keys and manual animation playback. Larger scenes and wider cross-platform testing remain open.

## Track 5. Agent-first creator tooling and original games

1. **Performance and assets** [#22](https://github.com/kardynlabs/kardyn-engine/issues/22). [Replay benchmarks](docs/benchmarks/README.md) report simulation timings and optional offscreen frame percentiles in v0.8.0. [Portable glTF import](docs/architecture.md#portable-gltf-import) keeps Blender and Sculta assets in separate revisions and protects edits on reimport.
2. **Regression checks**. Native captures support pixel-diff thresholds [#10](https://github.com/kardynlabs/kardyn-engine/issues/10). Inspect spikes in the [F3 history graph](docs/frame-timing.md) [#9](https://github.com/kardynlabs/kardyn-engine/issues/9).
3. **Scene editing**. The [desktop scene editor](docs/architecture.md#desktop-scene-editor) previews local transforms and writes focused changes back to `scene.toml` on explicit save.
4. **Playable projects**. Use the [top-down 2D starter](docs/top-down-2d.md) ([#8](https://github.com/kardynlabs/kardyn-engine/issues/8)) and original games to test the full workflow, including WebGPU and WebAssembly parity for browser physics and skeletal animation.
