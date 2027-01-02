#!/usr/bin/env bash
# Source in the native build step. Only the public ingestion token belongs in a CLI.
configure_release_telemetry() {
  export KARDYN_TELEMETRY=0
  if [[ "${GITHUB_REPOSITORY:-}" != kardynlabs/kardyn-engine || "${GITHUB_REF_TYPE:-}" != tag ]]; then
    unset KARDYN_POSTHOG_PROJECT_TOKEN
    return 0
  fi
  prepare_release_token
}

prepare_release_token() {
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
    if [[ "${2:-}" == arm64 || "${2:-}" == x86_64 ]]; then
      verify_mac_release_token "$1" "$2"
    elif ! LC_ALL=C grep -aFq -f "$KARDYN_POSTHOG_TOKEN_FILE" "$1"; then
      echo "::error::Missing expected PostHog project token in release CLI." >&2
      return 1
    fi
  fi
}

# Intel can embed a string as several immediate loads. Compare the exact
# include_str! input recorded for this executable, then check it offline.
verify_mac_release_token() {
  python3 - "${KARDYN_POSTHOG_TOKEN_FILE:?}" "$1" "$2" "${3:-}" <<'PYTHON'
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

expected = Path(sys.argv[1]).read_bytes()
binary = Path(sys.argv[2]).resolve(strict=True)
arch = sys.argv[3]
if not re.fullmatch(rb"phc_[A-Za-z0-9_]+", expected) or arch not in ("arm64", "x86_64"):
    sys.exit("Invalid Mac release configuration")
target, deps = binary.with_suffix(".d").read_text().split(": ", 1)
inputs = [Path(p).resolve() for p in shlex.split(deps) if p.endswith("/out/project-token")]
if (Path(target).resolve() != binary or len(inputs) != 1
        or not inputs[0].is_relative_to(binary.parent / "build")
        or inputs[0].read_bytes() != expected):
    sys.exit("Release CLI has the wrong project token dependency")
if arch == "arm64" and expected not in binary.read_bytes():
    sys.exit("Missing project token in Apple Silicon CLI")
if (arch == "x86_64" and sys.platform == "darwin"
        and subprocess.run(["/usr/bin/arch", "-x86_64", "/usr/bin/true"]).returncode):
    if sys.argv[4] != "stage-only":
        sys.exit("Rosetta is required to verify the Intel CLI before publishing")
    print("Intel compiler input verified. Check the packaged CLI on a Rosetta host before publishing.")
    sys.exit(0)
with tempfile.TemporaryDirectory() as home:
    env = dict(os.environ, HOME=home, XDG_CONFIG_HOME=home, KARDYN_TELEMETRY="0", DO_NOT_TRACK="1")
    result = subprocess.check_output([binary, "telemetry", "status"], env=env, timeout=30)
    status = json.loads(result)
    if status.get("configured") is not True or status.get("enabled") is not False or status.get("pending") != 0:
        sys.exit("Unexpected offline telemetry status in release CLI")
PYTHON
}
