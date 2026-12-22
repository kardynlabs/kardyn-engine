# Large-scene checks

Use a release build and Python 3.9 or later. Run from the project root or the extracted desktop archive. On Windows, substitute `.\kardyn.exe` for `./kardyn`.

```sh
python3 scripts/stress-scenes.py --bin ./kardyn > simulation.json
python3 scripts/stress-scenes.py --bin ./kardyn --render > frames.json
```

Each invocation creates two temporary scene files. The default workload places 4,096 boxes in each scene. One in eight rotates on a dynamic body with no gravity. A 2D orthographic camera and a 3D perspective camera frame the grids. No imported assets are required. This tests scene traversal, batching, snapshot comparison and physics updates. Asset streaming and contact-heavy gameplay need separate workloads.

The script runs `kardyn bench` once per scene. Each benchmark verifies deterministic snapshots, warms up for one run and measures three runs of 30 ticks. `--render` submits and reads back a 640 by 360 frame for every tick. The report contains 90 measured frames per mode with the defaults. The two reports are under the JSON keys `2d` and `3d`. See [the benchmark guide](README.md) for timing boundaries.

Set `--entities`, `--ticks` or `--samples` to vary the workload. `--timeout` limits each child process in seconds and defaults to 300. Use smaller counts on low-memory machines. A missing entity, incomplete run, engine error or failed determinism check stops the script with a nonzero exit status.

For a comparison, keep the machine, build settings and workload fixed. Record the adapter, driver, render scale and MSAA. Check the final snapshot digests before comparing frame times. A change in gameplay should be understood before interpreting any timing difference. Compare multiple runs under similar thermal conditions.
