#!/usr/bin/env python3
"""Where do ccblip's ~3 ms go? Run after `cargo build --release`.

Compares spawning an empty system binary, ccblip on invalid input (startup cost
only), a full render, and a render with session links (cold scan of a generated
5 MB transcript, then cached). Uses a throwaway HOME, so it touches nothing real.
"""
import json, os, shutil, subprocess, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release", "ccblip")
N = int(sys.argv[1]) if len(sys.argv) > 1 else 500
COLD_N = 30

now = int(time.time())
iso = lambda t: time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(t))
base = {
    "model": {"display_name": "Opus 5.5"},
    "effort": {"level": "high"},
    "workspace": {"current_dir": ROOT},
    "context_window": {"used_percentage": 23.4},
    "cost": {"total_cost_usd": 1.42, "total_lines_added": 120, "total_lines_removed": 34},
    "rate_limits": {
        "five_hour": {"used_percentage": 34, "resets_at": now + 8040},
        "seven_day": {"used_percentage": 39, "resets_at": now + 399900},
    },
}

tmp = tempfile.mkdtemp(prefix="ccblip-bench-")
try:
    # ~5 MB transcript: filler lines, plus one outgoing and one incoming peer message.
    transcript = os.path.join(tmp, "t.jsonl")
    filler = json.dumps({"type": "assistant", "timestamp": iso(now - 3600),
                         "message": {"content": [{"type": "text", "text": "x" * 450}]}})
    peer_out = json.dumps({"type": "assistant", "timestamp": iso(now - 120), "message": {"content": [
        {"type": "tool_use", "name": "SendMessage", "input": {"to": "rr-ui", "message": "hi"}}]}})
    peer_in = json.dumps({"type": "user", "timestamp": iso(now - 60), "origin": {
        "kind": "peer", "from": "uds:/tmp/cc-socks/1.sock", "name": "infra", "body": "hi"}})
    with open(transcript, "w") as f:
        f.write("\n".join([filler] * 10000 + [peer_out, peer_in]) + "\n")
    with_links = json.dumps({**base, "session_id": "bench", "transcript_path": transcript}).encode()
    plain = json.dumps(base).encode()

    def run(cmd, stdin, home):
        env = dict(os.environ, HOME=home)
        t = time.perf_counter()
        subprocess.run(cmd, input=stdin, stdout=subprocess.DEVNULL, env=env, check=True)
        return (time.perf_counter() - t) * 1000

    def avg(cmd, stdin, n=N, fresh_home=False):
        total = 0.0
        for _ in range(n):
            home = tempfile.mkdtemp(dir=tmp) if fresh_home else tmp
            total += run(cmd, stdin, home)
        return total / n

    # prime the cache once so "cached" below really is cached
    shutil.rmtree(os.path.join(tmp, ".cache"), ignore_errors=True)
    run([BIN], with_links, tmp)
    rows = [
        ("/usr/bin/true (empty process)", avg(["/usr/bin/true"], b"")),
        ("ccblip, invalid input (startup only)", avg([BIN], b"x")),
        ("ccblip, full render", avg([BIN], plain)),
        ("ccblip + session links, cached", avg([BIN], with_links)),
        (f"ccblip + session links, cold scan of {os.path.getsize(transcript) / 1e6:.0f} MB",
         avg([BIN], with_links, COLD_N, fresh_home=True)),
    ]
    for name, ms in rows:
        print(f"{name:46s} {ms:6.2f} ms")
finally:
    shutil.rmtree(tmp, ignore_errors=True)
