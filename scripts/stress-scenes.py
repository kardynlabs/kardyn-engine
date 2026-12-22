#!/usr/bin/env python3
"""Generate bounded native 2D and 3D workloads and check the benchmark reports."""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import tempfile


def scene(mode, count):
    width = math.ceil(math.sqrt(count))
    camera = (
        f"position = [0,0,10]\ntarget = [0,0,0]\northo_height = {width + 2}"
        if mode == "2d" else
        f"position = [0,{width},{width * 0.7}]\ntarget = [0,0,0]\nfov_deg = 65"
    )
    lines = [f'''[scene]
name = "stress-{mode}-{count}"
seed = 1500
mode = "{mode}"
gravity = [0,0,0]
[camera]
{camera}
''']
    for index in range(count):
        x = index % width - (width - 1) / 2
        row = index // width - (width - 1) / 2
        position = [x, row, 0] if mode == "2d" else [x, 0, row]
        lines.append(f'''[[entities]]
name = "block-{index}"
transform = {{ position = {position} }}
render = {{ primitive = "box", size = [0.35,0.35,0.35], color = [0.18,0.65,0.94,1] }}''')
        if index % 8 == 0:
            lines.append('body = { body_type = "dynamic", angular_velocity = [0,0,1.2] }')
            lines.append('collider = { shape = "box", half_extents = [0.35,0.35,0.35] }')
    return "\n".join(lines) + "\n"


def exercise(opts, mode, directory):
    path = directory / f"{mode}.toml"
    path.write_text(scene(mode, opts.entities), encoding="utf-8")
    args = [opts.bin, "bench", str(path), "--seed", "1500", "--ticks", str(opts.ticks),
            "--samples", str(opts.samples), "--warmup", "1"]
    if opts.render:
        args += ["--render", "--width", "640", "--height", "360"]
    try:
        result = subprocess.run(args, capture_output=True, text=True, timeout=opts.timeout,
                                env={**os.environ, "KARDYN_TELEMETRY": "0"})
    except subprocess.TimeoutExpired:
        raise SystemExit(f"{mode} benchmark exceeded {opts.timeout} seconds") from None
    except OSError as error:
        raise SystemExit(f"Could not start {opts.bin}: {error}") from None
    if result.returncode:
        raise SystemExit(result.stderr or f"{mode} benchmark failed")
    try:
        report = json.loads(result.stdout)
    except json.JSONDecodeError:
        raise SystemExit(f"{mode} benchmark returned invalid JSON") from None
    if (not report["verification"]["deterministic"]
            or report["verification"]["ticks_checked"] != opts.ticks
            or len(report["samples"]) != opts.samples
            or any(row["entity_count"] != opts.entities for row in report["samples"])):
        raise SystemExit(f"{mode} benchmark did not finish the requested workload")
    if opts.render and report["render"]["frame_ms"]["count"] != opts.ticks * opts.samples:
        raise SystemExit(f"{mode} incomplete frame count")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", default="kardyn", help="Path to a release executable")
    parser.add_argument("--render", action="store_true", help="Render and read back each frame")
    options = [("entities", 4096, 32768), ("ticks", 30, 3600),
               ("samples", 3, 100), ("timeout", 300, 3600)]
    for option, default, limit in options:
        parser.add_argument(f"--{option}", type=int, default=default,
                            help=f"1 to {limit}, default {default}")
    opts = parser.parse_args()
    for option, _, limit in options:
        if not 1 <= getattr(opts, option) <= limit:
            parser.error(f"--{option} must be in 1..{limit}")
    with tempfile.TemporaryDirectory(prefix="kardyn-stress-") as folder:
        reports = {mode: exercise(opts, mode, Path(folder)) for mode in ("2d", "3d")}
    print(json.dumps(reports, indent=2))


if __name__ == "__main__":
    main()
