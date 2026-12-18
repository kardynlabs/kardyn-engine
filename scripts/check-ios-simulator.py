"""Launch a built game on a temporary iPhone simulator and verify presentation."""

import json
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import time
import uuid


def simctl(*args, timeout=120):
    return subprocess.check_output(["xcrun", "simctl", *args], text=True, timeout=timeout).strip()


def choose_device(devices):
    choices = []
    for runtime, phones in devices.items():
        version = re.fullmatch(r"com\.apple\.CoreSimulator\.SimRuntime\.iOS-([0-9-]+)", runtime)
        if not version:
            continue
        numbers = tuple(int(part) for part in version[1].split("-"))
        for phone in phones:
            device = phone.get("deviceTypeIdentifier", "")
            if numbers >= (16,) and phone.get("isAvailable") and ".iPhone-" in device:
                choices.append((numbers, device, runtime))
    if not choices:
        raise RuntimeError("Install an iOS 16 or newer iPhone simulator runtime in Xcode")
    _, device, runtime = max(choices)
    return device, runtime


def advancing(output):
    # Require two consecutive five-second measurements on the same attachment.
    if "Kardyn Metal viewport" not in output:
        return False
    current = output.rsplit("Kardyn Metal viewport", 1)[1]
    windows = re.findall(r"Kardyn tick (\d+) fps ([0-9.]+) maxGapMs ([0-9.]+)\s", current)
    if len(windows) < 2:
        return False
    a, b = windows[-2:]
    return (0 < int(a[0]) < int(b[0])
            and all(float(fps) > 0 and float(gap) > 0 for _, fps, gap in (a, b)))


def verify(app, results):
    bundle = plistlib.loads((app / "Info.plist").read_bytes())["CFBundleIdentifier"]
    device, runtime = choose_device(json.loads(simctl("list", "devices", "available", "-j"))["devices"])
    results.mkdir(parents=True, exist_ok=True)
    log = results / "game.log"
    udid = simctl("create", f"Kardyn-{uuid.uuid4()}", device, runtime)
    try:
        simctl("bootstatus", udid, "-b", timeout=300)
        simctl("install", udid, str(app.resolve()))
        with log.open("wb") as stream:
            proc = subprocess.Popen(
                ["xcrun", "simctl", "launch", "--console-pty", udid, bundle],
                stdout=stream, stderr=subprocess.STDOUT,
            )
            try:
                deadline = time.monotonic() + 90
                while proc.poll() is None and time.monotonic() < deadline:
                    output = log.read_text(errors="replace")
                    if advancing(output):
                        simctl("io", udid, "screenshot", str((results / "game.png").resolve()))
                        for line in output.splitlines():
                            if line.startswith("Kardyn "):
                                print(line)
                        return
                    time.sleep(1)
                raise RuntimeError("No advancing Metal frames\n" + log.read_text(errors="replace")[-3000:])
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
    finally:
        # Only remove the disposable simulator created by this invocation.
        try:
            subprocess.run(["xcrun", "simctl", "shutdown", udid], check=False, timeout=90)
        finally:
            simctl("delete", udid)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Usage: check-ios-simulator.py Kardyn.app result-directory")
    verify(Path(sys.argv[1]), Path(sys.argv[2]))
