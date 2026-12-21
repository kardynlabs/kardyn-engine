---
name: kardyn-contribute
description: Contribute bug fixes, features, examples, or documentation to the Kardyn engine repository. Use when modifying Rust crates, TypeScript SDK types, examples, or workflows, creating branches and pull requests, running CI checks, verifying CLA and commercial-use compliance, or reviewing PRs for merge.
---

# Contributing to Kardyn

Follow this workflow for every change to the Kardyn repository (for both human contributors and coding agents). Never commit or push directly to `main`; all changes land through focused branches and pull requests reviewed by maintainers.

## 1. Crate Architecture and Boundaries

Keep changes scoped to the right crate and respect dependency direction (no circular dependencies):

| Crate / Path | Owns | Must NOT own |
| --- | --- | --- |
| `crates/kardyn-core` | Entity handles, `glam` math, fixed clock, seeded RNG, input/replay logs, WAV decoder/mixer, prefabs, tilemaps, TOML/JSON scene schema and validation | `wgpu`, `winit`, QuickJS, Box2D/Jolt, OS audio sinks |
| `crates/kardyn-audio` | Real-time 64-voice polyphonic mixer + OS sinks (Linux PulseAudio/ALSA via `libloading`, macOS CoreAudio and Windows WASAPI via `cpal`) | Rendering, windowing, physics |
| `crates/kardyn-physics` | Unified 2D (Box2D v3) and 3D (Jolt Physics 5.7 deterministic mode) backends, shapes, layers/masks, CCD, sensors, joints, raycasts, character sweeps | Rendering, scripting |
| `crates/kardyn-script` | QuickJS-ng runtime, SWC in-process TypeScript transpiler, relative module loader, transactional hot reload, memory/timeout guards | Direct `wgpu` calls |
| `crates/kardyn-render` | `wgpu` headless + windowed renderer (MSAA, CSM + spotlight shadows, IBL skybox, SSAO, alpha mask/blend, GPU skinning, instancing, HDR bloom, fog, particles, debug gizmos, HUD, gamepad) | Physics stepping or script execution |
| `crates/kardyn-runtime` | Simulation orchestrator uniting core, physics, scripting, hierarchies/bone sockets, multi-scene transitions, save slots, hot reload, recording/replay, determinism diff | CLI argument parsing |
| `crates/kardyn-cli` | `kardyn` binary, CLI subcommands, `kardyn package`, Ed25519 verification, local telemetry, and 7-tool stdio MCP server | Core simulation logic duplicated outside `kardyn-runtime` |
| `crates/kardyn-wasm` | `wasm32-unknown-unknown` C-ABI runtime + `web/` browser runner | Native-only OS dependencies |
| `sdk/kardyn.d.ts` | Authoritative TypeScript types for gameplay scripts | Runtime implementation |

When adding a new script API:
1. Update `crates/kardyn-script` (and `crates/kardyn-runtime` if simulation state changes).
2. Update `sdk/kardyn.d.ts` in the same PR.
3. Add or update an automated test and verify all example scripts pass strict `tsc`.

## 2. Branch and Pull Request Flow

1. **Sync and branch off `main`:**
   ```sh
   git fetch origin
   git switch -c fix/short-descriptive-name origin/main
   ```
   Use clear branch prefixes: `feat/`, `fix/`, `docs/`, `refactor/`, `test/`, `ci/`.
   External contributors should fork `kardynlabs/kardyn-engine`, branch from `main`, and open a PR against `kardynlabs/kardyn-engine:main`.

2. **Keep commits small, clean, and self-contained:**
   - One logical fix or feature per PR.
   - Include a regression test for every bug fix (unit test in the relevant crate and/or integration test in `crates/kardyn-cli/tests/integration.rs`).
   - Never commit secrets, local build outputs (`dist/`, `out/`), or private game assets.
   - List any third-party code or assets and their license in the PR description.

3. **Run every local CI gate before pushing:**
   ```sh
   # Formatting
   cargo fmt --all -- --check

   # Strict Clippy (warnings denied)
   cargo clippy --workspace --all-targets --locked -- -D warnings

   # Full workspace test suite (includes determinism, rendering, physics, MCP, CLI)
   cargo test --workspace --locked

   # WebAssembly build check
   cargo build --locked --target wasm32-unknown-unknown --release -p kardyn-wasm

   # Strict TypeScript check on SDK and every example
   npx --yes -p typescript bash -c '
     set -euo pipefail
     for f in examples/*/*.ts; do
       if [ "$(basename "$f")" = "constants.ts" ]; then continue; fi
       tsc --noEmit --strict --target ES2022 --module ESNext --moduleResolution bundler --allowImportingTsExtensions --lib ES2022 sdk/kardyn.d.ts "$f"
     done
   '
   ```
   If you changed `Cargo.toml` dependencies, verify `Cargo.lock` is updated and `--locked` passes.
   If you changed cross-platform code (`kardyn-audio`, paths, scripts, `cfg` blocks), verify Linux, macOS, and Windows CI jobs all pass on the PR.

4. **Open a pull request against `main`:**
   - Fill out every section in `.github/PULL_REQUEST_TEMPLATE.md`:
     - Summary and motivation
     - Base commit SHA (`git rev-parse --short origin/main`)
     - Build/test commands run and observed results
     - Third-party material and license (or `None`)
     - Signed [CLA](../../CLA.md) confirmation (required before merge)
   - For commercial games that modify the engine, follow [COMMERCIAL-USE.md](../../COMMERCIAL-USE.md) and submit all engine changes with a signed CLA before commercial distribution or monetization.

## 3. Coding and Determinism Standards

- **Determinism is non-negotiable:** Simulation stepping, physics, RNG, and script execution must remain bit-exact across runs. Never introduce non-deterministic `HashMap` iteration order into physics stepping, entity updates, or serialized snapshots (use `BTreeMap` / deterministic ordering).
- **Safe asset handling:** Reject malformed glTF/WAV/TOML inputs cleanly with typed errors; never panic on untrusted user files.
- **Cross-platform builds:** Keep Linux free of hard `-dev` audio link dependencies (dynamic `libloading` on Linux; `cpal` scoped to `cfg(any(target_os = "macos", target_os = "windows"))`). Guard Unix-only tests with `#[cfg(unix)]`.
- **Headless friendliness:** Rendering and audio must degrade cleanly on CI hosts without physical GPUs or audio hardware (`force_fallback_adapter` in `wgpu`, `AudioBackendKind::Null` fallback in `kardyn-audio`).

## 4. Maintainer Review and Merge Checklist

Before merging any PR into `main`:
1. All required CI checks are green (`Format, Clippy, WASM, TypeScript`, `Test (Linux x86_64)`, `Test (macOS arm64)`, `Test (Windows x86_64)`).
2. Contributor has signed the [CLA](../../CLA.md) (in the PR comment or via linked prior signature).
3. Diff is scoped cleanly to the stated issue, includes regression tests, and keeps `sdk/kardyn.d.ts` and `docs/architecture.md` in sync where APIs changed.
4. No secrets, private assets, or incompatible third-party licenses exist in the diff or commit history.
5. Prefer **Squash and merge** for feature/fix PRs to keep `main` history linear and clean.
