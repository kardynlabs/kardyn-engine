# Target validation for desktop and web

Pass `--target desktop` or `--target web` to `kardyn validate` to verify that a project's scenes, assets, and resolved TypeScript or JavaScript modules avoid capabilities that are absent on that target runtime before packaging or exporting.

```sh
kardyn validate examples/signal-drift --target desktop
kardyn validate examples/signal-drift --target web
kardyn validate examples/third-person-3d --target desktop
kardyn validate examples/third-person-3d --target web --json
```

Omitting `--target` leaves existing `kardyn validate` output, exit codes, and JSON fields unchanged. Validation runs without a window, GPU, or gameplay hook execution (`onInit` does not run). Use trusted projects. Resolving imports can evaluate module-level code.

## Desktop and web starter workflows

- `examples/signal-drift` and `kardyn init <dir> --template signal-drift` pass both `--target desktop` and `--target web`.
- `examples/third-person-3d` and `kardyn init <dir> --template third-person-3d` pass `--target desktop` and are refused for `--target web` because `script.ts` calls `world.setTrail(...)` unguarded (`world.setTrail` is not implemented in the browser player and throws a `TypeError` at runtime). Guard both trail calls to pass the check. The third-person controller and orbit camera already run on web.

A passing target check prints the target name in the summary line:

```text
PASS scene.toml (7 files, 16065 bytes, target=web)
```

When `--target web` finds unsupported capabilities, `kardyn validate` exits with a nonzero status and prints each file, line and column (for scripts) or scene location, capability ID, and remediation on standard error:

```text
Error: target validation failed for 'web' (2 unsupported capabilities in scene.toml):
  - script.ts:106:7 [motion_trail] world.setTrail: motion ribbon trails are not implemented in the browser runtime ('world.setTrail' is undefined on target 'web')
    help: Validate and export for '--target desktop', remove the trail call, or guard optional visual calls with 'typeof world.setTrail === "function"' or 'world.setTrail?.(...)'.
```

## Structured JSON reports

Combine `--target` with `--json` (and optionally `--affected-by <path>`) to inspect machine-readable compatibility data alongside the dependency graph.

| Field | Meaning |
| --- | --- |
| `target` | Requested target (`"desktop"` or `"web"`), omitted when `--target` is not supplied |
| `target_validation.target` | Checked target name |
| `target_validation.compatible` | `true` when `error_count` is `0`, `false` when target capabilities fail |
| `target_validation.error_count` | Number of target errors |
| `target_validation.diagnostics` | Sorted list of `{ file, line?, column?, capability, severity, location?, symbol, message, help }` records |

When `--target <target> --json` fails target compatibility after building a valid dependency graph, `kardyn validate` writes the complete JSON report (with `compatible: false` and `diagnostics`) to standard output, writes the failure summary to standard error, and returns a nonzero exit code. Broken TOML or JSON scenes, missing assets, and unresolved script imports still fail during dependency discovery before a JSON report is emitted.

## Checked capabilities

`--target desktop` accepts the full native Box2D, Jolt 3D, `wgpu`, audio, and QuickJS feature set verified by dependency discovery. `--target web` accepts all APIs implemented by the browser player (including JavaScript approximations such as `world.moveThirdPerson`, `world.orbitCamera`, `world.setIK`, `world.setAudioAuxEffect`, and bounding-box mesh colliders) and refuses capabilities that are actually unimplemented on web across every reachable scene (including merged prefabs and `scene.scenes` transitions) and every resolved runtime module:

| Capability ID | Scene or script construct | Desktop | Web | Action for web compatibility |
| --- | --- | --- | --- | --- |
| `motion_trail` | `world.setTrail(...)` or `entities[].trail` | Supported | Refused (script guards allowed) | Export for `desktop`, omit `trail`, or guard optional script calls |
| `particle_emitter` | `world.setEmitter(...)` or `entities[].emitter` | Supported | Refused (script guards allowed) | Export for `desktop`, use `world.spawnParticles(...)`, or guard optional script calls |
| `post_process_control` | `world.setPostProcess(...)` | Supported (3D) | Refused (script guards allowed) | Export for `desktop`, or guard optional script calls |
| `projected_decals` | Non-empty `post_process.decals` | Supported (3D) | Refused | Export for `desktop`, or omit `post_process.decals` |
| `heightfield_terrain` | `collider.shape = "heightfield"`, `render.primitive = "heightfield"`, or `render.terrain` | Supported (3D) | Refused | Export for `desktop`, or use a glTF mesh with `box`, `plane`, or mesh colliders |
| `articulated_joint` | `joints[].kind = "cone"` or `"swing_twist"` | Supported (3D) | Refused | Export for `desktop`, or use `fixed`, `revolute`, or `distance` joints |
| `joint_motor` | `joints[].motor_speed` or `joints[].max_motor_torque` | Supported | Refused | Export for `desktop`, or drive rotation from scripts without motor fields |
| `reflection_probe` | `lighting.reflection_probe` | Supported (3D) | Refused | Export for `desktop`, or remove `lighting.reflection_probe` |
| `web_output_collision` | Distinct scenes or scripts mapping to the same exported `.json` or `.js` path | Not applicable | Refused | Rename colliding scene or script files (for example `same.ts` and `same.mjs`) |

### Sharing optional desktop visual calls with browser builds

`world.setPostProcess`, `world.setEmitter`, and `world.setTrail` are `undefined` on `world` in the browser player. Calling them directly throws a `TypeError` at runtime in the browser, so `--target web` refuses unguarded calls. Projects shared between desktop and web (such as `examples/fps-3d/script.ts`) can guard optional visual calls explicitly:

```ts
if (typeof world.setPostProcess === "function") {
  world.setPostProcess({ decals: marks });
}

world.setEmitter?.("torch", null);
world.setTrail?.("gauntlet", null);
```

## SDK target and stability annotations

`sdk/kardyn.d.ts` annotates interfaces and `WorldApi` members with two JSDoc tags:

- `@target desktop, web` or `@target desktop`: reflects whether an API is implemented in both runtimes or only in the native desktop runtime (`setPostProcess`, `setEmitter`, `setTrail`, `ParticleProfile`, `ParticleEmitterDesc`, `TrailDesc`, `Decal`, and `PostProcessSpec` are `@target desktop`; all other `WorldApi` methods are `@target desktop, web`).
- `@stability stable-candidate`: candidate v1.0 cross-target contract (lifecycle hooks, deterministic clock and PRNG, entity transforms and rigid-body impulses, `moveCharacter`, first-hit `raycast` and spatial queries, camera and lights, `spawnParticles`, debug shapes, input and profiles, HUD and retained menus, `i18n`, audio playback, filters, aux effects, and music transitions, `state`, `settings`, save slots, scene transitions, `components`, `events`, `pools`, `inventory`, `abilities`, melee combat, and glTF animation playback and state machines).
- `@stability experimental`: preview or specialized APIs whose parameters, solver details, or wire format may change before v1.0 (`network`, `orbitCamera`, `moveThirdPerson`, `setIK`, `setAnimationMix`, `setAnimationBlendValue`, `setAnimationLayerWeight`, `setAnimationMotion`, `animationEvents`, `rootMotion`, `impacts`, `configureNavigation`, `findPath`, `setDestination`, `stopNavigation`, `navigationStatus`, `configureNpc`, `stopNpc`, `npcState`, `raycastAll`, `fireRound`, `setPostProcess`, `setEmitter`, and `setTrail`).

## How script inspection works and its limits

Target validation reuses the native QuickJS and SWC module dependency graph from `kardyn validate`:

1. Only entry scripts declared in `[[scripts]]` across reachable scenes (`entry` and `scene.scenes`) and their resolved relative runtime imports (`import` and `export ... from`) are inspected. Unreferenced files in the project folder are ignored.
2. SWC parses the original source, so diagnostics point to the original line and column even in TypeScript. The check visits runtime expressions, including template substitutions. It skips types, comments, string contents and regular expression text.

Keep these static analysis and runtime limits in mind:

- **Dynamic property lookups.** Computed lookups with non-literal keys (such as `world[key]`, `Reflect.get(world, name)`, or `eval`) cannot be resolved statically.
- **Receiver names and types.** The checker recognizes `w`, `world`, the first parameter of named lifecycle functions, bindings annotated with `WorldApi` and simple aliases. An unrelated object named `world` can trigger a false positive. More complex aliases and functions returning a world object can evade the check. Run `tsc -p tsconfig.json` separately for type checking.
- **Feature guards.** Use the `typeof` comparison or optional method call shown above. A guard must cover the same receiver and method. The check also recognizes early returns such as `if (typeof w.setTrail !== "function") return;`. It reports unguarded references even in unused helpers or branches such as `if (false)`.
- **Approximate browser subsystems.** `--target web` accepts every API implemented by the browser player even when its implementation is an approximation of the native runtime. Browser physics (`web/physics.mjs`), CPU skinning and IK (`web/animation.mjs`), and Web Audio room effects (`web/ui_audio_input.mjs`) differ from Box2D, Jolt, `wgpu`, and the Rust audio mixer: `convex_hull` and `trimesh` colliders use bounding boxes, contact trajectories and stacks can diverge, mesh shaders evaluate up to four point lights, and `ParticleBurstSpec.profile` is ignored. Test gameplay behavior in the browser or with `node scripts/test-browser-parity.mjs`.
- **Browser host requirements.** Eager audio clips such as `.ogg` depend on browser `decodeAudioData` codec support at runtime (check target browsers such as Safari when using Ogg Vorbis instead of PCM WAV), `stream = true` WAV streaming requires HTTP serving rather than `file://`, and WebGPU requires `https://` or `localhost`.
