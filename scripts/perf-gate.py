#!/usr/bin/env python3
"""Paired baseline vs candidate benchmark regression gate, large-scene stress runner, and soak gate."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import math
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import tempfile
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[1]

DEFAULT_WORKLOADS: tuple[tuple[str, str, str | None], ...] = (
    ("platformer-2d", "examples/platformer-2d/scene.toml", "examples/platformer-2d/replay.json"),
    ("signal-drift", "examples/signal-drift/scene.toml", "examples/signal-drift/replay.json"),
    ("relay-3d", "examples/relay-3d/scene.toml", "examples/relay-3d/replay.json"),
    ("fps-3d", "examples/fps-3d/scene.toml", "examples/fps-3d/replay.json"),
    ("third-person-3d", "examples/third-person-3d/scene.toml", "examples/third-person-3d/replay.json"),
)


@dataclass(frozen=True)
class WorkloadSpec:
    name: str
    scene_path: Path
    replay_path: Path | None
    ticks: int | None
    warmup: int
    samples: int
    expected_entities: int | None = None
    large_mode: str | None = None


@dataclass(frozen=True)
class GateThresholds:
    max_sim_regression_pct: float = 10.0
    max_render_regression_pct: float = 10.0
    max_render_p95_regression_pct: float = 15.0
    max_alloc_regression_pct: float | None = None
    min_delta_ms: float = 0.25
    min_alloc_delta_bytes: float = 64.0
    allow_snapshot_diff: bool = False


def nearest_rank_distribution(values: list[float]) -> dict[str, Any]:
    if not values:
        raise ValueError("distribution requires at least one value")
    ordered = sorted(float(v) for v in values)
    count = len(ordered)

    def pct(p: int) -> float:
        idx = math.ceil(p * count / 100) - 1
        return ordered[max(0, min(count - 1, idx))]

    return {
        "count": count,
        "min": ordered[0],
        "p50": pct(50),
        "p95": pct(95),
        "p99": pct(99),
        "max": ordered[-1],
    }


def median(values: list[float]) -> float:
    if not values:
        raise ValueError("median requires at least one value")
    return float(statistics.median(float(v) for v in values))


def generate_large_scene_toml(mode: str, count: int) -> str:
    """Generate a deterministic 2D or 3D large-scene grid matching scripts/stress-scenes.py."""
    if mode not in ("2d", "3d"):
        raise ValueError(f"unsupported large-scene mode: {mode}")
    if count < 1:
        raise ValueError("entity count must be at least 1")
    width = math.ceil(math.sqrt(count))
    camera = (
        f"position = [0,0,10]\ntarget = [0,0,0]\northo_height = {width + 2}"
        if mode == "2d"
        else f"position = [0,{width},{width * 0.7}]\ntarget = [0,0,0]\nfov_deg = 65"
    )
    lines = [
        f"""[scene]
name = "stress-{mode}-{count}"
seed = 1500
mode = "{mode}"
gravity = [0,0,0]
[camera]
{camera}
"""
    ]
    for index in range(count):
        x = index % width - (width - 1) / 2
        row = index // width - (width - 1) / 2
        position = [x, row, 0] if mode == "2d" else [x, 0, row]
        lines.append(
            f"""[[entities]]
name = "block-{index}"
transform = {{ position = {position} }}
render = {{ primitive = "box", size = [0.35,0.35,0.35], color = [0.18,0.65,0.94,1] }}"""
        )
        if index % 8 == 0:
            lines.append('body = { body_type = "dynamic", angular_velocity = [0,0,1.2] }')
            lines.append('collider = { shape = "box", half_extents = [0.35,0.35,0.35] }')
    return "\n".join(lines) + "\n"


def parse_workload_spec(
    raw: str,
    ticks: int | None,
    warmup: int,
    samples: int,
    base_dir: Path = REPO_ROOT,
) -> WorkloadSpec:
    """Parse `[name=]scene.toml[:replay.json|:none]` into a WorkloadSpec."""
    name_override: str | None = None
    body = raw
    if "=" in raw:
        maybe_name, rest = raw.split("=", 1)
        if maybe_name and "/" not in maybe_name and "\\" not in maybe_name:
            name_override = maybe_name.strip()
            body = rest

    scene_str: str
    replay_str: str | None = None
    if ":" in body:
        # Handle Windows drive letters carefully by splitting from the right only if the
        # suffix looks like a replay path or the literal "none".
        left, right = body.rsplit(":", 1)
        if right == "none" or right.endswith(".json") or "/" in right or "\\" in right:
            scene_str = left
            replay_str = right
        else:
            scene_str = body
    else:
        scene_str = body

    scene_path = Path(scene_str)
    if not scene_path.is_absolute():
        scene_path = (base_dir / scene_path).resolve()
    if not scene_path.is_file():
        raise ValueError(f"scene file not found: {scene_path}")

    replay_path: Path | None
    if replay_str is None:
        candidate = scene_path.parent / "replay.json"
        replay_path = candidate if candidate.is_file() else None
    elif replay_str == "none":
        replay_path = None
    else:
        rp = Path(replay_str)
        if not rp.is_absolute():
            rp = (base_dir / rp).resolve()
        if not rp.is_file():
            raise ValueError(f"replay file not found: {rp}")
        replay_path = rp

    name = name_override or (
        scene_path.parent.name if scene_path.name == "scene.toml" else scene_path.stem
    )
    return WorkloadSpec(
        name=name,
        scene_path=scene_path,
        replay_path=replay_path,
        ticks=ticks,
        warmup=warmup,
        samples=samples,
    )


def extract_sim_total_p50(report: dict[str, Any]) -> tuple[float, str]:
    """Return pure simulation p50 in ms. Uses profiling.simulation_ms.total when present."""
    profiling = report.get("profiling")
    if isinstance(profiling, dict):
        sim_ms = profiling.get("simulation_ms")
        if isinstance(sim_ms, dict) and isinstance(sim_ms.get("total"), dict):
            return float(sim_ms["total"]["p50"]), "profiling.simulation_ms.total.p50"
    return float(report["summary"]["total_ms"]["p50"]), "summary.total_ms.p50"


def extract_metric_optional(report: dict[str, Any], path: tuple[str, ...]) -> float | None:
    cur: Any = report
    for key in path:
        if not isinstance(cur, dict) or key not in cur:
            return None
        cur = cur[key]
    if cur is None or isinstance(cur, bool):
        return None
    return float(cur)


def validate_bench_report(
    report: dict[str, Any],
    label: str,
    expect_render: bool,
    expected_ticks: int | None = None,
    expected_samples: int | None = None,
    expected_entities: int | None = None,
) -> list[str]:
    errors: list[str] = []
    if report.get("schema_version") != 1:
        errors.append(f"{label}: expected schema_version 1, got {report.get('schema_version')!r}")
    ver = report.get("verification")
    if not isinstance(ver, dict) or ver.get("deterministic") is not True:
        errors.append(f"{label}: verification.deterministic is not true")
    ticks_per_run = report.get("ticks_per_run")
    if not isinstance(ticks_per_run, int) or ticks_per_run < 1:
        errors.append(f"{label}: invalid ticks_per_run {ticks_per_run!r}")
    elif isinstance(ver, dict) and ver.get("ticks_checked") != ticks_per_run:
        errors.append(
            f"{label}: verification.ticks_checked ({ver.get('ticks_checked')}) != ticks_per_run ({ticks_per_run})"
        )
    if expected_ticks is not None and ticks_per_run != expected_ticks:
        errors.append(f"{label}: expected ticks_per_run {expected_ticks}, got {ticks_per_run}")

    samples = report.get("samples")
    if not isinstance(samples, list) or not samples:
        errors.append(f"{label}: missing or empty samples array")
    else:
        if expected_samples is not None and len(samples) != expected_samples:
            errors.append(f"{label}: expected {expected_samples} samples, got {len(samples)}")
        if expected_entities is not None:
            bad = [row.get("entity_count") for row in samples if row.get("entity_count") != expected_entities]
            if bad:
                errors.append(
                    f"{label}: expected entity_count {expected_entities} on every sample, got {bad[:3]}"
                )

    render = report.get("render")
    if expect_render:
        if not isinstance(render, dict):
            errors.append(f"{label}: expected render section when --render is enabled")
        else:
            frame_ms = render.get("frame_ms")
            if not isinstance(frame_ms, dict):
                errors.append(f"{label}: missing render.frame_ms distribution")
            elif isinstance(ticks_per_run, int) and isinstance(samples, list):
                expected_frames = ticks_per_run * len(samples)
                if frame_ms.get("count") != expected_frames:
                    errors.append(
                        f"{label}: render.frame_ms.count ({frame_ms.get('count')}) != expected {expected_frames}"
                    )
    elif render is not None:
        errors.append(f"{label}: unexpected non-null render section in simulation-only comparison")
    return errors


def paired_metric_summary(
    baseline_values: list[float],
    candidate_values: list[float],
) -> dict[str, Any]:
    if len(baseline_values) != len(candidate_values) or not baseline_values:
        raise ValueError("paired_metric_summary requires non-empty equal-length lists")
    deltas: list[float] = []
    pct_deltas: list[float] = []
    for base, cand in zip(baseline_values, candidate_values):
        delta = cand - base
        deltas.append(delta)
        if base > 0.0:
            pct_deltas.append((delta / base) * 100.0)
        elif cand == 0.0:
            pct_deltas.append(0.0)
        else:
            pct_deltas.append(float("inf"))

    base_p50 = median(baseline_values)
    cand_p50 = median(candidate_values)
    paired_delta_p50 = median(deltas)
    paired_pct_p50 = median(pct_deltas)
    pooled_delta = cand_p50 - base_p50
    pooled_pct = (
        ((pooled_delta / base_p50) * 100.0)
        if base_p50 > 0.0
        else (0.0 if cand_p50 == 0.0 else float("inf"))
    )

    return {
        "pairs": len(baseline_values),
        "baseline_pair_values": baseline_values,
        "candidate_pair_values": candidate_values,
        "baseline_p50": base_p50,
        "candidate_p50": cand_p50,
        "paired_delta_p50": paired_delta_p50,
        "paired_pct_delta_p50": paired_pct_p50,
        "pooled_delta_p50": pooled_delta,
        "pooled_pct_delta_p50": pooled_pct,
        "baseline_distribution": nearest_rank_distribution(baseline_values),
        "candidate_distribution": nearest_rank_distribution(candidate_values),
    }


def evaluate_paired_reports(
    name: str,
    baseline_reports: list[dict[str, Any]],
    candidate_reports: list[dict[str, Any]],
    thresholds: GateThresholds,
    expect_render: bool,
    expected_ticks: int | None = None,
    expected_samples: int | None = None,
    expected_entities: int | None = None,
) -> dict[str, Any]:
    if len(baseline_reports) != len(candidate_reports) or not baseline_reports:
        raise ValueError("baseline_reports and candidate_reports must be non-empty and equal length")

    failures: list[str] = []
    warnings: list[str] = []
    pair_details: list[dict[str, Any]] = []

    base_sim_p50s: list[float] = []
    cand_sim_p50s: list[float] = []
    base_script_p50s: list[float] = []
    cand_script_p50s: list[float] = []
    base_physics_p50s: list[float] = []
    cand_physics_p50s: list[float] = []
    base_tps_p50s: list[float] = []
    cand_tps_p50s: list[float] = []

    base_alloc_p50s: list[float] = []
    cand_alloc_p50s: list[float] = []
    base_rss_p50s: list[float] = []
    cand_rss_p50s: list[float] = []

    base_frame_p50s: list[float] = []
    cand_frame_p50s: list[float] = []
    base_frame_p95s: list[float] = []
    cand_frame_p95s: list[float] = []
    base_frame_p99s: list[float] = []
    cand_frame_p99s: list[float] = []
    base_submit_p50s: list[float] = []
    cand_submit_p50s: list[float] = []
    base_readback_p50s: list[float] = []
    cand_readback_p50s: list[float] = []
    base_gpu_pass_p50s: list[float] = []
    cand_gpu_pass_p50s: list[float] = []

    sim_metric_source = "summary.total_ms.p50"
    snapshot_matches = True

    for idx, (base, cand) in enumerate(zip(baseline_reports, candidate_reports), start=1):
        failures.extend(
            validate_bench_report(
                base,
                f"{name} pair {idx} baseline",
                expect_render=expect_render,
                expected_ticks=expected_ticks,
                expected_samples=expected_samples,
                expected_entities=expected_entities,
            )
        )
        failures.extend(
            validate_bench_report(
                cand,
                f"{name} pair {idx} candidate",
                expect_render=expect_render,
                expected_ticks=expected_ticks,
                expected_samples=expected_samples,
                expected_entities=expected_entities,
            )
        )

        # Cross-check identical workload metadata across baseline and candidate.
        for key in ("scene", "seed", "ticks_per_run", "replay_sha256"):
            if base.get(key) != cand.get(key):
                failures.append(
                    f"{name} pair {idx}: workload mismatch on {key}: baseline={base.get(key)!r} vs candidate={cand.get(key)!r}"
                )

        if base.get("final_snapshot_sha256") != cand.get("final_snapshot_sha256"):
            snapshot_matches = False
            msg = (
                f"{name} pair {idx}: final_snapshot_sha256 differs "
                f"(baseline={base.get('final_snapshot_sha256')}, candidate={cand.get('final_snapshot_sha256')})"
            )
            if thresholds.allow_snapshot_diff:
                warnings.append(msg)
            else:
                failures.append(msg)

        if expect_render and isinstance(base.get("render"), dict) and isinstance(cand.get("render"), dict):
            br, cr = base["render"], cand["render"]
            for key in ("width", "height", "msaa_samples", "quality"):
                if br.get(key) != cr.get(key):
                    failures.append(
                        f"{name} pair {idx}: render setting mismatch on {key}: baseline={br.get(key)!r} vs candidate={cr.get(key)!r}"
                    )

        b_sim, b_src = extract_sim_total_p50(base)
        c_sim, c_src = extract_sim_total_p50(cand)
        sim_metric_source = c_src if b_src == c_src else f"baseline:{b_src},candidate:{c_src}"
        base_sim_p50s.append(b_sim)
        cand_sim_p50s.append(c_sim)

        base_script_p50s.append(float(base["summary"]["script_ms"]["p50"]))
        cand_script_p50s.append(float(cand["summary"]["script_ms"]["p50"]))
        base_physics_p50s.append(float(base["summary"]["physics_ms"]["p50"]))
        cand_physics_p50s.append(float(cand["summary"]["physics_ms"]["p50"]))
        base_tps_p50s.append(float(base["summary"]["ticks_per_sec"]["p50"]))
        cand_tps_p50s.append(float(cand["summary"]["ticks_per_sec"]["p50"]))

        b_alloc = extract_metric_optional(base, ("memory", "summary", "allocated_bytes_per_tick", "p50"))
        c_alloc = extract_metric_optional(cand, ("memory", "summary", "allocated_bytes_per_tick", "p50"))
        if b_alloc is not None and c_alloc is not None:
            base_alloc_p50s.append(b_alloc)
            cand_alloc_p50s.append(c_alloc)

        b_rss = extract_metric_optional(base, ("memory", "summary", "process_rss_bytes_end", "p50"))
        c_rss = extract_metric_optional(cand, ("memory", "summary", "process_rss_bytes_end", "p50"))
        if b_rss is not None and c_rss is not None:
            base_rss_p50s.append(b_rss)
            cand_rss_p50s.append(c_rss)

        pair_row: dict[str, Any] = {
            "pair": idx,
            "baseline_sim_p50_ms": b_sim,
            "candidate_sim_p50_ms": c_sim,
            "sim_delta_ms": c_sim - b_sim,
            "sim_pct_delta": ((c_sim - b_sim) / b_sim * 100.0) if b_sim > 0 else 0.0,
            "snapshot_match": base.get("final_snapshot_sha256") == cand.get("final_snapshot_sha256"),
        }

        if expect_render and isinstance(base.get("render"), dict) and isinstance(cand.get("render"), dict):
            br, cr = base["render"], cand["render"]
            bf50 = float(br["frame_ms"]["p50"])
            cf50 = float(cr["frame_ms"]["p50"])
            bf95 = float(br["frame_ms"]["p95"])
            cf95 = float(cr["frame_ms"]["p95"])
            bf99 = float(br["frame_ms"]["p99"])
            cf99 = float(cr["frame_ms"]["p99"])
            base_frame_p50s.append(bf50)
            cand_frame_p50s.append(cf50)
            base_frame_p95s.append(bf95)
            cand_frame_p95s.append(cf95)
            base_frame_p99s.append(bf99)
            cand_frame_p99s.append(cf99)

            b_sub = extract_metric_optional(br, ("cpu_ms", "total_submit", "p50"))
            c_sub = extract_metric_optional(cr, ("cpu_ms", "total_submit", "p50"))
            if b_sub is not None and c_sub is not None:
                base_submit_p50s.append(b_sub)
                cand_submit_p50s.append(c_sub)

            b_rb = extract_metric_optional(br, ("cpu_ms", "readback_wait", "p50"))
            c_rb = extract_metric_optional(cr, ("cpu_ms", "readback_wait", "p50"))
            if b_rb is not None and c_rb is not None:
                base_readback_p50s.append(b_rb)
                cand_readback_p50s.append(c_rb)

            b_gpu = extract_metric_optional(br, ("gpu", "total_pass_ms", "p50"))
            c_gpu = extract_metric_optional(cr, ("gpu", "total_pass_ms", "p50"))
            if b_gpu is not None and c_gpu is not None:
                base_gpu_pass_p50s.append(b_gpu)
                cand_gpu_pass_p50s.append(c_gpu)

            pair_row["baseline_render_frame_p50_ms"] = bf50
            pair_row["candidate_render_frame_p50_ms"] = cf50
            pair_row["render_frame_p50_delta_ms"] = cf50 - bf50
            pair_row["render_frame_p50_pct_delta"] = ((cf50 - bf50) / bf50 * 100.0) if bf50 > 0 else 0.0
            pair_row["baseline_render_frame_p95_ms"] = bf95
            pair_row["candidate_render_frame_p95_ms"] = cf95

        pair_details.append(pair_row)

    sim_summary = paired_metric_summary(base_sim_p50s, cand_sim_p50s)
    if (
        sim_summary["paired_pct_delta_p50"] > thresholds.max_sim_regression_pct
        and sim_summary["paired_delta_p50"] > thresholds.min_delta_ms
    ):
        failures.append(
            f"{name}: simulation p50 regressed by {sim_summary['paired_pct_delta_p50']:+.2f}% "
            f"({sim_summary['paired_delta_p50']:+.3f} ms; baseline {sim_summary['baseline_p50']:.3f} ms, "
            f"candidate {sim_summary['candidate_p50']:.3f} ms; limit {thresholds.max_sim_regression_pct:.2f}% "
            f"and > {thresholds.min_delta_ms:.3f} ms)"
        )

    memory_section: dict[str, Any] = {
        "allocated_bytes_per_tick": (
            paired_metric_summary(base_alloc_p50s, cand_alloc_p50s)
            if len(base_alloc_p50s) == len(baseline_reports)
            else None
        ),
        "process_rss_bytes_end": (
            paired_metric_summary(base_rss_p50s, cand_rss_p50s)
            if len(base_rss_p50s) == len(baseline_reports)
            else None
        ),
    }

    if thresholds.max_alloc_regression_pct is not None:
        alloc_sum = memory_section["allocated_bytes_per_tick"]
        if alloc_sum is None:
            failures.append(
                f"{name}: --max-alloc-regression-pct set but memory.summary.allocated_bytes_per_tick missing"
            )
        elif (
            alloc_sum["paired_pct_delta_p50"] > thresholds.max_alloc_regression_pct
            and alloc_sum["paired_delta_p50"] > thresholds.min_alloc_delta_bytes
        ):
            failures.append(
                f"{name}: allocated_bytes_per_tick p50 regressed by {alloc_sum['paired_pct_delta_p50']:+.2f}% "
                f"({alloc_sum['paired_delta_p50']:+.1f} B/tick; limit {thresholds.max_alloc_regression_pct:.2f}%)"
            )

    render_section: dict[str, Any] | None = None
    if expect_render and len(base_frame_p50s) == len(baseline_reports):
        f50_sum = paired_metric_summary(base_frame_p50s, cand_frame_p50s)
        f95_sum = paired_metric_summary(base_frame_p95s, cand_frame_p95s)
        f99_sum = paired_metric_summary(base_frame_p99s, cand_frame_p99s)
        if (
            f50_sum["paired_pct_delta_p50"] > thresholds.max_render_regression_pct
            and f50_sum["paired_delta_p50"] > thresholds.min_delta_ms
        ):
            failures.append(
                f"{name}: render frame_ms p50 regressed by {f50_sum['paired_pct_delta_p50']:+.2f}% "
                f"({f50_sum['paired_delta_p50']:+.3f} ms; baseline {f50_sum['baseline_p50']:.3f} ms, "
                f"candidate {f50_sum['candidate_p50']:.3f} ms; limit {thresholds.max_render_regression_pct:.2f}%)"
            )
        if (
            f95_sum["paired_pct_delta_p50"] > thresholds.max_render_p95_regression_pct
            and f95_sum["paired_delta_p50"] > thresholds.min_delta_ms
        ):
            failures.append(
                f"{name}: render frame_ms p95 regressed by {f95_sum['paired_pct_delta_p50']:+.2f}% "
                f"({f95_sum['paired_delta_p50']:+.3f} ms; limit {thresholds.max_render_p95_regression_pct:.2f}%)"
            )

        sample_render = candidate_reports[0].get("render") or {}
        gpu_info = sample_render.get("gpu") or {}
        render_section = {
            "width": sample_render.get("width"),
            "height": sample_render.get("height"),
            "adapter": sample_render.get("adapter"),
            "backend": sample_render.get("backend"),
            "msaa_samples": sample_render.get("msaa_samples"),
            "quality": sample_render.get("quality"),
            "material_texture_bytes": sample_render.get("material_texture_bytes"),
            "gpu_timestamps_available": gpu_info.get("available"),
            "gpu_timestamps_reason": gpu_info.get("reason"),
            "frame_ms_p50": f50_sum,
            "frame_ms_p95": f95_sum,
            "frame_ms_p99": f99_sum,
            "cpu_total_submit_ms_p50": (
                paired_metric_summary(base_submit_p50s, cand_submit_p50s)
                if len(base_submit_p50s) == len(baseline_reports)
                else None
            ),
            "cpu_readback_wait_ms_p50": (
                paired_metric_summary(base_readback_p50s, cand_readback_p50s)
                if len(base_readback_p50s) == len(baseline_reports)
                else None
            ),
            "gpu_total_pass_ms_p50": (
                paired_metric_summary(base_gpu_pass_p50s, cand_gpu_pass_p50s)
                if len(base_gpu_pass_p50s) == len(baseline_reports)
                else None
            ),
        }

    first_base = baseline_reports[0]
    first_cand = candidate_reports[0]
    return {
        "name": name,
        "scene": first_cand.get("scene"),
        "seed": first_cand.get("seed"),
        "ticks_per_run": first_cand.get("ticks_per_run"),
        "sample_count_per_pair": first_cand.get("sample_count"),
        "pairs": len(baseline_reports),
        "baseline_engine_version": first_base.get("engine_version"),
        "candidate_engine_version": first_cand.get("engine_version"),
        "baseline_source_sha256": first_base.get("engine_source_sha256"),
        "candidate_source_sha256": first_cand.get("engine_source_sha256"),
        "snapshot_matches": snapshot_matches,
        "baseline_final_snapshot_sha256": first_base.get("final_snapshot_sha256"),
        "candidate_final_snapshot_sha256": first_cand.get("final_snapshot_sha256"),
        "sim_metric_source": sim_metric_source,
        "simulation": {
            "total_ms_p50": sim_summary,
            "script_ms_p50": paired_metric_summary(base_script_p50s, cand_script_p50s),
            "physics_ms_p50": paired_metric_summary(base_physics_p50s, cand_physics_p50s),
            "ticks_per_sec_p50": paired_metric_summary(base_tps_p50s, cand_tps_p50s),
        },
        "memory": memory_section,
        "render": render_section,
        "pair_details": pair_details,
        "passed": len(failures) == 0,
        "failures": failures,
        "warnings": warnings,
    }


def run_kardyn_bench(
    binary: Path,
    workload: WorkloadSpec,
    render: bool,
    width: int,
    height: int,
    no_gpu_timestamps: bool,
    msaa: int | None,
    timeout: int,
) -> dict[str, Any]:
    cmd = [
        str(binary),
        "bench",
        str(workload.scene_path),
        "--warmup",
        str(workload.warmup),
        "--samples",
        str(workload.samples),
    ]
    if workload.replay_path is not None:
        cmd += ["--replay", str(workload.replay_path)]
    if workload.ticks is not None:
        cmd += ["--ticks", str(workload.ticks)]
    if render:
        cmd += ["--render", "--width", str(width), "--height", str(height)]
        if no_gpu_timestamps:
            cmd.append("--no-gpu-timestamps")

    env = {**os.environ, "KARDYN_TELEMETRY": "0"}
    if msaa is not None:
        env["KARDYN_MSAA"] = str(msaa)

    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=env,
        )
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(
            f"`{binary}` bench on {workload.name} timed out after {timeout}s"
        ) from exc
    except OSError as exc:
        raise RuntimeError(f"failed to execute `{binary}`: {exc}") from exc

    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit status {proc.returncode}"
        raise RuntimeError(f"`{binary}` bench on {workload.name} failed: {detail}")
    try:
        return json.loads(proc.stdout)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"`{binary}` bench on {workload.name} returned invalid JSON: {exc}") from exc


def build_workloads(args: argparse.Namespace, temp_dir: Path) -> list[WorkloadSpec]:
    workloads: list[WorkloadSpec] = []
    include_large = args.include_large_scenes or args.suite in ("large", "all")

    if args.workload:
        for raw in args.workload:
            workloads.append(parse_workload_spec(raw, args.ticks, args.warmup, args.samples))
    elif args.suite in ("default", "all"):
        for name, scene_rel, replay_rel in DEFAULT_WORKLOADS:
            scene_path = (REPO_ROOT / scene_rel).resolve()
            replay_path = (REPO_ROOT / replay_rel).resolve() if replay_rel else None
            workloads.append(
                WorkloadSpec(
                    name=name,
                    scene_path=scene_path,
                    replay_path=replay_path,
                    ticks=args.ticks,
                    warmup=args.warmup,
                    samples=args.samples,
                )
            )

    if include_large:
        for mode in ("2d", "3d"):
            scene_file = temp_dir / f"stress-{mode}-{args.large_entities}.toml"
            scene_file.write_text(
                generate_large_scene_toml(mode, args.large_entities),
                encoding="utf-8",
            )
            workloads.append(
                WorkloadSpec(
                    name=f"large-{mode}-{args.large_entities}",
                    scene_path=scene_file,
                    replay_path=None,
                    ticks=args.large_ticks,
                    warmup=args.large_warmup,
                    samples=args.large_samples,
                    expected_entities=args.large_entities,
                    large_mode=mode,
                )
            )

    if not workloads:
        raise ValueError("no workloads selected; specify --suite or --workload")
    return workloads


def format_compare_markdown(report: dict[str, Any]) -> str:
    lines = [
        "# Kardyn paired performance gate report",
        "",
        f"- Status: {'PASS' if report['passed'] else 'FAIL'}",
        f"- Host: `{report['host']['system']} {report['host']['machine']}`",
        f"- Mode: {'sim + render' if report['config']['render'] else 'sim only'}",
        f"- Pairs per workload: {report['config']['pairs']} (interleaved AB / BA)",
        f"- Sim threshold: +{report['thresholds']['max_sim_regression_pct']:.1f}% (noise floor {report['thresholds']['min_delta_ms']:.2f} ms)",
        "",
        "| Workload | Ticks | Base sim p50 (ms) | Cand sim p50 (ms) | Paired delta | Render p50 (ms) | Render delta | Snapshot | Result |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |",
    ]
    for row in report["workloads"]:
        sim = row["simulation"]["total_ms_p50"]
        ren = row.get("render")
        if ren and ren.get("frame_ms_p50"):
            rf = ren["frame_ms_p50"]
            ren_cell = f"{rf['baseline_p50']:.2f} / {rf['candidate_p50']:.2f}"
            ren_delta = f"{rf['paired_pct_delta_p50']:+.2f}%"
        else:
            ren_cell = "n/a"
            ren_delta = "n/a"
        lines.append(
            f"| {row['name']} | {row['ticks_per_run']} | {sim['baseline_p50']:.3f} | "
            f"{sim['candidate_p50']:.3f} | {sim['paired_pct_delta_p50']:+.2f}% ({sim['paired_delta_p50']:+.3f} ms) | "
            f"{ren_cell} | {ren_delta} | {'match' if row['snapshot_matches'] else 'diff'} | "
            f"{'PASS' if row['passed'] else 'FAIL'} |"
        )
    if report["failures"]:
        lines += ["", "## Failures", ""]
        for fail in report["failures"]:
            lines.append(f"- {fail}")
    return "\n".join(lines) + "\n"


def format_soak_markdown(verdict: dict[str, Any]) -> str:
    soak = verdict["soak_report"]
    lines = [
        "# Kardyn continuous soak gate report",
        "",
        f"- Status: {'PASS' if verdict['passed'] else 'FAIL'}",
        f"- Engine version: `{soak.get('engine_version')}`",
        "",
        "| Mode | Ticks (warmup) | Transitions | Collisions | Pool reused | Sim ticks/s | RSS growth (KiB) | RSS slope (KiB/10k) | Rust live growth (KiB) | Result |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    for mode, passed in zip(soak.get("modes", []), verdict["mode_passed"], strict=True):
        mem = mode["memory"]
        rss = mem.get("process_rss")
        rss_growth = f"{rss['growth_kib']:+.1f}" if rss else "n/a"
        rss_slope = f"{rss['slope_kib_per_10k_ticks']:+.2f}" if rss else "n/a"
        rust_growth = f"{mem['rust_heap_live']['growth_kib']:+.2f}"
        lc = mode["lifecycle"]
        lines.append(
            f"| {mode['mode']} | {mode['ticks']} ({mode['warmup_ticks']}) | {lc['transitions']} | "
            f"{lc['total_collisions']} | {lc['pool_reused']} | {mode['timing']['measured_ticks_per_sec']:.0f} | "
            f"{rss_growth} | {rss_slope} | {rust_growth} | {'PASS' if passed else 'FAIL'} |"
        )
    if verdict["failures"]:
        lines += ["", "## Failures", ""]
        for fail in verdict["failures"]:
            lines.append(f"- {fail}")
    return "\n".join(lines) + "\n"


def emit_outputs(
    payload: dict[str, Any],
    markdown_text: str,
    json_out: Path | None,
    markdown_out: Path | None,
    quiet: bool,
) -> None:
    text = json.dumps(payload, indent=2)
    if json_out is not None:
        json_out.parent.mkdir(parents=True, exist_ok=True)
        json_out.write_text(text + "\n", encoding="utf-8")
    if markdown_out is not None:
        markdown_out.parent.mkdir(parents=True, exist_ok=True)
        markdown_out.write_text(markdown_text, encoding="utf-8")
    print(text)
    if not quiet:
        sys.stderr.write(markdown_text)


def host_metadata() -> dict[str, Any]:
    return {
        "system": platform.system(),
        "release": platform.release(),
        "machine": platform.machine(),
        "python": platform.python_version(),
        "cpu_count": os.cpu_count(),
    }


def cmd_compare(args: argparse.Namespace) -> int:
    baseline_bin = args.baseline_bin.resolve()
    candidate_bin = args.candidate_bin.resolve()
    for label, path in (("baseline", baseline_bin), ("candidate", candidate_bin)):
        if not path.is_file():
            raise SystemExit(f"{label} binary not found: {path}")

    thresholds = GateThresholds(
        max_sim_regression_pct=args.max_sim_regression_pct,
        max_render_regression_pct=args.max_render_regression_pct,
        max_render_p95_regression_pct=args.max_render_p95_regression_pct,
        max_alloc_regression_pct=args.max_alloc_regression_pct,
        min_delta_ms=args.min_delta_ms,
        min_alloc_delta_bytes=args.min_alloc_delta_bytes,
        allow_snapshot_diff=args.allow_snapshot_diff,
    )

    workload_results: list[dict[str, Any]] = []
    all_failures: list[str] = []

    with tempfile.TemporaryDirectory(prefix="kardyn-perf-gate-") as tmp:
        workloads = build_workloads(args, Path(tmp))
        for wl in workloads:
            baseline_reports: list[dict[str, Any]] = []
            candidate_reports: list[dict[str, Any]] = []
            for pair_idx in range(args.pairs):
                # Interleave AB then BA on the same machine to cancel monotonic thermal drift.
                run_candidate_first = (pair_idx % 2) == 1
                if run_candidate_first:
                    cand_rep = run_kardyn_bench(
                        candidate_bin,
                        wl,
                        render=args.render,
                        width=args.width,
                        height=args.height,
                        no_gpu_timestamps=args.no_gpu_timestamps,
                        msaa=args.msaa,
                        timeout=args.timeout,
                    )
                    base_rep = run_kardyn_bench(
                        baseline_bin,
                        wl,
                        render=args.render,
                        width=args.width,
                        height=args.height,
                        no_gpu_timestamps=args.no_gpu_timestamps,
                        msaa=args.msaa,
                        timeout=args.timeout,
                    )
                else:
                    base_rep = run_kardyn_bench(
                        baseline_bin,
                        wl,
                        render=args.render,
                        width=args.width,
                        height=args.height,
                        no_gpu_timestamps=args.no_gpu_timestamps,
                        msaa=args.msaa,
                        timeout=args.timeout,
                    )
                    cand_rep = run_kardyn_bench(
                        candidate_bin,
                        wl,
                        render=args.render,
                        width=args.width,
                        height=args.height,
                        no_gpu_timestamps=args.no_gpu_timestamps,
                        msaa=args.msaa,
                        timeout=args.timeout,
                    )
                baseline_reports.append(base_rep)
                candidate_reports.append(cand_rep)

            evaluated = evaluate_paired_reports(
                name=wl.name,
                baseline_reports=baseline_reports,
                candidate_reports=candidate_reports,
                thresholds=thresholds,
                expect_render=args.render,
                expected_ticks=wl.ticks,
                expected_samples=wl.samples,
                expected_entities=wl.expected_entities,
            )
            workload_results.append(evaluated)
            all_failures.extend(evaluated["failures"])

    report = {
        "schema_version": 1,
        "command": "compare",
        "host": host_metadata(),
        "config": {
            "baseline_bin": str(baseline_bin),
            "candidate_bin": str(candidate_bin),
            "suite": args.suite,
            "include_large_scenes": args.include_large_scenes or args.suite in ("large", "all"),
            "pairs": args.pairs,
            "pairing_order": "interleaved_ab_ba",
            "warmup": args.warmup,
            "samples": args.samples,
            "ticks": args.ticks,
            "large_entities": args.large_entities,
            "large_ticks": args.large_ticks,
            "large_samples": args.large_samples,
            "render": args.render,
            "width": args.width if args.render else None,
            "height": args.height if args.render else None,
            "no_gpu_timestamps": args.no_gpu_timestamps if args.render else None,
            "msaa": args.msaa,
        },
        "thresholds": {
            "max_sim_regression_pct": thresholds.max_sim_regression_pct,
            "max_render_regression_pct": thresholds.max_render_regression_pct,
            "max_render_p95_regression_pct": thresholds.max_render_p95_regression_pct,
            "max_alloc_regression_pct": thresholds.max_alloc_regression_pct,
            "min_delta_ms": thresholds.min_delta_ms,
            "min_alloc_delta_bytes": thresholds.min_alloc_delta_bytes,
            "allow_snapshot_diff": thresholds.allow_snapshot_diff,
        },
        "workloads": workload_results,
        "passed": len(all_failures) == 0,
        "failures": all_failures,
    }
    emit_outputs(
        report,
        format_compare_markdown(report),
        args.json_out,
        args.markdown_out,
        args.quiet,
    )
    return 0 if report["passed"] else 1


def cmd_evaluate(args: argparse.Namespace) -> int:
    if len(args.baseline) != len(args.candidate):
        raise SystemExit("--baseline and --candidate must be supplied the same number of times")

    baseline_reports = [json.loads(p.read_text(encoding="utf-8")) for p in args.baseline]
    candidate_reports = [json.loads(p.read_text(encoding="utf-8")) for p in args.candidate]
    expect_render = args.render or any(r.get("render") is not None for r in baseline_reports + candidate_reports)
    thresholds = GateThresholds(
        max_sim_regression_pct=args.max_sim_regression_pct,
        max_render_regression_pct=args.max_render_regression_pct,
        max_render_p95_regression_pct=args.max_render_p95_regression_pct,
        max_alloc_regression_pct=args.max_alloc_regression_pct,
        min_delta_ms=args.min_delta_ms,
        min_alloc_delta_bytes=args.min_alloc_delta_bytes,
        allow_snapshot_diff=args.allow_snapshot_diff,
    )
    evaluated = evaluate_paired_reports(
        name=args.name,
        baseline_reports=baseline_reports,
        candidate_reports=candidate_reports,
        thresholds=thresholds,
        expect_render=expect_render,
    )
    report = {
        "schema_version": 1,
        "command": "evaluate",
        "host": host_metadata(),
        "config": {
            "baseline_files": [str(p) for p in args.baseline],
            "candidate_files": [str(p) for p in args.candidate],
            "pairs": len(baseline_reports),
            "render": expect_render,
        },
        "thresholds": {
            "max_sim_regression_pct": thresholds.max_sim_regression_pct,
            "max_render_regression_pct": thresholds.max_render_regression_pct,
            "max_render_p95_regression_pct": thresholds.max_render_p95_regression_pct,
            "max_alloc_regression_pct": thresholds.max_alloc_regression_pct,
            "min_delta_ms": thresholds.min_delta_ms,
            "min_alloc_delta_bytes": thresholds.min_alloc_delta_bytes,
            "allow_snapshot_diff": thresholds.allow_snapshot_diff,
        },
        "workloads": [evaluated],
        "passed": evaluated["passed"],
        "failures": evaluated["failures"],
    }
    emit_outputs(
        report,
        format_compare_markdown(report),
        args.json_out,
        args.markdown_out,
        args.quiet,
    )
    return 0 if report["passed"] else 1


def evaluate_soak_report(
    soak_report: dict[str, Any],
    max_throughput_drop_pct: float | None = None,
) -> dict[str, Any]:
    failures: list[str] = list(soak_report.get("failures") or [])
    if soak_report.get("schema_version") != 1:
        failures.append(f"unexpected soak schema_version: {soak_report.get('schema_version')!r}")
    mode_passed: list[bool] = []
    modes = soak_report.get("modes")
    if not isinstance(modes, list) or not modes:
        failures.append("soak report has no executed modes")
    else:
        for mode in modes:
            start = len(failures)
            label = mode.get("mode", "unknown")
            if mode.get("passed") is not True:
                failures.extend(mode.get("failures") or [f"{label}: native soak did not pass"])
            samples = mode.get("samples") or []
            if len(samples) < 2:
                failures.append(f"{label}: expected at least 2 post-warmup samples, got {len(samples)}")
            lc = mode.get("lifecycle") or {}
            if lc.get("transitions", 0) < 1:
                failures.append(f"{label}: expected scene transitions during soak")
            if lc.get("total_collisions", 0) < 1:
                failures.append(f"{label}: expected real physics collisions during soak")
            if lc.get("pool_acquires", 0) < 1 or lc.get("pool_releases", 0) < 1:
                failures.append(f"{label}: expected real entity pool churn during soak")
            if max_throughput_drop_pct is not None:
                drift = (mode.get("timing") or {}).get("throughput_drift_pct")
                if type(drift) not in (int, float) or not math.isfinite(drift):
                    failures.append(f"{label}: missing or invalid throughput drift")
                elif drift < -abs(max_throughput_drop_pct):
                    failures.append(
                        f"{label}: second-half throughput dropped by {-drift:.2f}% "
                        f"(limit {abs(max_throughput_drop_pct):.2f}%)"
                    )
            mode_passed.append(len(failures) == start)

    deduped = list(dict.fromkeys(failures))
    return {
        "schema_version": 1,
        "command": "soak",
        "host": host_metadata(),
        "passed": len(deduped) == 0 and bool(soak_report.get("passed", False)),
        "failures": deduped,
        "mode_passed": mode_passed,
        "soak_report": soak_report,
    }


def cmd_soak(args: argparse.Namespace) -> int:
    soak_args = [
        "--mode",
        args.mode,
        "--ticks",
        str(args.ticks),
        "--warmup-ticks",
        str(args.warmup_ticks),
        "--sample-interval",
        str(args.sample_interval),
        "--scene-period",
        str(args.scene_period),
    ]
    if args.max_rss_growth_kib is not None:
        soak_args += ["--max-rss-growth-kib", str(args.max_rss_growth_kib)]
    if args.max_rss_slope_kib_per_10k is not None:
        soak_args += ["--max-rss-slope-kib-per-10k", str(args.max_rss_slope_kib_per_10k)]
    if args.max_rust_heap_growth_kib is not None:
        soak_args += ["--max-rust-heap-growth-kib", str(args.max_rust_heap_growth_kib)]
    if args.max_rust_heap_slope_kib_per_10k is not None:
        soak_args += ["--max-rust-heap-slope-kib-per-10k", str(args.max_rust_heap_slope_kib_per_10k)]

    if args.soak_bin is not None:
        soak_bin = args.soak_bin.resolve()
        if not soak_bin.is_file():
            raise SystemExit(f"soak binary not found: {soak_bin}")
        cmd = [str(soak_bin), *soak_args]
    else:
        cmd = [
            "cargo",
            "run",
            "--locked",
            "-p",
            "kardyn-runtime",
            "--release",
            "--example",
            "scene_soak",
            "--",
            *soak_args,
        ]

    env = {
        **os.environ,
        "KARDYN_TELEMETRY": "0",
        "CARGO_BUILD_JOBS": str(args.cargo_build_jobs),
    }

    try:
        proc = subprocess.run(
            cmd,
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
            timeout=args.timeout,
            env=env,
        )
    except subprocess.TimeoutExpired as exc:
        raise SystemExit(f"soak command timed out after {args.timeout}s") from exc
    except OSError as exc:
        raise SystemExit(f"failed to execute soak command: {exc}") from exc

    if not proc.stdout.strip():
        detail = proc.stderr.strip() or f"exit status {proc.returncode}"
        raise SystemExit(f"soak command produced no JSON output: {detail}")

    try:
        soak_report = json.loads(proc.stdout)
    except json.JSONDecodeError as exc:
        raise SystemExit(f"soak command returned invalid JSON: {exc}\n{proc.stderr}") from exc

    verdict = evaluate_soak_report(
        soak_report,
        max_throughput_drop_pct=args.max_throughput_drop_pct,
    )
    if proc.returncode != 0 and verdict["passed"]:
        verdict["passed"] = False
        verdict["failures"].append(f"soak process exited with status {proc.returncode}")

    emit_outputs(
        verdict,
        format_soak_markdown(verdict),
        args.json_out,
        args.markdown_out,
        args.quiet,
    )
    return 0 if verdict["passed"] else 1


def add_threshold_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--max-sim-regression-pct",
        type=float,
        default=10.0,
        help="Fail if paired median pure simulation p50 slows by more than this %% (default 10.0)",
    )
    parser.add_argument(
        "--max-render-regression-pct",
        type=float,
        default=10.0,
        help="Fail if paired median render frame_ms p50 slows by more than this %% (default 10.0)",
    )
    parser.add_argument(
        "--max-render-p95-regression-pct",
        type=float,
        default=15.0,
        help="Fail if paired median render frame_ms p95 slows by more than this %% (default 15.0)",
    )
    parser.add_argument(
        "--max-alloc-regression-pct",
        type=float,
        default=None,
        help="Optional gate on paired median allocated_bytes_per_tick p50 growth %%",
    )
    parser.add_argument(
        "--min-delta-ms",
        type=float,
        default=0.25,
        help="Minimum absolute slowdown in ms required before a %% timing regression fails (default 0.25)",
    )
    parser.add_argument(
        "--min-alloc-delta-bytes",
        type=float,
        default=64.0,
        help="Minimum absolute bytes/tick increase before an allocation %% regression fails (default 64.0)",
    )
    parser.add_argument(
        "--allow-snapshot-diff",
        action="store_true",
        help="Warn instead of failing when baseline and candidate final_snapshot_sha256 differ",
    )


def add_output_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--json-out", type=Path, default=None, help="Write JSON verdict to file")
    parser.add_argument("--markdown-out", type=Path, default=None, help="Write Markdown table to file")
    parser.add_argument("--quiet", action="store_true", help="Suppress Markdown summary on stderr")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    sub = parser.add_subparsers(dest="command", required=True)

    cmp_p = sub.add_parser(
        "compare",
        help="Run paired interleaved baseline vs candidate kardyn bench comparisons on the same machine",
    )
    cmp_p.add_argument("--baseline-bin", type=Path, required=True, help="Baseline kardyn executable")
    cmp_p.add_argument("--candidate-bin", type=Path, required=True, help="Candidate kardyn executable")
    cmp_p.add_argument(
        "--suite",
        choices=("default", "large", "all"),
        default="default",
        help="Built-in workload suite (default: default)",
    )
    cmp_p.add_argument(
        "--workload",
        action="append",
        default=[],
        help="Custom workload `[name=]scene.toml[:replay.json|:none]` (repeatable; overrides --suite)",
    )
    cmp_p.add_argument(
        "--include-large-scenes",
        action="store_true",
        help="Append generated 2D and 3D large-scene stress workloads",
    )
    cmp_p.add_argument("--pairs", type=int, default=3, help="Interleaved A/B pairs per workload (default 3)")
    cmp_p.add_argument("--warmup", type=int, default=1, help="Warmup runs per bench invocation (default 1)")
    cmp_p.add_argument("--samples", type=int, default=5, help="Measured samples per bench invocation (default 5)")
    cmp_p.add_argument("--ticks", type=int, default=None, help="Optional tick override for standard workloads")
    cmp_p.add_argument("--large-entities", type=int, default=4096, help="Entity count for large scenes (default 4096)")
    cmp_p.add_argument("--large-ticks", type=int, default=30, help="Ticks per run for large scenes (default 30)")
    cmp_p.add_argument("--large-samples", type=int, default=3, help="Samples per pair for large scenes (default 3)")
    cmp_p.add_argument("--large-warmup", type=int, default=1, help="Warmup runs for large scenes (default 1)")
    cmp_p.add_argument("--render", action="store_true", help="Include offscreen render frame timings")
    cmp_p.add_argument("--width", type=int, default=640, help="Offscreen render width (default 640)")
    cmp_p.add_argument("--height", type=int, default=360, help="Offscreen render height (default 360)")
    cmp_p.add_argument("--no-gpu-timestamps", action="store_true", help="Disable GPU timestamps during --render")
    cmp_p.add_argument("--msaa", type=int, default=None, help="Pin KARDYN_MSAA identically for both binaries")
    cmp_p.add_argument("--timeout", type=int, default=300, help="Per-invocation timeout in seconds (default 300)")
    add_threshold_args(cmp_p)
    add_output_args(cmp_p)

    eval_p = sub.add_parser(
        "evaluate",
        help="Evaluate saved baseline vs candidate kardyn bench JSON reports offline",
    )
    eval_p.add_argument("--name", default="custom", help="Workload label for the report")
    eval_p.add_argument("--baseline", type=Path, action="append", required=True, help="Baseline report JSON (repeatable)")
    eval_p.add_argument("--candidate", type=Path, action="append", required=True, help="Candidate report JSON (repeatable)")
    eval_p.add_argument("--render", action="store_true", help="Require render distributions in reports")
    add_threshold_args(eval_p)
    add_output_args(eval_p)

    soak_p = sub.add_parser(
        "soak",
        help="Run and gate the Rust continuous 2D/3D engine soak example",
    )
    soak_p.add_argument("--soak-bin", type=Path, default=None, help="Prebuilt soak example binary (default builds via cargo)")
    soak_p.add_argument("--mode", choices=("both", "2d", "3d"), default="both", help="Modes to soak (default both)")
    soak_p.add_argument("--ticks", type=int, default=10_000, help="Total continuous ticks per mode (default 10000)")
    soak_p.add_argument("--warmup-ticks", type=int, default=2_000, help="Warmup ticks excluded from growth (default 2000)")
    soak_p.add_argument("--sample-interval", type=int, default=500, help="Ticks between memory samples (default 500)")
    soak_p.add_argument("--scene-period", type=int, default=500, help="Ticks between scene transitions (default 500)")
    soak_p.add_argument("--max-rss-growth-kib", type=int, default=None, help="Max allowed post-warmup RSS growth in KiB")
    soak_p.add_argument("--max-rss-slope-kib-per-10k", type=float, default=None, help="Max allowed RSS slope in KiB/10k ticks")
    soak_p.add_argument("--max-rust-heap-growth-kib", type=int, default=None, help="Max allowed Rust live heap growth in KiB")
    soak_p.add_argument("--max-rust-heap-slope-kib-per-10k", type=float, default=None, help="Max allowed Rust heap slope in KiB/10k ticks")
    soak_p.add_argument("--max-throughput-drop-pct", type=float, default=None, help="Optional max allowed second-half throughput drop %%")
    soak_p.add_argument("--cargo-build-jobs", type=int, default=4, help="CARGO_BUILD_JOBS when invoking cargo (default 4)")
    soak_p.add_argument("--timeout", type=int, default=600, help="Timeout in seconds (default 600)")
    add_output_args(soak_p)

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.command == "compare":
        if not 1 <= args.pairs <= 50:
            parser.error("--pairs must be in 1..50")
        if not 1 <= args.large_entities <= 32768:
            parser.error("--large-entities must be in 1..32768")
        if not 1 <= args.large_ticks <= 3600:
            parser.error("--large-ticks must be in 1..3600")
        if not 1 <= args.large_samples <= 100:
            parser.error("--large-samples must be in 1..100")
        if args.min_delta_ms < 0:
            parser.error("--min-delta-ms must be >= 0")
        return cmd_compare(args)
    if args.command == "evaluate":
        if args.min_delta_ms < 0:
            parser.error("--min-delta-ms must be >= 0")
        return cmd_evaluate(args)
    if args.command == "soak":
        if args.ticks < 20:
            parser.error("--ticks must be >= 20")
        if args.warmup_ticks >= args.ticks:
            parser.error("--warmup-ticks must be less than --ticks")
        if args.sample_interval < 1:
            parser.error("--sample-interval must be >= 1")
        if args.scene_period < 10:
            parser.error("--scene-period must be >= 10")
        return cmd_soak(args)
    parser.error(f"unknown command: {args.command}")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
