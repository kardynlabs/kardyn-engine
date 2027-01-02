#!/bin/sh
# Exercise the real installer against a local archive without using the network.
set -eu
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
export PATH="$root:$PATH" KARDYN_VERSION=v0.0.0 KARDYN_INSTALL_DIR="$root/bin"
export expected_tag=v0.0.0
mkdir "$KARDYN_INSTALL_DIR"
echo original > "$KARDYN_INSTALL_DIR/kardyn"
cat > "$root/curl" <<'MOCK'
#!/bin/sh
set -eu
case "$2" in
  */releases/latest) test "$KARDYN_VERSION" = latest; echo '{"tag_name":"v0.0.0"}' > "$4" ;;
  */releases/download/"$expected_tag"/kardyn-"$expected_tag"-*.tar.gz.sha256)
    case "$scenario" in
      missing) exit 22 ;;
      incorrect) echo wrong > "$4" ;;
      valid) shasum -a 256 "${4%.sha256}" > "$4" ;;
    esac ;;
  */releases/download/"$expected_tag"/kardyn-"$expected_tag"-*.tar.gz)
    project=$(basename "$2" .tar.gz)
    dir=$(dirname "$4")
    mkdir "$dir/$project"
    printf '#!/bin/sh\necho fixture-%s\n' "$expected_tag" > "$dir/$project/kardyn"
    tar -czf "$4" -C "$dir" "$project" ;;
  *) echo "unexpected URL $2" >&2; exit 1 ;;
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
# Unset overrides to exercise the stable default during preview development.
expected_tag=v0.29.0
(unset KARDYN_VERSION; scenario=valid sh install.sh)
test "$("$KARDYN_INSTALL_DIR/kardyn" --version)" = "fixture-$expected_tag"
for expected_tag in v0.0.0 v1.0.0-beta v1.0.0-rc v1.0.0-rc.2 v1.0.0; do
  KARDYN_VERSION="$expected_tag" scenario=valid sh install.sh
  test "$("$KARDYN_INSTALL_DIR/kardyn" --version)" = "fixture-$expected_tag"
done
expected_tag=v0.0.0
KARDYN_VERSION=latest scenario=valid sh install.sh
test "$("$KARDYN_INSTALL_DIR/kardyn" --version)" = fixture-v0.0.0
