"""Launch a built game on a temporary iPhone simulator and verify presentation."""

import argparse
import json
from pathlib import Path
import plistlib
import re
import subprocess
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


def prepare_simulator():
    device, runtime = choose_device(json.loads(simctl("list", "devices", "available", "-j"))["devices"])
    udid = simctl("create", f"Kardyn-{uuid.uuid4()}", device, runtime)
    try:
        # Start booting asynchronously in CoreSimulatorService while the app builds.
        subprocess.run(["xcrun", "simctl", "boot", udid], check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
    except subprocess.TimeoutExpired:
        pass
    return udid


def verify(app, results, udid=None):
    bundle = plistlib.loads((app / "Info.plist").read_bytes())["CFBundleIdentifier"]
    results.mkdir(parents=True, exist_ok=True)
    log = results / "game.log"
    if not udid:
        device, runtime = choose_device(json.loads(simctl("list", "devices", "available", "-j"))["devices"])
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
        # Only remove the disposable simulator created for this verification run.
        try:
            subprocess.run(["xcrun", "simctl", "shutdown", udid], check=False, timeout=90)
        finally:
            simctl("delete", udid)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Verify a Kardyn iOS app on a disposable iPhone simulator.")
    parser.add_argument("--prepare", action="store_true", help="Create and start booting a disposable simulator, then print its UDID.")
    parser.add_argument("--udid", help="Reuse a disposable simulator UDID created by --prepare.")
    parser.add_argument("app", nargs="?", type=Path, help="Path to Kardyn.app")
    parser.add_argument("results", nargs="?", type=Path, help="Directory for simulator logs and screenshot")
    args = parser.parse_args(argv)
    if args.prepare:
        if args.app or args.results or args.udid:
            parser.error("--prepare does not accept positional arguments or --udid")
        print(prepare_simulator())
        return
    if not args.app or not args.results:
        parser.error("Usage: check-ios-simulator.py [--udid UDID] Kardyn.app result-directory")
    verify(args.app, args.results, udid=args.udid)


if __name__ == "__main__":
    main()
