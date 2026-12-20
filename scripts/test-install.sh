#!/bin/sh
# Exercise the real installer against a local archive without using the network.
set -eu
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
export PATH="$root:$PATH" KARDYN_VERSION=v0.0.0 KARDYN_INSTALL_DIR="$root/bin"
mkdir "$KARDYN_INSTALL_DIR"
echo original > "$KARDYN_INSTALL_DIR/kardyn"
cat > "$root/curl" <<'MOCK'
#!/bin/sh
set -eu
case "$2" in
  *.sha256)
    case "$scenario" in
      missing) exit 22 ;;
      incorrect) echo wrong > "$4" ;;
      valid) shasum -a 256 "${4%.sha256}" > "$4" ;;
    esac ;;
  *)
    project=$(basename "$2" .tar.gz)
    dir=$(dirname "$4")
    mkdir "$dir/$project"
    printf '#!/bin/sh\necho fixture\n' > "$dir/$project/kardyn"
    tar -czf "$4" -C "$dir" "$project" ;;
esac
MOCK
chmod +x "$root/curl"
for scenario in missing incorrect; do
  if scenario="$scenario" sh install.sh; then
    echo "unexpected success with $scenario checksum" >&2
    exit 1
  fi
  test "$(cat "$KARDYN_INSTALL_DIR/kardyn")" = original
done
scenario=valid sh install.sh
test "$("$KARDYN_INSTALL_DIR/kardyn" --version)" = fixture
