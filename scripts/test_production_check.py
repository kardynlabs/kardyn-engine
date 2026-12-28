"""Exercise rejection paths without re-running either extended simulation."""
import json
from pathlib import Path
import runpy
import unittest

trial = runpy.run_path(str(Path(__file__).with_name("check-production.py")))
Failure = trial["gate"].GateFailure


def trace(ticks):
    return "\n".join(json.dumps({"elapsed_ticks": n, "snapshot": {"tick": n}}) for n in ticks)


def sample():
    mode = dict(mode="2d", passed=True, ticks=trial["TICKS"], warmup_ticks=trial["WARMUP"],
                lifecycle={"transitions": trial["TICKS"] // trial["PERIOD"]},
                samples=[dict(tick=tick) for tick in [*range(trial["WARMUP"], trial["TICKS"], 10_000),
                                                      trial["TICKS"]]],
                memory={"process_rss": {"growth_kib": 0}})
    return dict(passed=True, soak_report=dict(engine_version=trial["VERSION"], passed=True,
                host={"debug_assertions": False}, modes=[mode]))


class ProductionChecks(unittest.TestCase):
    def test_trace_must_include_initial_tick_and_last_partial_interval(self):
        digest = trial["validate_trace"](trace([0, 60, 120, 130]), 130)
        self.assertEqual(len(digest), 64)
        for ticks in ([60, 120, 130], [0, 120, 60, 130], [0, 60, 60, 120, 130], [0, 60, 120]):
            with self.subTest(ticks=ticks), self.assertRaises(Failure):
                trial["validate_trace"](trace(ticks), 130)

    def test_empty_state_cannot_pass(self):
        with self.assertRaises(Failure):
            trial["validate_trace"]('{"elapsed_ticks":0,"snapshot":{}}', 0)

    def test_rejects_other_version_and_debug_build(self):
        trial["validate_soak"](sample(), "2d")
        for change in (dict(engine_version="0.0.0"), dict(host={"debug_assertions": True}),
                       dict(passed=False)):
            report = sample()
            report["soak_report"].update(change)
            with self.subTest(change=change), self.assertRaises(Failure):
                trial["validate_soak"](report, "2d")

    def test_rejects_wrong_mode_or_incomplete_coverage(self):
        for change in (dict(samples=[]), dict(ticks=100), dict(warmup_ticks=0), dict(mode="3d"),
                       dict(lifecycle={"transitions": 1}), dict(passed=False)):
            report = sample()
            report["soak_report"]["modes"][0].update(change)
            with self.subTest(change=change), self.assertRaises(Failure):
                trial["validate_soak"](report, "2d")


if __name__ == "__main__":
    unittest.main()
