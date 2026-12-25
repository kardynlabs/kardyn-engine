#!/bin/sh
set -eu

REPO="kardynlabs/kardyn-engine"
DEFAULT_VERSION="v0.21.0"
VERSION="${KARDYN_VERSION:-$DEFAULT_VERSION}"
INSTALL_DIR="${KARDYN_INSTALL_DIR:-$HOME/.local/bin}"

say() {
  printf '%s\n' "$*"
}

err() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || err "required command not found: $1"
}

fetch() {
  url="$1"
  out="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$out"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$out" "$url"
  else
    err "curl or wget is required to download Kardyn"
  fi
}

need_cmd tar
need_cmd mktemp

OS_RAW="$(uname -s)"
ARCH_RAW="$(uname -m)"

case "$OS_RAW" in
  Linux)
    OS="unknown-linux-gnu"
    ;;
  Darwin)
    OS="apple-darwin"
    ;;
  *)
    err "unsupported OS '$OS_RAW'. Build from source with: cargo install --git https://github.com/$REPO kardyn-cli"
    ;;
esac

case "$ARCH_RAW" in
  x86_64|amd64)
    ARCH="x86_64"
    ;;
  aarch64|arm64)
    ARCH="aarch64"
    ;;
  *)
    err "unsupported architecture '$ARCH_RAW'. Build from source with: cargo install --git https://github.com/$REPO kardyn-cli"
    ;;
esac

TRIPLE="${ARCH}-${OS}"

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

if [ "$VERSION" = "latest" ]; then
  REL_JSON="$TMP_DIR/release.json"
  fetch "https://api.github.com/repos/$REPO/releases?per_page=1" "$REL_JSON" \
    || err "failed to resolve latest release tag from GitHub"
  VERSION="$(sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$REL_JSON" | head -n 1)"
  [ -n "$VERSION" ] || err "could not determine latest release tag"
fi

ARCHIVE_BASE="kardyn-${VERSION}-${TRIPLE}"
ARCHIVE_NAME="${ARCHIVE_BASE}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
ARCHIVE_URL="${BASE_URL}/${ARCHIVE_NAME}"
SHA_URL="${ARCHIVE_URL}.sha256"

say "Installing Kardyn ${VERSION} (${TRIPLE})..."

ARCHIVE_PATH="${TMP_DIR}/${ARCHIVE_NAME}"
SHA_PATH="${TMP_DIR}/${ARCHIVE_NAME}.sha256"

if ! fetch "$ARCHIVE_URL" "$ARCHIVE_PATH"; then
  err "no prebuilt binary found for ${TRIPLE} in release ${VERSION} (${ARCHIVE_URL}).
Install from source instead:
  cargo install --git https://github.com/${REPO} kardyn-cli"
fi

fetch "$SHA_URL" "$SHA_PATH" || err "failed to download SHA-256 checksum for ${ARCHIVE_NAME}"
EXPECTED_SHA="$(awk 'NR == 1 {print $1}' "$SHA_PATH")"
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_SHA="$(sha256sum "$ARCHIVE_PATH")" || err "failed to hash ${ARCHIVE_NAME}"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_SHA="$(shasum -a 256 "$ARCHIVE_PATH")" || err "failed to hash ${ARCHIVE_NAME}"
else
  err "sha256sum or shasum is required to verify ${ARCHIVE_NAME}"
fi
[ -n "$EXPECTED_SHA" ] && [ "$EXPECTED_SHA" = "${ACTUAL_SHA%% *}" ] || err "SHA-256 checksum mismatch for ${ARCHIVE_NAME}"
say "Verified SHA-256 checksum."

tar -xzf "$ARCHIVE_PATH" -C "$TMP_DIR"
BIN_SRC="${TMP_DIR}/${ARCHIVE_BASE}/kardyn"
[ -f "$BIN_SRC" ] || err "archive did not contain expected binary ${ARCHIVE_BASE}/kardyn"

mkdir -p "$INSTALL_DIR"
cp "$BIN_SRC" "${INSTALL_DIR}/kardyn.tmp"
chmod 755 "${INSTALL_DIR}/kardyn.tmp"
mv -f "${INSTALL_DIR}/kardyn.tmp" "${INSTALL_DIR}/kardyn"

say "Installed $("${INSTALL_DIR}/kardyn" --version) to ${INSTALL_DIR}/kardyn"

case ":${PATH}:" in
  *":${INSTALL_DIR}:"*)
    ;;
  *)
    say ""
    say "Add ${INSTALL_DIR} to your PATH to run 'kardyn' from anywhere:"
    say "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac

say ""
say "Get started:"
say "  kardyn init my-game --mode 3d"
say "  kardyn test --headless my-game/scene.toml"
say "  kardyn run my-game/scene.toml --window"
