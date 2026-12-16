# Kardyn

Kardyn is a lightweight, fast-compiling, headless-first 2D and 3D game engine with a Rust core and TypeScript gameplay scripting.

## Goals

- Deterministic fixed-timestep simulation decoupled from rendering.
- Unified 2D and 3D physics backed by Box2D (2D) and Jolt Physics (3D).
- Headless-first workflow: run, step, test, inspect state, and capture offscreen frames from the CLI.
- TypeScript gameplay scripts running in embedded QuickJS-ng with strict `.d.ts` bindings and fast reloads.
- Plain-text, schema-validated scene and prefab files.

## Workspace Layout

- `crates/kardyn-core`: entity handles, math, fixed-timestep clock, seeded RNG, scene format and validation.
- `crates/kardyn-physics`: unified deterministic 2D (Box2D) and 3D (Jolt Physics) physics layer.
- `crates/kardyn-script`: embedded QuickJS-ng runtime, TypeScript transpilation, and gameplay hooks.
- `crates/kardyn-render`: headless and windowed `wgpu` rendering.
- `crates/kardyn-cli`: command-line tool (`run`, `test --headless`, `capture`, `inspect`, `mcp`).

See [docs/architecture.md](docs/architecture.md) for architecture details and the milestone roadmap.

## Build

```bash
cargo check
```

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
