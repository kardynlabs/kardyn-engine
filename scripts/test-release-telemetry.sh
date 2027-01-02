#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export RUNNER_TEMP="$tmp" GITHUB_REPOSITORY=kardynlabs/kardyn-engine GITHUB_REF_TYPE=tag
unset KARDYN_POSTHOG_TOKEN_FILE
source scripts/release-telemetry.sh
for invalid in '' phx_not_a_project phs_not_a_project phc_ 'phc_invalid input'; do
  if (KARDYN_POSTHOG_PROJECT_TOKEN="$invalid"; configure_release_telemetry) 2>/dev/null; then
    echo "Expected invalid configuration to fail" >&2
    exit 1
  fi
done
(
  GITHUB_REF_TYPE=branch
  configure_release_telemetry
  test -z "${KARDYN_POSTHOG_TOKEN_FILE:-}"
)
(
  GITHUB_REPOSITORY=example/fork
  configure_release_telemetry
  test -z "${KARDYN_POSTHOG_TOKEN_FILE:-}"
)
(
  export KARDYN_POSTHOG_PROJECT_TOKEN=phc_test_fixture
  configure_release_telemetry
  test "$KARDYN_TELEMETRY" = 0
  test -z "${KARDYN_POSTHOG_PROJECT_TOKEN:-}"
  test -s "$KARDYN_POSTHOG_TOKEN_FILE"
  printf '\377\0\n\0phc_test_fixture\0\376' >"$tmp/cli"
  verify_release_telemetry "$tmp/cli"
  printf '\0phc_other_fixture\0' >"$tmp/cli"
  if verify_release_telemetry "$tmp/cli" 2>/dev/null; then
    echo "Expected mismatched CLI to fail" >&2
    exit 1
  fi

  if [[ "${RUNNER_OS:-}" != Windows ]]; then
    cd "$tmp"
    mkdir -p build/fixture/out
    cat > kardyn <<'CLI'
#!/bin/sh
# phc_test_fixture
test "$1 $2" = 'telemetry status' && test "$KARDYN_TELEMETRY" = 0 && test "$DO_NOT_TRACK" = 1 || exit 1
echo '{"configured":true,"enabled":false,"pending":0}'
CLI
    chmod +x kardyn
    printf '%s/kardyn: %s/build/fixture/out/project-token\n' "$PWD" "$PWD" > kardyn.d
    cp "$KARDYN_POSTHOG_TOKEN_FILE" build/fixture/out/project-token
    verify_release_telemetry ./kardyn arm64
    for bad in '' $'phc_test_fixture\n' 'phc_' 'phc_invalid input' 'phc_wrong'; do
      printf '%s' "$bad" > build/fixture/out/project-token
      if verify_release_telemetry ./kardyn arm64 2>/dev/null; then
        echo "Expected wrong compiler input to fail" >&2
        exit 1
      fi
    done
    cp "$KARDYN_POSTHOG_TOKEN_FILE" build/fixture/out/project-token
    cp kardyn original
    sed '/^# phc_/d' original > kardyn
    if [[ "$(uname -s)" == Linux ]]; then
      verify_release_telemetry ./kardyn x86_64
    fi
    sed 's/true/false/' original > kardyn
    if verify_release_telemetry ./kardyn arm64 2>/dev/null; then
      echo "Expected unconfigured Mac CLI to fail" >&2
      exit 1
    fi
    mv original kardyn
    printf '%s/other: %s/build/fixture/out/project-token\n' "$PWD" "$PWD" > kardyn.d
    if verify_release_telemetry ./kardyn arm64 2>/dev/null; then
      echo "Expected unrelated dependency file to fail" >&2
      exit 1
    fi
  fi
)
test -z "$(find "$tmp" -name 'kardyn-posthog.*' -print -quit)"
echo "Release telemetry checks passed"
