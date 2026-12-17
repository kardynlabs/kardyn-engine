#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "Building kardyn-wasm for wasm32-unknown-unknown (release)..."
cargo build --locked --target wasm32-unknown-unknown --release -p kardyn-wasm

WASM_SRC="$ROOT_DIR/target/wasm32-unknown-unknown/release/kardyn_wasm.wasm"
WASM_DST="$ROOT_DIR/web/kardyn_wasm.wasm"
cp "$WASM_SRC" "$WASM_DST"

SIZE_BYTES="$(wc -c < "$WASM_DST")"
echo "Wrote $WASM_DST ($SIZE_BYTES bytes)"
echo "Serve locally with: python3 -m http.server -d web 8080"
