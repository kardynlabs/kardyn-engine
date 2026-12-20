# Kardyn roadmap

Stability comes first. Fix broken CI, crashes, data loss and reproducible bugs before expanding features. Keep mobile support and further editor work on hold.

1. Protect save files, source assets and the last successful build. Check failure paths with temporary projects.
2. Keep CLI and MCP runs repeatable. Compare replay state across builds and check that failed commands preserve the active session.
3. Test clean installs, native launches and playable web exports. Check resource use with bounded runs and exercise regressions on Linux, macOS and Windows.

For feature work, follow the tracks and numbered items in order. Pick the first eligible open issue with work remaining. For a large issue, ship one testable step at a time and keep the issue open until its acceptance criteria are met.

Follow the [Rust and TypeScript boundary](docs/architecture.md#rust-and-typescript-boundary) throughout. Rust owns every hot loop. TypeScript connects game rules to native operations. The [completed milestones](docs/architecture.md#roadmap) describe the starting point.

## Track 1. GPU performance and rendering realism

Completed in v0.6.0 for native rendering. See [measurements and limits](docs/instance-passes.md).

1. **Draw calls** [#16](https://github.com/youhanasheriff/kardyn/issues/16). The renderer batches compatible instances independently for each camera and shadow pass.
2. **Detail at scale** [#21](https://github.com/youhanasheriff/kardyn/issues/21). Rigid meshes support opt-in automatic LODs, and KTX2 textures use BC7 where supported. Decals and contact shadows complement SSAO.
3. **Dense scenes**. Clustered forward lighting and box occlusion culling reduce shading and geometry work. The headless renderer reports lights per cluster and hidden sections.

## Track 2. Rust physics, ballistics and navigation

Completed for native games in v0.7.0. See [the native APIs](docs/architecture.md#native-queries-navigation-and-articulation) and [Relay 07](examples/relay-3d/README.md).

1. **Multi-hit ballistics** [#14](https://github.com/youhanasheriff/kardyn/issues/14). Shots lose energy through cover and transfer momentum at impact. First-hit raycasts remain available.
2. **Navigation and perception** [#17](https://github.com/youhanasheriff/kardyn/issues/17). Rust handles sphere overlaps, vision cones, sight rays, 3D NavMesh paths, 2D A* and crowd steering.
3. **Articulated bodies**. Cone and swing-twist joints work alongside hinges for articulated ragdolls.

## Track 3. First-class Android and iOS support

See [mobile builds and device checks](docs/mobile.md). Verify the same game on both physical platforms before closing this track.

1. **Shared controls and Android** [#19](https://github.com/youhanasheriff/kardyn/issues/19). Unify multi-touch, virtual joysticks and buttons in Rust. Account for safe areas and DPI. Tune mobile `wgpu` presets for Vulkan and GLES. Have `kardyn export --android` generate an NDK `cdylib` build and Gradle wrapper for APK and AAB output.
2. **iOS** [#20](https://github.com/youhanasheriff/kardyn/issues/20). Reuse the same input and scaling rules with a mobile Metal preset. Have `kardyn export --ios` generate an XCFramework and an Xcode project with a Swift and Metal host.

## Track 4. Production game systems

1. **Responsive UI** [#18](https://github.com/youhanasheriff/kardyn/issues/18). [Desktop menus](docs/architecture.md#desktop-menus) use Rust flex and grid layouts, keyboard and pointer input and per-scene fonts [#5](https://github.com/youhanasheriff/kardyn/issues/5). Touch input and safe areas remain open.
2. **Controls and persistence**. Map devices to named actions, add gamepad rumble [#7](https://github.com/youhanasheriff/kardyn/issues/7) and extend save/load beyond the existing named slots to preserve player settings.
3. **Audio**. Add music fades [#6](https://github.com/youhanasheriff/kardyn/issues/6) and extend spatial audio DSP in the Rust mixer.
4. **Multiplayer**. Build Rust networking primitives for input exchange and state snapshots. Keep packet processing out of scripts.

## Track 5. Agent-first creator tooling and original games

1. **Performance and assets** [#22](https://github.com/youhanasheriff/kardyn/issues/22). [Replay benchmarks](docs/benchmarks/README.md) report simulation timings and optional offscreen frame percentiles in v0.8.0. [Portable glTF import](docs/architecture.md#portable-gltf-import) keeps Blender and Sculta assets in separate revisions and protects edits on reimport.
2. **Regression checks**. Native captures support pixel-diff thresholds [#10](https://github.com/youhanasheriff/kardyn/issues/10). Surface frame spikes in the F3 history graph [#9](https://github.com/youhanasheriff/kardyn/issues/9).
3. **Scene editing**. The [desktop scene editor](docs/architecture.md#desktop-scene-editor) previews local transforms and writes focused changes back to `scene.toml` on explicit save.
4. **Playable projects**. Ship a top-down 2D starter [#8](https://github.com/youhanasheriff/kardyn/issues/8) and build original games in Kardyn. Use them to test the full workflow, including WebGPU and WebAssembly parity for browser physics and skeletal animation.
