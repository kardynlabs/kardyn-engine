"""Focused tests for upgrade-gate failure detection."""

import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("upgrade_check", Path(__file__).with_name("check-upgrade.py"))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class UpgradeCheckTests(unittest.TestCase):
    def test_interruption_points_count_unrelated_syncs_and_reject_changed_layout(self):
        def trace(*names):
            return "\n".join(f"fsync(4</tmp/saves/.kardyn-init/{name}>) = 0" for name in names)

        events = ("plan.json", "decision", "decision", "decision", "next", "other", "next")
        self.assertEqual(gate.interruption_points(trace(*events)),
                         {"prepared": 2, "committed": 4, "published-one": 7})
        for bad in (events[:-1], (*events, "next"), ("next", *events[:-1]), ()):
            with self.subTest(events=bad), self.assertRaises(gate.GateFailure):
                gate.interruption_points(trace(*bad))

    def test_release_downloads_reject_unpinned_versions_before_fetch(self):
        with patch.object(gate.subprocess, "run") as fetch:
            with self.assertRaisesRegex(gate.GateFailure, "No pinned release"):
                gate.published_baseline(Path("."), "latest")
            fetch.assert_not_called()

    def test_preview_archive_requires_its_own_checksum_before_extraction(self):
        for platform, suffix in [("win32", "x86_64-pc-windows-msvc.zip"),
                                 ("linux", "x86_64-unknown-linux-gnu.tar.gz")]:
            for version in ("1.0.0-beta", "1.0.0-rc"):
                with self.subTest(platform=platform, version=version), patch.object(sys, "platform", platform), \
                        patch.object(gate.subprocess, "run") as fetch, \
                        patch.object(gate, "file_digest", return_value="wrong"):
                    with self.assertRaisesRegex(gate.GateFailure, "Unexpected checksum"):
                        gate.published_baseline(Path("."), version)
                    self.assertIn(f"https://github.com/kardynlabs/kardyn-engine/releases/download/v{version}/kardyn-v{version}-{suffix}",
                                  fetch.call_args.args[0])

    def test_intermediate_drift_and_truncated_traces_are_rejected(self):
        def trace(ticks, value=1):
            return "\n".join(json.dumps({
                "elapsed_ticks": tick,
                "snapshot": {"scene_name": "game", "tick": tick,
                             "state": {"score": str(value if tick == 60 else 0)}},
            }) for tick in ticks)

        ticks = [0, 60, 120, 130]
        original = trace(ticks)
        for altered, error in [(trace(ticks, 2), "elapsed tick 60: state changed"),
                               (trace(ticks[:-1]), "incomplete trace"),
                               (trace([0, 60, 60, 130]), "incomplete trace")]:
            with self.subTest(error=error), patch.object(gate, "run", side_effect=[original, altered]):
                with self.assertRaisesRegex(gate.GateFailure, error):
                    gate.compare_checkpoints("old", "new", Path("game"), {}, "replay.json", 130)

    def test_expected_failure_requires_nonzero_exit_and_the_specific_error(self):
        with tempfile.TemporaryDirectory() as directory:
            cwd = Path(directory)
            env = gate.isolated_env(cwd)
            fragment = "missing-upgrade-module"
            for exit_code, message in ((0, fragment), (1, "unrelated error")):
                with self.subTest(exit_code=exit_code, message=message):
                    code = f"import sys; sys.stderr.write({message!r}); sys.exit({exit_code})"
                    with self.assertRaisesRegex(gate.GateFailure, f"got exit {exit_code}"):
                        gate.run(sys.executable, "-c", code, cwd=cwd, env=env, failure=(fragment,))
            code = f"import sys; sys.exit({fragment!r})"
            gate.run(sys.executable, "-c", code, cwd=cwd, env=env, failure=(fragment,))

    def test_output_check_detects_changed_bytes_and_extra_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            artifact = output / "game"
            artifact.write_bytes(b"original")
            before = gate.snapshot_tree(output)
            gate.require_unchanged(output, before, "Failed rebuild")
            artifact.write_bytes(b"modified")
            (output / "leftover").mkdir()
            with self.assertRaisesRegex(gate.GateFailure, "game, leftover"):
                gate.require_unchanged(output, before, "Failed rebuild")

    def test_signal_drift_checks_semantics_after_successful_replays(self):
        summary = {
            "state": {"last_score": "0", "last_hits": "0", "save_failed": "false"},
            "hud": [{"text": "SIGNAL LOCKED"}, {"text": "Score: 878"}],
        }
        with patch.object(gate, "inspect_replay", side_effect=[{}, summary]):
            with self.assertRaisesRegex(gate.GateFailure, "expected last_score=878, got 0"):
                gate.check_signal_drift(Path("candidate"), Path("signal-drift"), {})

    def test_child_process_uses_isolated_storage_and_opt_out(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.dict(os.environ, {"KARDYN_TELEMETRY": "1", "DO_NOT_TRACK": "0"}):
                env = gate.isolated_env(root)
            code = "import os; print(os.environ['KARDYN_TELEMETRY'], os.environ['DO_NOT_TRACK'])"
            self.assertEqual(gate.run(sys.executable, "-c", code, cwd=root, env=env).strip(), "0 1")
            self.assertEqual(Path(env["KARDYN_GAME_DATA_HOME"]), root / "player-data")
            self.assertEqual(Path(env["TMPDIR"]), root / "temp")
            self.assertEqual(Path(env["HOME"]), root / "home")


if __name__ == "__main__":
    unittest.main()
