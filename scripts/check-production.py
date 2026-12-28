#!/usr/bin/env python3
"""Exercise exported games and continuous scene lifecycles in separate processes."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import importlib.util
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
spec = importlib.util.spec_from_file_location("upgrade_check", HERE / "check-upgrade.py")
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
TICKS = 5_184_000
WARMUP = 140_000
PERIOD = 500
ROUNDS = 10


def validate_trace(stdout, ticks):
    rows = [json.loads(line) for line in stdout.splitlines()]
    expected = [*range(0, ticks, 60), ticks]
    gate.require([row["elapsed_ticks"] for row in rows] == expected,
                 "Missing, repeated or out-of-order replay checkpoints")
    gate.require(all(isinstance(row["snapshot"], dict) and row["snapshot"]
                     for row in rows), "Missing replay state")
    return hashlib.sha256(json.dumps(rows, sort_keys=True).encode()).hexdigest()


def play(cli, root, env, name, replay, ticks, terminal, check):
    project = root / name
    gate.run(cli, "init", project, "--template", name, cwd=root, env=env)
    gate.run(cli, "upgrade", project, "--apply", cwd=root, env=env)
    gate.run(cli, "upgrade", project, "--check", cwd=root, env=env)
    sources = gate.snapshot_tree(project)
    gate.run(cli, "doctor", project, "--json", cwd=root, env=env)
    check(cli, project, env)
    log = root / (name + ".json")
    shutil.copyfile(project / replay, log)
    output = root / "game"
    gate.run(cli, "export", "--native", "scene.toml", "--name", "testgame",
             "--out", output, cwd=project, env=env)
    moved = root / ("Game " + name)
    output.rename(moved)
    binary = moved / ("testgame.exe" if os.name == "nt" else "testgame")
    files = gate.snapshot_tree(moved)
    reference = None
    for index in range(ROUNDS):
        trace = gate.run(cli, "inspect", "scene.toml", "--replay", log,
                         "--ticks", ticks, "--every", 60, "--compact", cwd=project, env=env)
        digest = validate_trace(trace, ticks)
        if reference is None:
            reference = digest
        gate.require(digest == reference, f"{name} replay diverged on round {index + 1}")
        offline = root / "Offline"
        project.rename(offline)
        try:
            result = gate.run(binary, "--headless", "--replay", log, "--ticks", ticks,
                              cwd=root, env=env)
            gate.require(any(f"scene={terminal}" in line.split() and f"ticks={ticks}" in line.split()
                             for line in result.splitlines()), f"{name} incomplete run: {result}")
            gate.require(not project.exists(), "Game recreated its original project")
        finally:
            offline.rename(project)
        gate.require_unchanged(moved, files, name)
        gate.require_unchanged(project, sources, name)
    return dict(project=name, replay=replay, ticks=ticks, rounds=ROUNDS, final_scene=terminal,
                trace_sha256=reference, binary_sha256=gate.file_digest(binary))


def validate_soak(data, mode):
    report = data["soak_report"]
    gate.require(data["passed"] and report["passed"], f"{mode} soak failed")
    gate.require(report["engine_version"] == VERSION and not report["host"]["debug_assertions"],
                 "Use a release scene_soak binary from the same engine version")
    result, = report["modes"]
    gate.require(result["mode"] == mode and result["passed"] and result["ticks"] == TICKS
                 and result["warmup_ticks"] == WARMUP
                 and result["lifecycle"]["transitions"] == TICKS // PERIOD,
                 f"{mode} soak coverage incomplete")
    samples = result["samples"]
    expected = [*range(WARMUP, TICKS, 10_000), TICKS]
    gate.require([sample["tick"] for sample in samples] == expected, "Incomplete sampling window")
    if sys.platform == "linux":
        gate.require(result["memory"]["process_rss"] is not None, "Missing Linux RSS measurements")


def soak(binary, mode, output):
    path = output / f"soak-{mode}.json"
    command = [sys.executable, str(HERE / "perf-gate.py"), "soak", "--soak-bin", str(binary),
               "--mode", mode, "--ticks", str(TICKS), "--warmup-ticks", str(WARMUP),
               "--sample-interval", "10000", "--scene-period", str(PERIOD),
               "--max-rust-heap-growth-kib", "256", "--max-throughput-drop-pct", "25",
               "--timeout", "3600", "--json-out", str(path),
               "--markdown-out", str(path.with_suffix(".md")), "--quiet"]
    if sys.platform == "linux":
        command += ["--max-rss-growth-kib", "16384"]
    subprocess.run(command, check=True, cwd=ROOT, stdout=subprocess.DEVNULL)
    validate_soak(json.loads(path.read_bytes()), mode)
    return gate.file_digest(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--soak-bin", type=Path)
    mode.add_argument("--games-only", action="store_true",
                      help="Check relocated games without producing a full stress report")
    parser.add_argument("--out", required=True, type=Path, help="New directory for test evidence")
    args = parser.parse_args()
    cli = args.cli.resolve(strict=True)
    binary = None if args.games_only else args.soak_bin.resolve(strict=True)
    output = args.out.resolve()
    output.mkdir(parents=True, exist_ok=False)
    start = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="Kardyn trials ") as area:
        root = Path(area)
        env = gate.isolated_env(root)
        gate.require(gate.run(cli, "--version", cwd=root, env=env).strip() == "kardyn " + VERSION,
                     "CLI version differs from this source tree")
        projects = [
            play(cli, root, env, "signal-drift", "replay.json", 420, "signal-drift-summary",
                 gate.check_signal_drift),
            play(cli, root, env, "third-person-3d", "ability-drill.json", 390, "third-person-3d",
                 gate.check_beacon),
        ]
    evidence = dict(schema_version=1, engine_version=VERSION, os=platform.system(),
                    arch=platform.machine(), cli_sha256=gate.file_digest(cli), projects=projects)
    (output / "games.json").write_text(json.dumps(evidence, indent=2) + "\n")
    if binary is None:
        print(f"PASS relocated games for Kardyn {VERSION}. Stress tests skipped.")
        return
    evidence["soak_binary_sha256"] = gate.file_digest(binary)
    evidence["soak_sha256"] = {mode: soak(binary, mode, output) for mode in ("2d", "3d")}
    evidence["elapsed_seconds"] = round(time.monotonic() - start, 2)
    (output / "complete.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(f"PASS automated checks for Kardyn {VERSION}. External playtesting is separate.")


if __name__ == "__main__":
    main()
