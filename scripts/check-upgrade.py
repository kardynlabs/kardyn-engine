#!/usr/bin/env python3
"""Check that a candidate Kardyn CLI still runs projects made by a published CLI."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
import uuid


SAVE_SCENE = b"""[scene]
mode = "2d"
name = "upgrade-checkpoint"

[[entities]]
name = "marker"

[[scripts]]
path = "start.ts"
"""

SAVE_SCRIPT = b"""export function onInit(w) {
  if (w.loadSlot("progress")) {
    w.log(`upgrade-check resume checkpoint=${w.state.get("checkpoint")} fireKey=${w.settings.get("fireKey")}`);
    return;
  }
  w.state.set("checkpoint", 42);
  const saved = w.saveSlot("progress");
  const preference = w.settings.set("fireKey", "KeyJ");
  w.log(`upgrade-check fresh saved=${saved} preference=${preference}`);
}

// Resuming takes one tick. Play a second tick to advance the save.
let steps = 0;
export function onFixedUpdate(w) {
  if (++steps !== 2) return;
  w.state.set("checkpoint", 43);
  const saved = w.saveSlot("progress");
  const preference = w.settings.set("fireKey", "KeyK");
  w.log(`upgrade-check advanced saved=${saved} preference=${preference}`);
}
"""

FAILED_INIT_SCRIPT = b"""export function onInit(w) {
  // Export preflight has no player data. The packaged game must load the new save.
  if (!w.loadSlot("progress")) return;
  if (w.state.get("checkpoint") !== 43 ||
      w.settings.get("fireKey") !== "KeyK") throw new Error("wrong checkpoint");
  w.state.set("checkpoint", 99);
  if (!w.saveSlot("progress") || !w.settings.set("fireKey", "KeyX"))
    throw new Error("could not stage both writes");
  throw new Error("upgrade-check intentional initialization failure");
}
"""


class GateFailure(RuntimeError):
    pass


def require(condition, message):
    if not condition:
        raise GateFailure(message)


def run(executable, *args, cwd, env, failure=()):
    command = [str(executable), *map(str, args)]
    result = subprocess.run(
        command, cwd=cwd, env=env, capture_output=True, encoding="utf-8",
        errors="replace", timeout=180,
    )
    if failure:
        ok = result.returncode > 0 and all(text in result.stderr for text in failure)
        expected = f"failure with {', '.join(failure)}"
    else:
        ok = result.returncode == 0
        expected = "success"
    require(
        ok,
        f"{command!r} in {cwd}\nExpected {expected}, got exit {result.returncode}"
        f"\nstdout:\n{result.stdout}\nstderr:\n{result.stderr}",
    )
    return result.stdout


def temporary_env(path):
    path.mkdir()
    return dict.fromkeys(("TMPDIR", "TMP", "TEMP"), str(path))


def isolated_env(root):
    home = root / "home"
    home.mkdir()
    return {
        **os.environ,
        **temporary_env(root / "temp"),
        "HOME": str(home),
        "USERPROFILE": str(home),
        "APPDATA": str(home / "config"),
        "LOCALAPPDATA": str(home / "data"),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "data"),
        "XDG_STATE_HOME": str(home / "state"),
        "XDG_CACHE_HOME": str(home / "cache"),
        "KARDYN_GAME_DATA_HOME": str(root / "player-data"),
        "KARDYN_TELEMETRY": "0",
        "DO_NOT_TRACK": "1",
    }


def file_digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def snapshot_tree(root):
    require(root.is_dir() and not root.is_symlink(), f"Expected a real directory at {root}")
    entries = {}
    for path in root.rglob("*"):
        relative = path.relative_to(root).as_posix()
        require(not path.is_symlink() and (path.is_dir() or path.is_file()),
                f"Unexpected file type at {path}")
        entries[relative] = None if path.is_dir() else file_digest(path)
    return entries


def require_unchanged(root, before, context):
    after = snapshot_tree(root)
    changed = sorted(path for path in before.keys() | after.keys()
                     if path not in before or path not in after or before[path] != after[path])
    require(not changed, f"{context} changed {root}: {', '.join(changed)}")


def require_game_log(output, expected, context):
    require(f"[script] upgrade-check {expected}" in map(str.strip, output.splitlines()),
            f"{context} expected {expected!r}\n{output}")


def check_native_rebuild(baseline, candidate, root, env):
    source = root / "checkpoint-project"
    source.mkdir()
    (source / "scene.toml").write_bytes(SAVE_SCENE)
    script = source / "start.ts"
    script.write_bytes(SAVE_SCRIPT)
    output = root / "native"
    executable = output / ("checkpoint.exe" if os.name == "nt" else "checkpoint")
    export = ("export", "--native", "scene.toml", "--out", output, "--name", "checkpoint")

    project_id = str(uuid.UUID(run(baseline, "project-id", ".", cwd=source, env=env).strip()))
    original_source = snapshot_tree(source)
    run(baseline, *export, cwd=source, env=env)
    launch = ("--headless", "--ticks", "1")
    fresh = run(executable, *launch, cwd=root, env=env)
    require_game_log(fresh, "fresh saved=true preference=true", "Published game")
    require_unchanged(source, original_source, "Published build and launch")
    data = Path(env["KARDYN_GAME_DATA_HOME"])
    saves = data / "kardyn" / "games" / project_id / "saves"
    require((saves / "progress.json").is_file(), f"Missing progress slot under {saves}")
    preferences = json.loads((saves / "preferences" / "settings.json").read_bytes())
    require(preferences == {"fireKey": "KeyJ"}, f"Unexpected saved preferences: {preferences!r}")
    original_data = snapshot_tree(data)
    original_output = snapshot_tree(output)
    backup = root / "backup"
    shutil.copytree(output, backup / "native")
    shutil.copytree(data, backup / "player-data")

    script.write_bytes(b'import "./missing-upgrade-module";\n' + SAVE_SCRIPT)
    broken_source = snapshot_tree(source)
    run(candidate, *export, "--force", cwd=source, env=env,
        failure=("start.ts", "missing-upgrade-module", "module not found"))
    require_unchanged(source, broken_source, "Failed rebuild")
    require_unchanged(output, original_output, "Failed rebuild")
    require_unchanged(data, original_data, "Failed rebuild")
    script.write_bytes(SAVE_SCRIPT)

    resume = "resume checkpoint=42 fireKey=KeyJ"
    preserved = run(executable, *launch, cwd=root, env=env)
    require_game_log(preserved, resume, "Preserved game")
    print("PASS failed rebuild rejected a missing module and preserved the playable release export")

    run(candidate, *export, "--force", cwd=source, env=env)
    require(file_digest(executable) != original_output[executable.name],
            "Successful rebuild left the published executable in place")
    rebuilt_env = {**env, **temporary_env(root / "rebuilt-temp")}
    rebuilt = run(executable, *launch, cwd=root, env=rebuilt_env)
    require_game_log(rebuilt, resume, "Candidate game")
    rebuilt_id = run(candidate, "project-id", ".", cwd=source, env=env).strip()
    require(rebuilt_id == project_id, f"Project ID changed from {project_id} to {rebuilt_id}")
    require_unchanged(source, original_source, "Native build and launch")
    require_unchanged(data, original_data, "Native build and launch")
    print(f"PASS native rebuild resumed checkpoint 42 and fireKey=KeyJ with project ID {project_id}")

    advanced = run(executable, "--headless", "--ticks", "2", cwd=root, env=rebuilt_env)
    require_game_log(advanced, resume, "Candidate before saving")
    require_game_log(advanced, "advanced saved=true preference=true", "Candidate save")
    updated_data = snapshot_tree(data)
    for slot in (saves / "progress.json", saves / "preferences" / "settings.json"):
        key = slot.relative_to(data).as_posix()
        require(key in updated_data and updated_data[key] != original_data[key],
                f"Candidate did not update {key}")

    # A replacement game can build successfully but fail during startup.
    broken = root / "broken-init"
    shutil.copytree(source, broken)
    (broken / "start.ts").write_bytes(FAILED_INIT_SCRIPT)
    failed_output = root / "failed-native"
    run(candidate, "export", "--native", "scene.toml", "--out", failed_output,
        "--name", "checkpoint", cwd=broken, env=env)
    run(failed_output / executable.name, *launch, cwd=root, env=env,
        failure=("upgrade-check intentional initialization failure",))
    require_unchanged(data, updated_data, "Failed initialization")
    print("PASS failed startup discarded staged checkpoint and preference writes")

    restart_env = {**env, **temporary_env(root / "restart-temp")}
    restarted = run(executable, *launch, cwd=root, env=restart_env)
    require_game_log(restarted, "resume checkpoint=43 fireKey=KeyK", "Restarted candidate")
    require_unchanged(data, updated_data, "Candidate restart")
    print("PASS candidate saved checkpoint 43 and fireKey=KeyK and resumed both after restart")

    # Restore both halves of the backup into a new location. Never ask an older
    # runtime to interpret the newer game's data or modify the original backup.
    restored = root / "restored"
    shutil.copytree(backup, restored)
    restored_data = restored / "player-data"
    restored_game = restored / "native"
    require_unchanged(restored_game, original_output, "Restored build")
    require_unchanged(restored_data, original_data, "Restored player data")
    rollback_env = {**env, **temporary_env(restored / "temp"),
                    "KARDYN_GAME_DATA_HOME": str(restored_data)}
    rolled_back = run(restored_game / executable.name, *launch, cwd=restored, env=rollback_env)
    require_game_log(rolled_back, resume, "Restored game")
    require_unchanged(restored_data, original_data, "Restored game launch")
    require_unchanged(data, updated_data, "Rollback isolation")
    require_unchanged(source, original_source, "Save and rollback")
    print("PASS restored the original game, checkpoint 42 and fireKey=KeyJ in isolation")


def replay_args(replay, ticks):
    return ("scene.toml", "--replay", replay, "--ticks", ticks)


def compare_checkpoints(baseline, candidate, project, env, replay, ticks):
    """Detect intermediate gameplay drift even if both games end on the same screen."""
    expected = [*range(0, ticks, 60), ticks]

    def checkpoints(cli):
        output = run(cli, "inspect", *replay_args(replay, ticks), "--every", 60,
                     "--compact", cwd=project, env=env)
        rows = [json.loads(line) for line in output.splitlines()]
        require([row["elapsed_ticks"] for row in rows] == expected,
                f"{project.name}/{replay}: incomplete trace from {cli}")
        return [row["snapshot"] for row in rows]

    for tick, before, after in zip(expected, checkpoints(baseline), checkpoints(candidate)):
        # Compare discrete gameplay state. Floating-point rendering and physics
        # fields can differ across compilers, profiles and graphics backends.
        for field in ("scene_name", "tick", "state"):
            require(before[field] == after[field],
                    f"{project.name}/{replay} at elapsed tick {tick}: {field} changed")
    print(f"PASS {project.name}/{replay} matched {len(expected)} gameplay checkpoints")


def inspect_replay(candidate, project, env, replay, ticks, scene, *, test=True):
    args = replay_args(replay, ticks)
    label = f"{project.name}/{replay} at tick {ticks}"
    if test:
        report = run(candidate, "test", "--headless", *args, cwd=project, env=env)
        require(f"PASS {scene} (" in report and f"{ticks} ticks," in report
                and "deterministic=true" in report, f"{label} did not pass determinism\n{report}")
    snapshot = json.loads(run(candidate, "inspect", *args, cwd=project, env=env))
    require(snapshot["scene_name"] == scene,
            f"{label} expected scene {scene}, got {snapshot['scene_name']}")
    return snapshot


def require_state(snapshot, label, **expected):
    for key, value in expected.items():
        raw = snapshot["state"].get(key)
        actual = json.loads(raw) if raw is not None else None
        require(type(actual) is type(value) and actual == value,
                f"{label} expected {key}={value!r}, got {actual!r}")


def hud_texts(snapshot):
    return [item["text"] for item in snapshot["hud"] if isinstance(item.get("text"), str)]


def check_signal_drift(candidate, project, env):
    inspect_replay(candidate, project, env, "replay.json", 120, "signal-drift-arena", test=False)
    summary = inspect_replay(candidate, project, env, "replay.json", 420, "signal-drift-summary")
    require_state(summary, "Signal Drift summary", last_score=878, last_hits=0, save_failed=False)
    hud = hud_texts(summary)
    require({"SIGNAL LOCKED", "Score: 878"}.issubset(hud), f"Signal Drift summary HUD: {hud!r}")
    print("PASS Signal Drift reached the arena and finished on SIGNAL LOCKED with score 878")


def check_beacon(candidate, project, env):
    scene = "third-person-3d"
    movement = inspect_replay(candidate, project, env, "replay.json", 240, scene)
    courier_z = next((entity["position"][2] for entity in movement["entities"]
                      if entity["name"] == "courier"), None)
    require(courier_z is not None and courier_z < 0,
            f"Beacon 03 courier failed to cross the yard, final Z was {courier_z}")

    for replay, hits, abilities, clear_ticks in (
        ("combat.json", 3, False, 110),
        ("equipment.json", 2, False, 77),
        ("abilities.json", 2, True, 44),
    ):
        snapshot = inspect_replay(candidate, project, env, replay, 240, scene)
        require_state(snapshot, replay, drill_status="cleared", drone_hp=0, rounds_cleared=1,
                      round_hits=hits, used_abilities=abilities, clear_ticks=clear_ticks)
        hud = hud_texts(snapshot)
        require(any(text.startswith("MISSION CLEAR") for text in hud), f"{replay} HUD: {hud!r}")
        if replay == "equipment.json":
            require(any("PULSE   /   2 DMG" in text for text in hud), f"{replay} HUD: {hud!r}")

    rearm = inspect_replay(candidate, project, env, "ability-drill.json", 178, scene, test=False)
    require_state(rearm, "Beacon 03 rearm", drill_status="armed", drone_hp=3, rounds_cleared=1,
                  armed_tick=178, round_hits=0, clear_ticks=0, last_clear_ticks=44)
    finish = inspect_replay(candidate, project, env, "ability-drill.json", 390, scene)
    require_state(finish, "Beacon 03 second round", drill_status="cleared", drone_hp=0,
                  rounds_cleared=2, round_hits=3, clear_ticks=142)
    print("PASS Beacon 03 movement, three-hit melee, pulse equipment, abilities and two clears")


def check_broken_combat(candidate, project, root, env):
    broken = root / "broken-combat"
    shutil.copytree(project, broken)
    script = broken / "script.ts"
    original = script.read_bytes()
    marker = b"damage, knockback: 4"
    require(original.count(marker) == 1, "Beacon 03 melee configuration changed")
    script.write_bytes(original.replace(marker, b"damage: 0, knockback: 4"))
    run(candidate, "test", "--headless", *replay_args("combat.json", 240), cwd=broken, env=env,
        failure=("script assertion failed", "expected armed drone defeat", "hp=3", "hits=0"))
    print("PASS deliberate zero-damage regression failed Beacon 03's gameplay assertion")


def check_upgrade(baseline, candidate, baseline_version, negative):
    with tempfile.TemporaryDirectory(prefix="kardyn-upgrade-") as directory:
        root = Path(directory).resolve()
        env = isolated_env(root)
        old_version = run(baseline, "--version", cwd=root, env=env).strip()
        require(old_version == f"kardyn {baseline_version}",
                f"Expected baseline kardyn {baseline_version}, got {old_version!r}")
        new_version = run(candidate, "--version", cwd=root, env=env).strip()
        require(file_digest(baseline) != file_digest(candidate),
                "Baseline and candidate executables contain identical bytes")
        print(f"Baseline {old_version} ({baseline})\nCandidate {new_version} ({candidate})", flush=True)

        check_native_rebuild(baseline, candidate, root, env)
        for template, check in (("signal-drift", check_signal_drift), ("third-person-3d", check_beacon)):
            run(baseline, "init", template, "--template", template, cwd=root, env=env)
            project = root / template
            source = snapshot_tree(project)
            check(candidate, project, env)
            if baseline_version in PUBLISHED:
                replay, ticks = (("replay.json", 420) if template == "signal-drift"
                                 else ("ability-drill.json", 390))
                compare_checkpoints(baseline, candidate, project, env, replay, ticks)
            require_unchanged(project, source, f"{template} replay checks")
        if negative:
            check_broken_combat(candidate, root / "third-person-3d", root, env)


PUBLISHED = {
    "0.29.0": {
        "x86_64-pc-windows-msvc": "00d204995844647c5d7a08bc8f88ec4d5d3864341b2628dd2b688a1a2b516a75",
        "x86_64-unknown-linux-gnu": "a1bb38b697ef080e54138d56edf5e8898a1072d5395800c344a950059ae41e91",
    },
    "1.0.0-beta": {
        "x86_64-pc-windows-msvc": "77eb2f30bab196a195c74c10bdc81c4276fa6456220b6bda072a4659702fad9d",
        "x86_64-unknown-linux-gnu": "a076a9283dc0fea896769c367d6924a6bb6a88ffac062cf77ff3f9e0f8f3239f",
    },
}


def published_baseline(root, version):
    require(version in PUBLISHED, f"No pinned release for {version}")
    if sys.platform == "win32":
        target, ext, binary = "x86_64-pc-windows-msvc", "zip", "kardyn.exe"
    elif sys.platform == "linux":
        target, ext, binary = "x86_64-unknown-linux-gnu", "tar.gz", "kardyn"
    else:
        raise GateFailure("Use --baseline to specify a local release for this platform")
    digest = PUBLISHED[version][target]
    base = f"kardyn-v{version}-{target}"
    archive = root / f"{base}.{ext}"
    url = f"https://github.com/kardynlabs/kardyn-engine/releases/download/v{version}/{archive.name}"
    subprocess.run(["curl", "-fsSL", "--retry", "3", url, "-o", str(archive)],
                   check=True, timeout=180)
    require(file_digest(archive) == digest, f"Unexpected checksum for {archive.name}")
    member = f"{base}/{binary}"
    executable = root / binary
    if ext == "zip":
        with zipfile.ZipFile(archive) as package:
            executable.write_bytes(package.read(member))
    else:
        with tarfile.open(archive) as package:
            with package.extractfile(member) as source, executable.open("wb") as dest:
                shutil.copyfileobj(source, dest)
        executable.chmod(0o700)
    return executable


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--baseline", type=Path, help="Published native Kardyn executable")
    source.add_argument("--published", action="store_true", help="Fetch the pinned stable or beta archive for Linux or Windows x86-64")
    parser.add_argument("--candidate", type=Path, required=True, help="Candidate native Kardyn executable")
    parser.add_argument("--baseline-version", default="0.29.0", help="Expected baseline version (default: %(default)s)")
    parser.add_argument("--negative", action="store_true", help="Check that a zero-damage melee regression fails")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory(prefix="kardyn-baseline-") as directory:
            baseline = published_baseline(Path(directory), args.baseline_version) if args.published else args.baseline
            check_upgrade(baseline.resolve(strict=True), args.candidate.resolve(strict=True),
                          args.baseline_version, args.negative)
    except (GateFailure, OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError) as error:
        print(f"FAIL upgrade check: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
