#!/usr/bin/env bash
set -euo pipefail

# Build and archive a self-contained Kardyn CLI release tarball + SHA-256 checksum.
# Usage: ./scripts/package-release.sh [out_dir] [target_triple]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-${ROOT_DIR}/dist}"
TARGET="${2:-}"

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "${ROOT_DIR}/Cargo.toml" | head -n 1)"
if [[ -z "${VERSION}" ]]; then
  echo "error: could not determine workspace version from Cargo.toml" >&2
  exit 1
fi

if [[ -n "${TARGET}" ]]; then
  TRIPLE="${TARGET}"
  BUILD_ARGS=(--release --locked --bin kardyn --target "${TARGET}")
  BIN_DIR="${ROOT_DIR}/target/${TARGET}/release"
else
  TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
  BUILD_ARGS=(--release --locked --bin kardyn)
  BIN_DIR="${ROOT_DIR}/target/release"
fi

BIN_NAME="kardyn"
if [[ "${TRIPLE}" == *"windows"* ]]; then
  BIN_NAME="kardyn.exe"
fi

# Embed only the public ingestion token when configured by the distributor.
token_file="${XDG_CONFIG_HOME:-$HOME/.config}/kardyn/posthog-token"
if [[ -z "${KARDYN_POSTHOG_TOKEN_FILE+x}" && -f "$token_file" ]]; then
  export KARDYN_POSTHOG_TOKEN_FILE="$token_file"
fi
echo "Building kardyn v${VERSION} (${TRIPLE})..."
(cd "${ROOT_DIR}" && cargo build "${BUILD_ARGS[@]}")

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
if [[ -n "${KARDYN_SIGNING_KEY_FILE:-}" ]]; then
  "${ROOT_DIR}/scripts/sign-engine.sh" "${PKG_DIR}/${BIN_NAME}" "$KARDYN_SIGNING_KEY_FILE"
fi
cp "${ROOT_DIR}/LICENSE" "${PKG_DIR}/"
cp "${ROOT_DIR}"/{README,CLA,COMMERCIAL-USE,CONTRIBUTING}.md "${PKG_DIR}/"
mkdir -p "${PKG_DIR}/docs"
cp "${ROOT_DIR}"/docs/{architecture,fingerprints-and-telemetry}.md "${PKG_DIR}/docs/"
cp "${ROOT_DIR}/sdk/kardyn.d.ts" "${PKG_DIR}/sdk/"
cp -R "${ROOT_DIR}/examples" "${PKG_DIR}/examples"

ARCHIVE_PATH="${OUT_DIR}/${ARCHIVE_BASE}.tar.gz"
tar -C "${STAGE_DIR}" -czf "${ARCHIVE_PATH}" "${ARCHIVE_BASE}"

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
