# Kardyn v0.22.0

Kardyn v0.22.0 introduces the standalone `signal-drift` starter template and 15-minute customize-to-web workflow, alongside Rust 1.94 workspace lint cleanup and a Track 4 roadmap refresh.

## Highlights

- **Standalone `signal-drift` starter template.** `kardyn init <dir> --template signal-drift` scaffolds a complete multi-scene 2D arcade project (`scene.toml`, `arena.toml`, `summary.toml`, `title.ts`, `arena.ts`, `summary.ts`, `shared.ts`, `replay.json`, `README.md`, `tsconfig.json`, `sdk/kardyn.d.ts`, `AGENTS.md`, `.mcp.json`, and bundled skills). Imports are rewritten to `./sdk/kardyn`, the entry scene and replay bind to the project name, `--mode 3d` is rejected with a clear error, and all target files are protected unless `--force` is passed.
- **Rust 1.94 Clippy fixes.** Cleans up workspace lints under Rust 1.94 in `crates/kardyn-core/src/audio/stream.rs` and `crates/kardyn-render/src/window.rs` so `cargo clippy --workspace --all-targets --locked -- -D warnings` stays clean.
- **Track 4 roadmap refresh.** Updates `ROADMAP.md` to reflect shipped macOS IOKit HID controller polling, browser `stream = true` PCM WAV HTTP Range streaming, and four-player scripted synchronization in Relay Arena.

## Guides and checks

- [Signal Drift walkthrough](signal-drift.md)
- [v0.21.0 release notes](v0.21.0.md)
- [Browser player](browser.md)
