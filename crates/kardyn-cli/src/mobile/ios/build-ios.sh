#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
command -v xcodebuild >/dev/null || { echo "Xcode on macOS is required" >&2; exit 1; }
export IPHONEOS_DEPLOYMENT_TARGET=16.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/build/target}"
export LIBCLANG_PATH="${LIBCLANG_PATH:-$(dirname "$(xcrun --find clang)")/../lib}"
python3 prepare.py
build_slice() {
    local target="$1" sdk="$2" clang="$3"
    local sysroot
    sysroot=$(xcrun --sdk "$sdk" --show-sdk-path)
    SDKROOT="$sysroot" BINDGEN_EXTRA_CLANG_ARGS="-isysroot $sysroot -target $clang" \
        cargo build --manifest-path build/runtime/Cargo.toml --locked \
            --release --target "$target" -p kardyn-mobile
}
build_slice aarch64-apple-ios iphoneos arm64-apple-ios16.0
build_slice aarch64-apple-ios-sim iphonesimulator arm64-apple-ios16.0-simulator
stage=$(mktemp -d "$PWD/build/framework.XXXXXX")
xcodebuild -create-xcframework \
    -library "$CARGO_TARGET_DIR/aarch64-apple-ios/release/libkardyn_mobile.a" -headers "$PWD/include" \
    -library "$CARGO_TARGET_DIR/aarch64-apple-ios-sim/release/libkardyn_mobile.a" -headers "$PWD/include" \
    -output "$stage/KardynMobile.xcframework"
if [[ -e KardynMobile.xcframework ]]; then
    mv KardynMobile.xcframework "$stage/previous.xcframework"
fi
mv "$stage/KardynMobile.xcframework" .
