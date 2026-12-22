#!/usr/bin/env bash
# Package only the missing Mac targets. Never launch the packaged executables.
set -euo pipefail
plan="${1:?expected recovery plan}"
source_dir="${2:?expected immutable source checkout}"
assets="${3:?expected asset directory}"
helper_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
env -u SIGNING_KEY python3 "$helper_dir/release-recovery.py" validate-source --plan "$plan" --source "$source_dir"
unset GH_TOKEN
key_path="${RUNNER_TEMP:?}/kardyn-recovery-signing.key"
trap 'rm -f "$key_path"' EXIT
umask 077
test -n "${SIGNING_KEY:?missing release signing key}"
printf '%s\n' "$SIGNING_KEY" > "$key_path"
unset SIGNING_KEY
derived_key="$(openssl pkey -in "$key_path" -pubout -outform DER | tail -c 32 | shasum -a 256 | cut -d ' ' -f 1)"
test "$derived_key" = e6c41b21256c2a482a98598f2bc5a029b003754b28ed61e6e72350e2249d2b21
export KARDYN_SIGNING_KEY_FILE="$key_path"
while IFS= read -r target; do
  case "$target" in
    aarch64-apple-darwin) export CMAKE_OSX_ARCHITECTURES=arm64; expected_arch=arm64 ;;
    x86_64-apple-darwin) export CMAKE_OSX_ARCHITECTURES=x86_64; expected_arch=x86_64 ;;
    *) echo 'Unexpected recovery target' >&2; exit 1 ;;
  esac
  bash "$source_dir/scripts/package-release.sh" "$assets" "$target"
  test "$(lipo -archs "$source_dir/target/$target/release/kardyn")" = "$expected_arch"
done < <(python3 -c 'import json,sys; print("\n".join(json.load(open(sys.argv[1]))["missing"]))' "$plan")
