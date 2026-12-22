#!/usr/bin/env bash
# Keep the same set of offline guides in every artifact.
set -euo pipefail
destination="${1:?expected archive directory}/docs"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$destination"
guides=(
    architecture android ios game-systems frame-timing instance-passes fingerprints-and-telemetry
    abilities animation combat inventory npcs components entity-pools project-validation scene-transitions
    animation-mixing animation-motion ik impacts
    environment terrain particles profiling streaming shader-cache quality
    v0.16.0 menu-controls input-profiles top-down-2d audio-mixing audio-streaming text-input localization
)
for guide in "${guides[@]}"; do
    cp "$root/docs/$guide.md" "$destination/"
done
cp -R "$root/docs/benchmarks" "$destination/"
