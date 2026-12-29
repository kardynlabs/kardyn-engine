#!/usr/bin/env bash
set -euo pipefail

# Build and archive a self-contained Kardyn CLI release archive (.tar.gz on Unix, .zip on Windows) + SHA-256 checksum.
# Usage: ./scripts/package-release.sh [out_dir] [target_triple] [--prebuilt-macos]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR_RAW="${1:-${ROOT_DIR}/dist}"
mkdir -p "${OUT_DIR_RAW}"
OUT_DIR="$(cd "${OUT_DIR_RAW}" && pwd)"
TARGET="${2:-}"

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "${ROOT_DIR}/Cargo.toml" | head -n 1)"
if [[ -z "${VERSION}" ]]; then
  echo "error: could not determine workspace version from Cargo.toml" >&2
  exit 1
fi

BUILD_ARGS=(--release --locked -p kardyn-cli --bin kardyn -p kardyn-runtime --example sparkshift)
if [[ -n "${TARGET}" ]]; then
  TRIPLE="${TARGET}"
  BUILD_ARGS+=(--target "${TARGET}")
  BIN_DIR="${ROOT_DIR}/target/${TARGET}/release"
else
  TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
  BIN_DIR="${ROOT_DIR}/target/release"
fi

BIN_NAME="kardyn"
IS_WINDOWS=0
if [[ "${TRIPLE}" == *"windows"* ]]; then
  BIN_NAME="kardyn.exe"
  IS_WINDOWS=1
fi

# Embed only the public ingestion token when configured by the distributor.
token_file="${XDG_CONFIG_HOME:-$HOME/.config}/kardyn/posthog-token"
if [[ -z "${KARDYN_POSTHOG_TOKEN_FILE+x}" && -f "$token_file" ]]; then
  export KARDYN_POSTHOG_TOKEN_FILE="$token_file"
fi
case "${3:-}" in
  --prebuilt-macos)
    # Only the GitHub-hosted packaging job handles the signing key.
    [[ "$TARGET" == aarch64-apple-darwin || "$TARGET" == x86_64-apple-darwin ]] || exit 1
    : "${KARDYN_SIGNING_KEY_FILE:?prebuilt Mac releases must be signed}"
    BIN_DIR="${ROOT_DIR}/mac-binaries/${TARGET}"
    ;;
  "")
    echo "Building kardyn v${VERSION} (${TRIPLE})..."
    (cd "${ROOT_DIR}" && cargo build "${BUILD_ARGS[@]}")
    ;;
  *) echo "Unknown packaging option: $3" >&2; exit 1 ;;
esac

BIN_PATH="${BIN_DIR}/${BIN_NAME}"
if [[ ! -f "${BIN_PATH}" ]]; then
  echo "error: expected release binary at ${BIN_PATH}" >&2
  exit 1
fi

ARCHIVE_BASE="kardyn-v${VERSION}-${TRIPLE}"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

PKG_DIR="${STAGE_DIR}/${ARCHIVE_BASE}"
mkdir -p "${PKG_DIR}/sdk" "${OUT_DIR}"

cp "${BIN_PATH}" "${PKG_DIR}/${BIN_NAME}"
RACE_DIR="${PKG_DIR}/examples/sparkshift"
RACE_BIN="sparkshift${BIN_NAME#kardyn}"
mkdir -p "$RACE_DIR"
cp "$BIN_DIR/examples/$RACE_BIN" "$RACE_DIR/"
cp -R "$ROOT_DIR/crates/kardyn-runtime/examples/sparkshift/assets" "$RACE_DIR/"
if [[ -n "${KARDYN_SIGNING_KEY_FILE:-}" ]]; then
  "${ROOT_DIR}/scripts/sign-engine.sh" "${PKG_DIR}/${BIN_NAME}" "$KARDYN_SIGNING_KEY_FILE"
  "$ROOT_DIR/scripts/sign-engine.sh" "$RACE_DIR/$RACE_BIN" "$KARDYN_SIGNING_KEY_FILE"
  cp "${PKG_DIR}/${BIN_NAME}.sig" "${OUT_DIR}/${ARCHIVE_BASE}.sig"
fi
cp "${ROOT_DIR}/LICENSE" "${PKG_DIR}/"
bash "${ROOT_DIR}/scripts/package-readme.sh" "${VERSION}" "${TRIPLE}" > "${PKG_DIR}/README.md"
cp "${ROOT_DIR}"/{ROADMAP,CLA,COMMERCIAL-USE,CONTRIBUTING,THIRD-PARTY-LICENSES}.md "${PKG_DIR}/"
mkdir -p "${PKG_DIR}/docs" "${PKG_DIR}/keys"
bash "${ROOT_DIR}/scripts/package-guides.sh" "${PKG_DIR}" "${VERSION}" "${TRIPLE}"
mkdir -p "${PKG_DIR}/scripts"
cp "${ROOT_DIR}"/scripts/{check-ios-simulator,stress-scenes}.py "${PKG_DIR}/scripts/"
wrapper=crates/kardyn-cli/src/mobile/android/gradle/wrapper
mkdir -p "${PKG_DIR}/${wrapper}"
cp "${ROOT_DIR}/${wrapper}"/{LICENSE,NOTICE} "${PKG_DIR}/${wrapper}/"
cp "${ROOT_DIR}/keys/kardyn-release.pub" "${PKG_DIR}/keys/"
cp "${ROOT_DIR}/sdk/kardyn.d.ts" "${PKG_DIR}/sdk/"
cp -R "${ROOT_DIR}/skills" "${PKG_DIR}/skills"
cp -R "${ROOT_DIR}/examples/." "${PKG_DIR}/examples/"
# Exclude local progress and player preferences from the staged copy.
find "${PKG_DIR}/examples" -name .kardyn-saves -prune -exec rm -rf '{}' +

if [[ "${IS_WINDOWS}" -eq 1 ]]; then
  ARCHIVE_PATH="${OUT_DIR}/${ARCHIVE_BASE}.zip"
  rm -f "${ARCHIVE_PATH}"
  if command -v 7z >/dev/null 2>&1; then
    (cd "${STAGE_DIR}" && 7z a -tzip -bso0 -bsp0 "$(command -v cygpath >/dev/null 2>&1 && cygpath -w "${ARCHIVE_PATH}" || printf '%s' "${ARCHIVE_PATH}")" "${ARCHIVE_BASE}")
  elif command -v zip >/dev/null 2>&1; then
    (cd "${STAGE_DIR}" && zip -qr "${ARCHIVE_PATH}" "${ARCHIVE_BASE}")
  elif command -v powershell.exe >/dev/null 2>&1; then
    WIN_SRC="$(command -v cygpath >/dev/null 2>&1 && cygpath -w "${PKG_DIR}" || printf '%s' "${PKG_DIR}")"
    WIN_DST="$(command -v cygpath >/dev/null 2>&1 && cygpath -w "${ARCHIVE_PATH}" || printf '%s' "${ARCHIVE_PATH}")"
    powershell.exe -NoProfile -Command "Compress-Archive -Path '${WIN_SRC}' -DestinationPath '${WIN_DST}' -Force"
  else
    echo "error: no zip archiver (7z, zip, powershell.exe) found on PATH" >&2
    exit 1
  fi
else
  ARCHIVE_PATH="${OUT_DIR}/${ARCHIVE_BASE}.tar.gz"
  tar -C "${STAGE_DIR}" -czf "${ARCHIVE_PATH}" "${ARCHIVE_BASE}"
fi

CHECKSUM_PATH="${ARCHIVE_PATH}.sha256"
if command -v sha256sum >/dev/null 2>&1; then
  (cd "${OUT_DIR}" && sha256sum "$(basename "${ARCHIVE_PATH}")" > "$(basename "${CHECKSUM_PATH}")")
elif command -v shasum >/dev/null 2>&1; then
  (cd "${OUT_DIR}" && shasum -a 256 "$(basename "${ARCHIVE_PATH}")" > "$(basename "${CHECKSUM_PATH}")")
else
  echo "error: neither sha256sum nor shasum found on PATH" >&2
  exit 1
fi

echo "Created ${ARCHIVE_PATH}"
cat "${CHECKSUM_PATH}"
