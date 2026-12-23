"""Run a dedicated server and two native clients with one impaired loopback link."""

import argparse
import heapq
import json
from pathlib import Path
import select
import socket
import subprocess
import time


def race(app, relay, processes):
    def launch(*args):
        child = subprocess.Popen([app, *args], stdout=subprocess.PIPE, text=True)
        processes.append(child)
        return child

    server = launch("server", "127.0.0.1:0")
    banner = server.stdout.readline().strip()
    if not banner.startswith("Sparkshift server listening on 127.0.0.1:"):
        raise RuntimeError(f"Server failed to start: {banner}")
    address = banner.split()[-1]
    endpoint = ("127.0.0.1", int(address.split(":")[-1]))
    relay.bind(("127.0.0.1", 0))
    direct = launch("bot", address, "--once")
    delayed = launch("bot", f"127.0.0.1:{relay.getsockname()[1]}", "--once")
    deadline = time.monotonic() + 90
    client = None
    packets = dropped = 0
    queue = []
    while direct.poll() is None or delayed.poll() is None:
        if time.monotonic() >= deadline or server.poll() is not None:
            raise RuntimeError("Match timed out or server stopped")
        if select.select([relay], [], [], 0.003)[0]:
            data, peer = relay.recvfrom(2048)
            if client is None and peer != endpoint:
                client = peer
            if peer not in (endpoint, client):
                continue
            target = client if peer == endpoint else endpoint
            packets += 1
            if packets % 5 == 0:
                dropped += 1
            else:
                delay = 0.035 + (packets % 4) * 0.012
                heapq.heappush(queue, (time.monotonic() + delay, target, data))
        while queue and queue[0][0] <= time.monotonic():
            _, target, data = heapq.heappop(queue)
            relay.sendto(data, target)

    if direct.returncode or delayed.returncode:
        raise RuntimeError("A bot failed")
    results = [json.load(child.stdout) for child in (direct, delayed)]
    scores = results[0]["scores"]
    if (
        dropped == 0
        or {r["player"] for r in results} != {0, 1}
        or scores != results[1]["scores"]
        or sum(scores) != 162
        or min(scores) <= 0
    ):
        raise RuntimeError(f"Invalid final state: {results}")
    stats = [r["network"] for r in results]
    if any(s["snapshots"] == 0 or s["ack_delay"] is None for s in stats):
        raise RuntimeError(f"Missing network measurements: {stats}")
    print(json.dumps(dict(scores=scores, packets=packets, dropped=dropped, network=stats)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    children = []
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            race(parser.parse_args().binary.resolve(), sock, children)
    finally:
        for process in reversed(children):
            if process.poll() is None:
                process.terminate()
            process.wait()
