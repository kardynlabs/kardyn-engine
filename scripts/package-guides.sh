#!/usr/bin/env bash
# Keep the same set of offline guides in every artifact.
set -euo pipefail
destination="${1:?expected archive directory}/docs"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="${2:?expected workspace version}"
target="${3:?expected target triple or wasm32}"
mkdir -p "$destination"
guides=(
    architecture android ios game-systems frame-timing instance-passes fingerprints-and-telemetry
    abilities animation combat inventory npcs components entity-pools project-validation scene-transitions
    animation-mixing animation-motion ik impacts
    environment terrain particles profiling streaming shader-cache quality
    v0.29.0 v0.28.0 v0.27.0 v0.26.0 v0.25.0 perf-gate
    v0.24.0 target-validation upgrade-checks
    v0.23.0 v0.22.0 v0.21.0 relay-arena v0.20.0 signal-drift v0.19.0 v0.18.0 browser v0.17.0 multiplayer network-scripting
    v0.16.0 menu-controls input-profiles top-down-2d audio-mixing audio-streaming text-input localization
)
for guide in "${guides[@]}"; do
    cp "$root/docs/$guide.md" "$destination/"
done
cp -R "$root/docs/benchmarks" "$destination/"

# Keep offline links where the target ships. Other links use the matching source tag.
source_dirs='crates|scripts'
if [[ "$target" == wasm32 ]]; then
    source_dirs='crates|examples|sdk|scripts'
fi
for guide in "$destination"/*.md "$destination"/benchmarks/*.md; do
    sed -E "s@\\]\\((\\.\\./)+($source_dirs)/@](https://github.com/kardynlabs/kardyn-engine/blob/v$version/\\2/@g" \
        "$guide" > "$guide.tmp"
    mv "$guide.tmp" "$guide"
done
