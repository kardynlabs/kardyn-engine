#!/usr/bin/env bash
# Write a guide for the actual archive, independent of the current installer defaults.
set -euo pipefail
tag="v${1:?expected workspace version}"
target="${2:?expected target triple or wasm32}"
printf '# Kardyn %s\n\n' "$tag"
printf 'This archive contains the `%s` build. [Release downloads](https://github.com/kardynlabs/kardyn-engine/releases/tag/%s) include the other targets and SHA-256 checksums.\n\n' "$target" "$tag"

if [[ "$target" == wasm32 ]]; then
    cat <<'GUIDE'
## Browser runtime

See the [browser guide](docs/browser.md) for renderer selection, browser limits and the [Sparkshift WebSocket client](web/sparkshift.html).

The [JavaScript runtime](web/kardyn.js), [WebAssembly module](web/kardyn_wasm.wasm) and [page template](web/index.html) are for hosting exported projects. To build a playable site with scene data, download the matching desktop archive and run the following from its extracted directory.

```sh
./kardyn export --web examples/flappy-bird/scene.toml --out site
```

On Windows use `.\kardyn.exe`. Serve the exported directory over HTTP with the `application/wasm` MIME type for WebAssembly. Try the [playable examples](https://kardynlabs.github.io/kardyn-engine/).
GUIDE
else
    bin='./kardyn'
    if [[ "$target" == *windows* ]]; then bin='.\kardyn.exe'; fi
    race='./examples/sparkshift/sparkshift'
    if [[ "$target" == *windows* ]]; then race='.\examples\sparkshift\sparkshift.exe'; fi
    cat <<GUIDE
## Run the bundled CLI

Run \`$bin telemetry status\` to check configuration. Configured developer CLIs report pseudonymous project activity to PostHog US by default. Run \`$bin telemetry disable\` before your first project to opt out. Exported games do not report. [Telemetry details](docs/fingerprints-and-telemetry.md)

Extract the entire archive, open a terminal in the extracted directory and use the included executable. This keeps the [SDK](sdk/kardyn.d.ts) and [examples](examples/) on the same version as the engine.

\`\`\`text
$bin --version
$bin test --headless examples/third-person-3d/scene.toml --replay examples/third-person-3d/equipment.json
$bin run examples/third-person-3d/scene.toml --window
$bin test --headless examples/soundcheck-2d/profile.toml --replay examples/soundcheck-2d/profile.json
$bin --help
$race check
$race host --bot
\`\`\`

The first command should print \`kardyn ${tag#v}\`. See [Beacon 03](examples/third-person-3d/README.md) for controls and replay scenarios. The [listener profile](examples/soundcheck-2d/README.md#listener-profile) demonstrates text entry, scrolling and language selection. Try [Caldera](examples/sanctuary-3d/CALDERA.md) to check terrain and reflections or [stress-test large scenes](docs/benchmarks/stress-scenes.md).
GUIDE
fi
cat <<'GUIDE'

## Guides

See [project validation](docs/v0.29.0.md) for repeatable 2D and 3D tests.
See [project diagnostics](docs/v0.28.0.md) for SDK checks and metadata migration.
See [desktop packaging checks](docs/v0.27.0.md) for standalone launch and web manifest verification.
See [v0.26.0 performance checks](docs/v0.26.0.md) for large-scene benchmarks and rendering limits.
See [v0.25.0 recovery and stability](docs/v0.25.0.md) for native saves and scene assets.

Read the [v0.24.0 upgrade notes](docs/v0.24.0.md) before changing project metadata. Check your [target platform](docs/target-validation.md) and [test a previous build](docs/upgrade-checks.md).

See the [v0.23.0 upgrade notes](docs/v0.23.0.md) for the standalone `kardyn init --template third-person-3d` starter template and compact entity-filtered MCP inspection.

See the [v0.22.0 upgrade notes](docs/v0.22.0.md) for the standalone `kardyn init --template signal-drift` starter and the [Signal Drift walkthrough](docs/signal-drift.md).

See the [v0.21.0 upgrade notes](docs/v0.21.0.md) for the native macOS IOKit HID gamepad backend, browser `stream = true` PCM WAV audio streaming and the four-player [Relay Arena walkthrough](docs/relay-arena.md).

See the [v0.20.0 upgrade notes](docs/v0.20.0.md) for browser `frequency_hz` audio synthesis, physics joints, `kardyn host` WebSocket sessions and the [Signal Drift walkthrough](docs/signal-drift.md).

See the [v0.19.0 upgrade notes](docs/v0.19.0.md) for the Relay Garden workflow, dependency provenance diagnostics and safe `--force` exports.

See the [v0.18.0 upgrade notes](docs/v0.18.0.md) to re-export projects, check seeded replays and join a native Sparkshift host from the [browser player](docs/browser.md).

See the [v0.17.0 upgrade notes](docs/v0.17.0.md) for [native multiplayer](docs/multiplayer.md), [hosted script input](docs/network-scripting.md) and trusted LAN requirements.

See the [v0.16.0 upgrade notes](docs/v0.16.0.md) for changes to native input and audio, replay compatibility and platform limits.

Start with [architecture](docs/architecture.md) and [game systems](docs/game-systems.md). The native runtime supports [inventory and equipment](docs/inventory.md), [abilities](docs/abilities.md), [animation](docs/animation.md) and [combat](docs/combat.md).

The [top-down 2D starter](docs/top-down-2d.md), [native menu controls](docs/menu-controls.md), [text input](docs/text-input.md), [localization](docs/localization.md), [input profiles](docs/input-profiles.md), [audio mixing](docs/audio-mixing.md) and [WAV streaming](docs/audio-streaming.md) cover desktop projects.

For multi-scene games, see [components and events](docs/components.md), [entity pools](docs/entity-pools.md), [scene transitions](docs/scene-transitions.md) and [project validation](docs/project-validation.md).

Try [physics diagnostics](docs/impacts.md) with [animation mixing](docs/animation-mixing.md), [motion and cues](docs/animation-motion.md) and [inverse kinematics](docs/ik.md).

See [terrain](docs/terrain.md), [environment lighting](docs/environment.md), [particles](docs/particles.md), [quality settings](docs/quality.md), [profiling](docs/profiling.md), [asset streaming](docs/streaming.md) and [shader caching](docs/shader-cache.md) for the native graphics features.

See [release verification and telemetry](docs/fingerprints-and-telemetry.md) and the [license](LICENSE).
GUIDE
