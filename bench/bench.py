#!/usr/bin/env python3
"""Where do ccblip's ~3 ms go? Run after `cargo build --release`.

Compares spawning an empty system binary, ccblip on invalid input (startup cost
only), and a full render. The gap between the last two is the cost of rendering.
"""
import json, os, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release", "ccblip")
N = int(sys.argv[1]) if len(sys.argv) > 1 else 500

now = int(time.time())
FIXTURE = json.dumps({
    "model": {"display_name": "Opus 5.5"},
    "effort": {"level": "high"},
    "workspace": {"current_dir": ROOT},
    "context_window": {"used_percentage": 23.4},
    "cost": {"total_cost_usd": 1.42, "total_lines_added": 120, "total_lines_removed": 34},
    "rate_limits": {
        "five_hour": {"used_percentage": 34, "resets_at": now + 8040},
        "seven_day": {"used_percentage": 39, "resets_at": now + 399900},
    },
}).encode()


def bench(cmd, stdin):
    start = time.perf_counter()
    for _ in range(N):
        subprocess.run(cmd, input=stdin, stdout=subprocess.DEVNULL, check=True)
    return (time.perf_counter() - start) / N * 1000


cases = [
    ("/usr/bin/true (empty process)", ["/usr/bin/true"], b""),
    ("ccblip, invalid input (startup only)", [BIN], b"x"),
    ("ccblip, full render", [BIN], FIXTURE),
]
for name, cmd, stdin in cases:
    print(f"{name:40s} {bench(cmd, stdin):5.2f} ms")
