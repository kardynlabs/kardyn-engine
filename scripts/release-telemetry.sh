#!/usr/bin/env bash
# Source in the native build step. Only the public ingestion token belongs in a CLI.
configure_release_telemetry() {
  export KARDYN_TELEMETRY=0
  if [[ "${GITHUB_REPOSITORY:-}" != kardynlabs/kardyn-engine || "${GITHUB_REF_TYPE:-}" != tag ]]; then
    unset KARDYN_POSTHOG_PROJECT_TOKEN
    return 0
  fi
  if [[ ! "${KARDYN_POSTHOG_PROJECT_TOKEN:-}" =~ ^phc_[A-Za-z0-9_]+$ ]]; then
    echo "::error::Set KARDYN_POSTHOG_PROJECT_TOKEN to a public PostHog project token." >&2
    return 1
  fi
  local path
  path=$(mktemp "${RUNNER_TEMP:?}/kardyn-posthog.XXXXXXXX") || return 1
  KARDYN_POSTHOG_TOKEN_FILE="$path"
  trap 'rm -f -- "$KARDYN_POSTHOG_TOKEN_FILE"' EXIT
  printf '%s' "$KARDYN_POSTHOG_PROJECT_TOKEN" > "$path"
  unset KARDYN_POSTHOG_PROJECT_TOKEN
  if [[ "${RUNNER_OS:-}" == Windows ]]; then
    KARDYN_POSTHOG_TOKEN_FILE=$(cygpath -m "$path")
  fi
  export KARDYN_POSTHOG_TOKEN_FILE
}

verify_release_telemetry() {
  if [[ "${GITHUB_REPOSITORY:-}" == kardynlabs/kardyn-engine && "${GITHUB_REF_TYPE:-}" == tag ]]; then
    # Check the actual CLI, including cross-compiled binaries we can't execute here.
    if ! LC_ALL=C grep -aFq -f "$KARDYN_POSTHOG_TOKEN_FILE" "$1"; then
      echo "::error::Missing expected PostHog project token in release CLI." >&2
      return 1
    fi
  fi
}
