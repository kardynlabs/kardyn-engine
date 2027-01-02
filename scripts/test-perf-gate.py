#!/usr/bin/env python3
"""Unit and CLI integration tests for scripts/perf-gate.py."""

from __future__ import annotations

import importlib.util
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest

SCRIPTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS_DIR.parent
PERF_GATE_PATH = SCRIPTS_DIR / "perf-gate.py"


def load_perf_gate():
    spec = importlib.util.spec_from_file_location("perf_gate", PERF_GATE_PATH)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["perf_gate"] = module
    spec.loader.exec_module(module)
    return module


pg = load_perf_gate()


def fake_dist(p50: float, count: int = 5, p95: float | None = None, p99: float | None = None) -> dict:
    p95_val = p50 * 1.05 if p95 is None else p95
    p99_val = p95_val * 1.02 if p99 is None else p99
    return {
        "count": count,
        "min": p50 * 0.95,
        "p50": p50,
        "p95": p95_val,
        "p99": p99_val,
        "max": p99_val,
    }


def make_bench_report(
    *,
    scene: str = "relay-3d",
    seed: int = 730,
    ticks: int = 600,
    samples: int = 5,
    entity_count: int = 24,
    sim_total_p50: float = 20.0,
    script_p50: float = 8.0,
    physics_p50: float = 11.0,
    alloc_bytes_per_tick: float = 1024.0,
    rss_end_bytes: float = 40_000_000.0,
    snapshot_hash: str = "a" * 64,
    replay_hash: str | None = "b" * 64,
    render_frame_p50: float | None = None,
    render_frame_p95: float | None = None,
    msaa_samples: int = 1,
    include_profiling: bool = True,
    include_memory: bool = True,
) -> dict:
    render_observer_ms = (render_frame_p50 * ticks) if render_frame_p50 is not None else 0.0
    total_ms = sim_total_p50 + render_observer_ms
    sample_rows = [
        {
            "scene_name": scene,
            "mode": "3d",
            "ticks": ticks,
            "total_ms": total_ms,
            "script_ms": script_p50,
            "physics_ms": physics_p50,
            "ticks_per_sec": ticks / (total_ms / 1000.0) if total_ms > 0 else 0.0,
            "entity_count": entity_count,
            "tile_visual_count": 0,
            "total_collisions": 12,
            "audio_events": 2,
        }
        for _ in range(samples)
    ]
    report: dict = {
        "schema_version": 1,
        "engine_version": "0.24.0",
        "engine_source_sha256": "c" * 64,
        "host": {"os": "linux", "arch": "x86_64", "debug_assertions": False},
        "scene": scene,
        "seed": seed,
        "fixed_dt_seconds": 1.0 / 60.0,
        "replay_sha256": replay_hash,
        "ticks_per_run": ticks,
        "warmup_runs": 1,
        "sample_count": samples,
        "units": {"time": "ms", "throughput": "ticks/s"},
        "verification": {
            "deterministic": True,
            "first_diff": None,
            "scene": scene,
            "ticks_checked": ticks,
        },
        "final_snapshot_sha256": snapshot_hash,
        "samples": sample_rows,
        "summary": {
            "total_ms": fake_dist(total_ms, count=samples),
            "script_ms": fake_dist(script_p50, count=samples),
            "physics_ms": fake_dist(physics_p50, count=samples),
            "ticks_per_sec": fake_dist(ticks / (total_ms / 1000.0), count=samples),
        },
        "render": None,
    }
    if include_profiling:
        report["profiling"] = {
            "units": {"time": "ms"},
            "coverage": {"cpu_simulation": "x", "cpu_render": "x", "gpu_render": "x"},
            "simulation_ms": {
                "total": fake_dist(sim_total_p50, count=samples),
                "script": fake_dist(script_p50, count=samples),
                "physics": fake_dist(physics_p50, count=samples),
                "other": fake_dist(max(0.0, sim_total_p50 - script_p50 - physics_p50), count=samples),
                "render_observer": fake_dist(render_observer_ms, count=samples),
            },
        }
    if include_memory:
        report["memory"] = {
            "units": {"size": "bytes", "count": "allocations", "rate": "bytes/tick"},
            "coverage": {"rust_heap": "x", "process_rss": "x", "excluded": ["x"]},
            "samples": [],
            "summary": {
                "allocated_bytes_per_tick": fake_dist(alloc_bytes_per_tick, count=samples),
                "process_rss_bytes_end": fake_dist(rss_end_bytes, count=samples),
            },
        }
    if render_frame_p50 is not None:
        frame_count = ticks * samples
        report["render"] = {
            "width": 640,
            "height": 360,
            "adapter": "Mock GPU",
            "backend": "Vulkan",
            "msaa_samples": msaa_samples,
            "quality": {
                "preset": "high",
                "render_scale": 1.0,
                "internal_width": 640,
                "internal_height": 360,
                "shadow_map_size": 2048,
            },
            "frame_ms": fake_dist(render_frame_p50, count=frame_count, p95=render_frame_p95),
            "material_texture_bytes": 1024 * 1024,
            "cpu_ms": {
                "units": {"time": "ms"},
                "coverage": "x",
                "total_submit": fake_dist(render_frame_p50 * 0.4, count=frame_count),
                "readback_wait": fake_dist(render_frame_p50 * 0.5, count=frame_count),
            },
            "gpu": {
                "supported": True,
                "available": True,
                "reason": None,
                "total_pass_ms": fake_dist(render_frame_p50 * 0.3, count=frame_count),
            },
        }
    return report


class PerfGateUnitTests(unittest.TestCase):
    def test_nearest_rank_distribution(self):
        dist = pg.nearest_rank_distribution([float(i) for i in range(100, 0, -1)])
        self.assertEqual(dist["count"], 100)
        self.assertEqual(dist["min"], 1.0)
        self.assertEqual(dist["p50"], 50.0)
        self.assertEqual(dist["p95"], 95.0)
        self.assertEqual(dist["p99"], 99.0)
        self.assertEqual(dist["max"], 100.0)
        single = pg.nearest_rank_distribution([3.25])
        self.assertEqual(single["p99"], 3.25)
        # Even-length paired medians average the middle two values instead of biasing low.
        self.assertAlmostEqual(pg.median([8.0, 12.0]), 10.0, places=6)
        self.assertAlmostEqual(pg.median([8.0, 10.0, 15.0]), 10.0, places=6)

    def test_generate_large_scene_toml(self):
        for mode in ("2d", "3d"):
            text = pg.generate_large_scene_toml(mode, 16)
            self.assertIn(f'name = "stress-{mode}-16"', text)
            self.assertIn(f'mode = "{mode}"', text)
            self.assertEqual(text.count("[[entities]]"), 16)
            self.assertEqual(text.count('body_type = "dynamic"'), 2)
        with self.assertRaises(ValueError):
            pg.generate_large_scene_toml("4d", 16)

    def test_parse_workload_spec(self):
        wl = pg.parse_workload_spec("examples/relay-3d/scene.toml", ticks=None, warmup=1, samples=3)
        self.assertEqual(wl.name, "relay-3d")
        self.assertIsNotNone(wl.replay_path)
        assert wl.replay_path is not None
        self.assertEqual(wl.replay_path.name, "replay.json")

        wl_none = pg.parse_workload_spec(
            "custom=examples/relay-3d/scene.toml:none", ticks=100, warmup=0, samples=2
        )
        self.assertEqual(wl_none.name, "custom")
        self.assertIsNone(wl_none.replay_path)
        self.assertEqual(wl_none.ticks, 100)

    def test_paired_sim_regression_and_noise_floor(self):
        base = [make_bench_report(sim_total_p50=20.0) for _ in range(3)]
        ok_cand = [make_bench_report(sim_total_p50=21.5) for _ in range(3)]
        res_ok = pg.evaluate_paired_reports("relay", base, ok_cand, pg.GateThresholds(max_sim_regression_pct=10.0), False)
        self.assertTrue(res_ok["passed"])
        self.assertAlmostEqual(res_ok["simulation"]["total_ms_p50"]["paired_pct_delta_p50"], 7.5, places=5)

        slow_cand = [make_bench_report(sim_total_p50=23.0) for _ in range(3)]
        res_fail = pg.evaluate_paired_reports("relay", base, slow_cand, pg.GateThresholds(max_sim_regression_pct=10.0), False)
        self.assertFalse(res_fail["passed"])
        self.assertTrue(any("simulation p50 regressed" in f for f in res_fail["failures"]))

        # Noise floor prevents sub-ms jitter false positives unless min_delta_ms=0.
        tiny_base = [make_bench_report(sim_total_p50=0.20) for _ in range(3)]
        tiny_cand = [make_bench_report(sim_total_p50=0.26) for _ in range(3)]
        res_floor = pg.evaluate_paired_reports(
            "tiny", tiny_base, tiny_cand, pg.GateThresholds(max_sim_regression_pct=10.0, min_delta_ms=0.25), False
        )
        self.assertTrue(res_floor["passed"])
        res_strict = pg.evaluate_paired_reports(
            "tiny", tiny_base, tiny_cand, pg.GateThresholds(max_sim_regression_pct=10.0, min_delta_ms=0.0), False
        )
        self.assertFalse(res_strict["passed"])

    def test_render_gate_uses_pure_simulation_and_checks_p50_and_p95(self):
        base = [
            make_bench_report(ticks=10, samples=2, sim_total_p50=5.0, render_frame_p50=2.0, render_frame_p95=2.4)
            for _ in range(3)
        ]
        # Candidate render frame p50 regresses by +20%, while pure sim stays flat at 5.0 ms.
        cand = [
            make_bench_report(ticks=10, samples=2, sim_total_p50=5.0, render_frame_p50=2.4, render_frame_p95=2.6)
            for _ in range(3)
        ]
        res = pg.evaluate_paired_reports(
            "fps-render",
            base,
            cand,
            pg.GateThresholds(max_sim_regression_pct=5.0, max_render_regression_pct=10.0, min_delta_ms=0.1),
            expect_render=True,
        )
        self.assertFalse(res["passed"])
        self.assertEqual(res["sim_metric_source"], "profiling.simulation_ms.total.p50")
        self.assertAlmostEqual(res["simulation"]["total_ms_p50"]["paired_pct_delta_p50"], 0.0, places=5)
        self.assertTrue(any("render frame_ms p50 regressed" in f for f in res["failures"]))
        self.assertFalse(any("simulation p50 regressed" in f for f in res["failures"]))

        # Render p95 spike fails even when p50 is unchanged.
        cand_p95 = [
            make_bench_report(ticks=10, samples=2, sim_total_p50=5.0, render_frame_p50=2.0, render_frame_p95=3.1)
            for _ in range(3)
        ]
        res_p95 = pg.evaluate_paired_reports(
            "fps-p95",
            base,
            cand_p95,
            pg.GateThresholds(max_render_p95_regression_pct=15.0, min_delta_ms=0.1),
            expect_render=True,
        )
        self.assertFalse(res_p95["passed"])
        self.assertTrue(any("render frame_ms p95 regressed" in f for f in res_p95["failures"]))

    def test_snapshot_mismatch_and_alloc_gate_and_legacy_v1_compat(self):
        base = [make_bench_report(snapshot_hash="1" * 64, alloc_bytes_per_tick=1000.0)]
        cand = [make_bench_report(snapshot_hash="2" * 64, alloc_bytes_per_tick=1300.0)]
        res = pg.evaluate_paired_reports(
            "diff",
            base,
            cand,
            pg.GateThresholds(max_alloc_regression_pct=15.0),
            expect_render=False,
        )
        self.assertFalse(res["passed"])
        self.assertTrue(any("final_snapshot_sha256 differs" in f for f in res["failures"]))
        self.assertTrue(any("allocated_bytes_per_tick" in f for f in res["failures"]))

        res_warn = pg.evaluate_paired_reports(
            "diff-allowed",
            base,
            cand,
            pg.GateThresholds(allow_snapshot_diff=True),
            expect_render=False,
        )
        self.assertTrue(res_warn["passed"])
        self.assertEqual(len(res_warn["warnings"]), 1)

        # Historical v1 reports without `profiling` or `memory` still evaluate cleanly.
        legacy = json.loads((REPO_ROOT / "docs/benchmarks/relay-3d-sim.json").read_text(encoding="utf-8"))
        res_legacy = pg.evaluate_paired_reports(
            "legacy", [legacy], [legacy], pg.GateThresholds(), expect_render=False
        )
        self.assertTrue(res_legacy["passed"])
        self.assertEqual(res_legacy["sim_metric_source"], "summary.total_ms.p50")

    def test_evaluate_soak_report_checks_invariants_and_throughput_drop(self):
        soak = {
            "schema_version": 1,
            "engine_version": "0.24.0",
            "passed": True,
            "failures": [],
            "modes": [
                {
                    "mode": "2d",
                    "ticks": 10000,
                    "warmup_ticks": 2000,
                    "passed": True,
                    "samples": [{"tick": 2000}, {"tick": 10000}],
                    "timing": {"measured_ticks_per_sec": 20000.0, "throughput_drift_pct": -18.0},
                    "lifecycle": {
                        "transitions": 20,
                        "total_collisions": 1200,
                        "pool_acquires": 2000,
                        "pool_releases": 1995,
                        "pool_reused": 1800,
                    },
                    "memory": {
                        "process_rss": {"growth_kib": 64.0, "slope_kib_per_10k_ticks": 32.0},
                        "rust_heap_live": {"growth_kib": 4.0, "slope_kib_per_10k_ticks": 2.0},
                    },
                }
            ],
        }
        ok = pg.evaluate_soak_report(soak, max_throughput_drop_pct=25.0)
        self.assertTrue(ok["passed"])
        fail = pg.evaluate_soak_report(soak, max_throughput_drop_pct=10.0)
        self.assertFalse(fail["passed"])
        self.assertTrue(any("throughput dropped by 18.00%" in f for f in fail["failures"]))
        # The native result alone does not account for the Python throughput gate.
        mode = soak["modes"][0]
        soak["modes"].append({**mode, "mode": "3d", "timing": {
            **mode["timing"], "throughput_drift_pct": -10.0}})
        mixed = pg.evaluate_soak_report(soak, max_throughput_drop_pct=10.0)
        rows = [line for line in pg.format_soak_markdown(mixed).splitlines()
                if line.startswith(("| 2d ", "| 3d "))]
        self.assertEqual([r.split("|")[-2].strip() for r in rows], ["FAIL", "PASS"])
        self.assertTrue(mode["passed"])
        for value in (None, False, float("nan"), float("inf")):
            mode["timing"]["throughput_drift_pct"] = value
            with self.subTest(value=value):
                self.assertFalse(pg.evaluate_soak_report(soak, 25.0)["passed"])
        mode["passed"] = False
        self.assertFalse(pg.evaluate_soak_report(soak)["passed"])


class PerfGateCliTests(unittest.TestCase):
    def _write_mock_kardyn(self, path: Path, tag: str, trace_file: Path, sim_ms: float, frame_ms: float) -> None:
        script = f"""#!{sys.executable}
import json, sys
args = sys.argv[1:]
assert args[0] == "bench"
scene_path = args[1]
ticks = 30
samples = 3
render = "--render" in args
for i, a in enumerate(args):
    if a == "--ticks":
        ticks = int(args[i + 1])
    elif a == "--samples":
        samples = int(args[i + 1])
with open({str(trace_file)!r}, "a", encoding="utf-8") as fh:
    fh.write({tag!r} + "\\n")
text = open(scene_path, encoding="utf-8").read()
entities = text.count("[[entities]]")
scene_name = "mock-scene"
for line in text.splitlines():
    if line.strip().startswith("name = "):
        scene_name = line.split("=", 1)[1].strip().strip('"')
        break
sim_p50 = {sim_ms!r}
frame_p50 = {frame_ms!r}
obs = (frame_p50 * ticks) if render else 0.0
tot = sim_p50 + obs
dist = lambda v, c: {{"count": c, "min": v, "p50": v, "p95": v, "p99": v, "max": v}}
rep = {{
    "schema_version": 1,
    "engine_version": "0.24.0",
    "engine_source_sha256": "a" * 64,
    "host": {{"os": "linux", "arch": "x86_64", "debug_assertions": False}},
    "scene": scene_name,
    "seed": 1500,
    "fixed_dt_seconds": 1.0 / 60.0,
    "replay_sha256": None,
    "ticks_per_run": ticks,
    "warmup_runs": 1,
    "sample_count": samples,
    "units": {{"time": "ms", "throughput": "ticks/s"}},
    "verification": {{"deterministic": True, "first_diff": None, "scene": scene_name, "ticks_checked": ticks}},
    "final_snapshot_sha256": "f" * 64,
    "samples": [
        {{
            "scene_name": scene_name,
            "mode": "2d",
            "ticks": ticks,
            "total_ms": tot,
            "script_ms": sim_p50 * 0.4,
            "physics_ms": sim_p50 * 0.5,
            "ticks_per_sec": ticks / (tot / 1000.0),
            "entity_count": entities,
            "tile_visual_count": 0,
            "total_collisions": 1,
            "audio_events": 0,
        }}
        for _ in range(samples)
    ],
    "summary": {{
        "total_ms": dist(tot, samples),
        "script_ms": dist(sim_p50 * 0.4, samples),
        "physics_ms": dist(sim_p50 * 0.5, samples),
        "ticks_per_sec": dist(ticks / (tot / 1000.0), samples),
    }},
    "profiling": {{
        "units": {{"time": "ms"}},
        "coverage": {{"cpu_simulation": "x", "cpu_render": "x", "gpu_render": "x"}},
        "simulation_ms": {{
            "total": dist(sim_p50, samples),
            "script": dist(sim_p50 * 0.4, samples),
            "physics": dist(sim_p50 * 0.5, samples),
            "other": dist(sim_p50 * 0.1, samples),
            "render_observer": dist(obs, samples),
        }},
    }},
    "memory": {{
        "units": {{"size": "bytes", "count": "allocations", "rate": "bytes/tick"}},
        "coverage": {{"rust_heap": "x", "process_rss": "x", "excluded": ["x"]}},
        "samples": [],
        "summary": {{
            "allocated_bytes_per_tick": dist(512.0, samples),
            "process_rss_bytes_end": dist(20_000_000.0, samples),
        }},
    }},
    "render": None if not render else {{
        "width": 640,
        "height": 360,
        "adapter": "Mock",
        "backend": "Vulkan",
        "msaa_samples": 1,
        "quality": {{"preset": "high", "render_scale": 1.0, "internal_width": 640, "internal_height": 360, "shadow_map_size": 2048}},
        "frame_ms": dist(frame_p50, ticks * samples),
        "material_texture_bytes": 4096,
        "cpu_ms": {{"units": {{"time": "ms"}}, "coverage": "x", "total_submit": dist(frame_p50 * 0.4, ticks * samples), "readback_wait": dist(frame_p50 * 0.5, ticks * samples)}},
        "gpu": {{"supported": False, "available": False, "reason": "mock", "total_pass_ms": None}},
    }},
}}
print(json.dumps(rep))
"""
        path.write_text(script, encoding="utf-8")
        path.chmod(path.stat().st_mode | stat.S_IEXEC)

    def test_compare_interleaves_pairs_and_gates_large_scene_and_render(self):
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            trace = tmp / "order.log"
            base_bin = tmp / "kardyn-base"
            cand_ok_bin = tmp / "kardyn-cand-ok"
            cand_slow_bin = tmp / "kardyn-cand-slow"
            self._write_mock_kardyn(base_bin, "base", trace, sim_ms=10.0, frame_ms=2.0)
            self._write_mock_kardyn(cand_ok_bin, "cand", trace, sim_ms=10.4, frame_ms=2.1)
            self._write_mock_kardyn(cand_slow_bin, "cand", trace, sim_ms=10.4, frame_ms=2.6)

            json_out = tmp / "out.json"
            md_out = tmp / "out.md"
            proc = subprocess.run(
                [
                    sys.executable,
                    str(PERF_GATE_PATH),
                    "compare",
                    "--baseline-bin",
                    str(base_bin),
                    "--candidate-bin",
                    str(cand_ok_bin),
                    "--suite",
                    "large",
                    "--large-entities",
                    "16",
                    "--large-ticks",
                    "5",
                    "--large-samples",
                    "2",
                    "--pairs",
                    "3",
                    "--render",
                    "--quiet",
                    "--json-out",
                    str(json_out),
                    "--markdown-out",
                    str(md_out),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            report = json.loads(proc.stdout)
            self.assertTrue(report["passed"])
            self.assertEqual([w["name"] for w in report["workloads"]], ["large-2d-16", "large-3d-16"])
            self.assertTrue(json_out.is_file() and md_out.is_file())

            # Verify interleaved AB / BA / AB ordering for each of the two large-scene workloads.
            calls = trace.read_text(encoding="utf-8").splitlines()
            expected_per_wl = ["base", "cand", "cand", "base", "base", "cand"]
            self.assertEqual(calls, expected_per_wl * 2)

            # Now verify render regression fails with exit code 1.
            proc_fail = subprocess.run(
                [
                    sys.executable,
                    str(PERF_GATE_PATH),
                    "compare",
                    "--baseline-bin",
                    str(base_bin),
                    "--candidate-bin",
                    str(cand_slow_bin),
                    "--suite",
                    "large",
                    "--large-entities",
                    "16",
                    "--large-ticks",
                    "5",
                    "--large-samples",
                    "2",
                    "--pairs",
                    "2",
                    "--render",
                    "--max-render-regression-pct",
                    "10",
                    "--quiet",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_fail.returncode, 1)
            fail_report = json.loads(proc_fail.stdout)
            self.assertFalse(fail_report["passed"])
            self.assertTrue(any("render frame_ms p50 regressed" in f for f in fail_report["failures"]))

    def test_evaluate_subcommand_cli(self):
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            b = tmp / "base.json"
            c = tmp / "cand.json"
            b.write_text(json.dumps(make_bench_report(sim_total_p50=15.0)), encoding="utf-8")
            c.write_text(json.dumps(make_bench_report(sim_total_p50=18.0)), encoding="utf-8")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(PERF_GATE_PATH),
                    "evaluate",
                    "--name",
                    "relay-sim",
                    "--baseline",
                    str(b),
                    "--candidate",
                    str(c),
                    "--max-sim-regression-pct",
                    "10",
                    "--quiet",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 1)
            data = json.loads(proc.stdout)
            self.assertFalse(data["passed"])
            self.assertAlmostEqual(
                data["workloads"][0]["simulation"]["total_ms_p50"]["paired_pct_delta_p50"],
                20.0,
                places=5,
            )


    def test_soak_subcommand_cli(self):
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            mock_soak = tmp / "mock-soak"
            mock_soak.write_text(
                f"""#!{sys.executable}
import json, sys
args = sys.argv[1:]
fail = "--max-rss-growth-kib" in args and args[args.index("--max-rss-growth-kib") + 1] == "1"
rep = {{
    "schema_version": 1,
    "engine_version": "0.24.0",
    "passed": not fail,
    "failures": ["2d: rss exceeded"] if fail else [],
    "modes": [
        {{
            "mode": "2d",
            "ticks": 200,
            "warmup_ticks": 40,
            "passed": not fail,
            "samples": [{{"tick": 40}}, {{"tick": 200}}],
            "timing": {{"measured_ticks_per_sec": 15000.0, "throughput_drift_pct": -2.0}},
            "lifecycle": {{
                "transitions": 4,
                "total_collisions": 120,
                "pool_acquires": 40,
                "pool_releases": 38,
                "pool_reused": 24,
            }},
            "memory": {{
                "process_rss": {{"growth_kib": 16.0, "slope_kib_per_10k_ticks": 8.0}},
                "rust_heap_live": {{"growth_kib": 0.0, "slope_kib_per_10k_ticks": 0.0}},
            }},
        }}
    ],
}}
print(json.dumps(rep))
raise SystemExit(1 if fail else 0)
""",
                encoding="utf-8",
            )
            mock_soak.chmod(mock_soak.stat().st_mode | stat.S_IEXEC)

            ok = subprocess.run(
                [
                    sys.executable,
                    str(PERF_GATE_PATH),
                    "soak",
                    "--soak-bin",
                    str(mock_soak),
                    "--ticks",
                    "200",
                    "--warmup-ticks",
                    "40",
                    "--sample-interval",
                    "40",
                    "--scene-period",
                    "40",
                    "--max-rss-growth-kib",
                    "512",
                    "--quiet",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(ok.returncode, 0, ok.stderr)
            self.assertTrue(json.loads(ok.stdout)["passed"])

            fail = subprocess.run(
                [
                    sys.executable,
                    str(PERF_GATE_PATH),
                    "soak",
                    "--soak-bin",
                    str(mock_soak),
                    "--ticks",
                    "200",
                    "--warmup-ticks",
                    "40",
                    "--sample-interval",
                    "40",
                    "--scene-period",
                    "40",
                    "--max-rss-growth-kib",
                    "1",
                    "--quiet",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(fail.returncode, 1)
            self.assertFalse(json.loads(fail.stdout)["passed"])


if __name__ == "__main__":
    unittest.main()
