#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
: "${ANDROID_HOME:?Set ANDROID_HOME to the Android SDK directory}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/29.0.14206865}"
case "$(uname -s)" in
    Linux) host=linux-x86_64 ;;
    Darwin) host=darwin-x86_64 ;;
    *) echo "Build on Linux or macOS" >&2; exit 1 ;;
esac
toolchain="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host"
case "${1:-arm64-v8a}" in
    arm64-v8a) abi=arm64-v8a; cpu=aarch64 ;;
    x86_64) abi=x86_64; cpu=x86_64 ;;
    *) echo "Expected arm64-v8a or x86_64" >&2; exit 1 ;;
esac
target="$cpu-linux-android"
suffix="${cpu}_linux_android"
upper=$(echo "$suffix" | tr '[:lower:]' '[:upper:]')
export "CC_$suffix=$toolchain/bin/${target}26-clang"
export "CXX_$suffix=$toolchain/bin/${target}26-clang++"
export "AR_$suffix=$toolchain/bin/llvm-ar"
export "CARGO_TARGET_${upper}_LINKER=$toolchain/bin/${target}26-clang"
export "BINDGEN_EXTRA_CLANG_ARGS_$suffix=--sysroot=$toolchain/sysroot --target=${target}26"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/engine/target}"
cargo build --manifest-path engine/Cargo.toml --target "$target" --locked -p kardyn-mobile --release
out=app/src/main/jniLibs/$abi
mkdir -p "$out"
"$toolchain/bin/llvm-strip" --strip-debug -o "$out/libkardyn_mobile.so" "$CARGO_TARGET_DIR/$target/release/libkardyn_mobile.so"
