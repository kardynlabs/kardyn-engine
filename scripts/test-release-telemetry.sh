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
  printf '\0phc_test_fixture\0' >"$tmp/cli"
  verify_release_telemetry "$tmp/cli"
  printf '\0phc_other_fixture\0' >"$tmp/cli"
  if verify_release_telemetry "$tmp/cli" 2>/dev/null; then
    echo "Expected mismatched CLI to fail" >&2
    exit 1
  fi
)
test -z "$(find "$tmp" -name 'kardyn-posthog.*' -print -quit)"
echo "Release telemetry checks passed"
