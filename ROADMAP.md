# Kardyn roadmap

Fix broken CI and reported bugs first. For feature work, follow the tracks and the numbered items within each track in order. Pick the first open issue with work remaining. For a large issue, ship one testable step at a time and keep the issue open until its acceptance criteria are met.

Follow the [Rust and TypeScript boundary](docs/architecture.md#rust-and-typescript-boundary) throughout. Rust owns every hot loop. TypeScript connects game rules to native operations. The [completed milestones](docs/architecture.md#roadmap) describe the starting point.

## Track 1. GPU performance and rendering realism

1. **Draw calls** [#16](https://github.com/youhanasheriff/kardyn/issues/16). Extend GPU instancing in `kardyn-render`. Batch compatible draws per camera and shadow pass, then compare draw counts and frame times on the same scene.
2. **Detail at scale** [#21](https://github.com/youhanasheriff/kardyn/issues/21). Add automatic mesh LODs and KTX2 textures with BC7 compression where supported. Add decals and contact shadows, then tune existing SSAO against repeatable captures.
3. **Dense scenes**. Add clustered forward lighting and occlusion culling. Measure how many lights and objects each frame actually processes.

## Track 2. Rust physics, ballistics and navigation

1. **Multi-hit ballistics** [#14](https://github.com/youhanasheriff/kardyn/issues/14). Account for material thickness, energy loss and impulses as a round passes through cover. Preserve first-hit raycasts.
2. **Navigation and perception** [#17](https://github.com/youhanasheriff/kardyn/issues/17). Provide `overlapSphere`, vision cones and line-of-sight queries. Add 3D NavMesh paths, 2D A* and crowd steering with deterministic replay.
3. **Articulated bodies**. Extend existing Jolt joints with the constraints and limits needed for ragdolls.

## Track 3. First-class Android and iOS support

1. **Shared controls and Android** [#19](https://github.com/youhanasheriff/kardyn/issues/19). Unify multi-touch, virtual joysticks and buttons in Rust. Account for safe areas and DPI. Tune mobile `wgpu` presets for Vulkan and GLES. Have `kardyn export --android` generate an NDK `cdylib` build and Gradle wrapper for APK and AAB output.
2. **iOS** [#20](https://github.com/youhanasheriff/kardyn/issues/20). Reuse the same input and scaling rules with a mobile Metal preset. Have `kardyn export --ios` generate an XCFramework and an Xcode project with a Swift and Metal host.

## Track 4. Production game systems

1. **Responsive UI** [#18](https://github.com/youhanasheriff/kardyn/issues/18). Build declarative flex and grid layout in Rust for menus, buttons and sliders across desktop and mobile. Support per-scene fonts [#5](https://github.com/youhanasheriff/kardyn/issues/5).
2. **Controls and persistence**. Map devices to named actions, add gamepad rumble [#7](https://github.com/youhanasheriff/kardyn/issues/7) and extend save/load beyond the existing named slots to preserve player settings.
3. **Audio**. Add music fades [#6](https://github.com/youhanasheriff/kardyn/issues/6) and extend spatial audio DSP in the Rust mixer.
4. **Multiplayer**. Build Rust networking primitives for input exchange and state snapshots. Keep packet processing out of scripts.

## Track 5. Agent-first creator tooling and original games

1. **Performance and assets** [#22](https://github.com/youhanasheriff/kardyn/issues/22). Build `kardyn bench` on existing profiling with repeatable runs and JSON reports. Add `kardyn import` for Blender and Sculta glTF assets.
2. **Regression checks**. Compare captures with pixel-diff thresholds [#10](https://github.com/youhanasheriff/kardyn/issues/10) and surface frame spikes in the F3 history graph [#9](https://github.com/youhanasheriff/kardyn/issues/9).
3. **Scene editing**. Add a lightweight `--editor` mode with transform gizmos that write focused changes back to `scene.toml`.
4. **Playable projects**. Ship a top-down 2D starter [#8](https://github.com/youhanasheriff/kardyn/issues/8) and build original games in Kardyn. Use them to test the full workflow, including WebGPU and WebAssembly parity for browser physics and skeletal animation.
