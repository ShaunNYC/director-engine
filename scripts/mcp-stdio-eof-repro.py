#!/usr/bin/env python3
"""Reproduce the loop-7 MCP stdio EOF bug (pre-fix demonstration).

A client that writes a request for a SLOW tool call, closes stdin (EOF)
immediately, and waits for the response gets NOTHING back: the server
exits while the render is still running instead of answering first.

Run from the project root:

    python3 scripts/mcp-stdio-eof-repro.py

Prints exactly what the client observed: exit code, stdout bytes,
which responses arrived, and wall-clock timing. Exit 0 = bug reproduced
(the slow call got no response); exit 1 = the server answered (fixed).
"""

import json
import os
import shutil
import subprocess
import sys
import threading
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("DIRECTOR_BIN", os.path.join(ROOT, "target", "release", "director"))

# render_demo, 120 frames, is slow on lavapipe (~0.11 s/frame -> ~13 s):
# far past the 5 s drain rmcp allows after stdin EOF. (24 frames only
# takes ~2.7 s and fits inside the drain, so it does NOT reproduce.)
SLOW_CALL = {
    "jsonrpc": "2.0", "id": 2, "method": "tools/call",
    "params": {"name": "render_demo",
               "arguments": {"style": "pbr", "frames": 120,
                             "out_dir": "renders/mcp-stdio-eof-repro"}},
}


def main():
    proc = subprocess.Popen(
        [BIN, "mcp"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=ROOT,
    )
    t0 = time.monotonic()
    # One burst: initialize + initialized notification + the slow call,
    # then close stdin immediately — the close-after-write client.
    proc.stdin.write((json.dumps({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-03-26", "capabilities": {},
                   "clientInfo": {"name": "mcp-stdio-eof-repro", "version": "0.1"}},
    }) + "\n").encode())
    proc.stdin.write(b'{"jsonrpc": "2.0", "method": "notifications/initialized"}\n')
    proc.stdin.write((json.dumps(SLOW_CALL) + "\n").encode())
    proc.stdin.flush()
    proc.stdin.close()
    t_eof = time.monotonic() - t0

    # Drain stdout/stderr on threads while waiting (a big response can
    # exceed the pipe buffer, so waiting for exit before reading
    # deadlocks). communicate() cannot be used: it flushes the
    # already-closed stdin and raises ValueError.
    bufs = {"out": [], "err": []}

    def drain(stream, key):
        while True:
            chunk = stream.read(65536)
            if not chunk:
                break
            bufs[key].append(chunk)

    readers = [
        threading.Thread(target=drain, args=(proc.stdout, "out"), daemon=True),
        threading.Thread(target=drain, args=(proc.stderr, "err"), daemon=True),
    ]
    for t in readers:
        t.start()
    try:
        proc.wait(timeout=120)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()
        print("server did NOT exit within 120 s (hung); killed it")
        sys.exit(2)
    for t in readers:
        t.join(timeout=10)
    stdout = b"".join(bufs["out"])
    stderr = b"".join(bufs["err"])
    dt = time.monotonic() - t0

    lines = stdout.decode(errors="replace").splitlines()
    ids = []
    for line in lines:
        try:
            ids.append(json.loads(line).get("id"))
        except json.JSONDecodeError:
            ids.append("<non-JSON>")
    print(f"stdin closed after {t_eof:.2f} s; server exited after {dt:.2f} s "
          f"with exit code {proc.returncode}")
    print(f"stdout bytes: {len(stdout)}; lines: {len(lines)}; response ids: {ids}")
    print(f"stderr tail: {stderr.decode(errors='replace')[-500:]}")
    shutil.rmtree(os.path.join(ROOT, "renders/mcp-stdio-eof-repro"), ignore_errors=True)
    if 2 in ids:
        print("RESULT: slow call WAS answered (id 2 present) — bug NOT reproduced")
        sys.exit(1)
    print("RESULT: slow call got NO response (id 2 missing) — bug reproduced")
    sys.exit(0)


if __name__ == "__main__":
    main()
