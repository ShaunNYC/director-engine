#!/usr/bin/env python3
"""Regression test: MCP stdio EOF/flush behavior (loop 8, workstream E).

A close-after-write client — one that sends request(s), closes stdin
(EOF) immediately, and waits — must get a response (or a proper
JSON-RPC error) for EVERY request, however slow the call is. Before
the fix, a slow call went silently unanswered: rmcp 3.9.0's serve loop
breaks on stdin EOF and only drains in-flight responses for 5 s, so a
render past that window was killed with the process (exit code 0, no
response) even though the render itself finished on disk.

Run from the project root:

    python3 scripts/check-mcp-stdio.py

Exit 0 = every case passed. Each case prints PASS/FAIL; on failure the
script stops at the first failed case and exits 1.

Cases (each spawns a fresh `director mcp`, writes its messages, closes
stdin at once, and reads stdout until the process exits):
  (a) slow call + EOF: initialize + render_demo 120 frames (~13 s on
      lavapipe, far past rmcp's 5 s drain) -> the render response
      arrives and the process exits 0.
  (b) fast call + EOF: initialize + tools/call list_styles -> response.
  (c) multiple requests + EOF: initialize + list_styles +
      list_mechanisms + render_demo 2 frames -> ALL responses arrive,
      in order, and the process exits 0.
  (d) malformed request + EOF: a well-formed-JSON but shapeless line
      gets a -32600 Invalid Request error; an unknown method gets a
      -32601 error with its id; a bad tool call (unknown style) gets a
      -32602 error with its id. None of them is silence, and the
      process still exits 0.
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
OUT_DIR = "renders/mcp-stdio-check"

INIT = {
    "jsonrpc": "2.0", "id": 1, "method": "initialize",
    "params": {"protocolVersion": "2025-03-26", "capabilities": {},
               "clientInfo": {"name": "mcp-stdio-check", "version": "0.1"}},
}
INITIALIZED = {"jsonrpc": "2.0", "method": "notifications/initialized"}


def run_session(messages, timeout=180):
    """Write `messages` (dicts) to a fresh server, close stdin at once,
    read stdout until exit. Returns (exit_code, [parsed stdout lines],
    elapsed_seconds, stderr_tail)."""
    proc = subprocess.Popen(
        [BIN, "mcp"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=ROOT,
    )
    t0 = time.monotonic()
    for msg in messages:
        proc.stdin.write((json.dumps(msg) + "\n").encode())
    proc.stdin.flush()
    proc.stdin.close()
    # Drain stdout/stderr on threads while waiting: some responses
    # (list_mechanisms dumps the whole registry, >64 KB) exceed the
    # pipe buffer, so waiting for exit before reading deadlocks — the
    # server blocks writing while the test blocks waiting for it.
    # communicate() cannot be used here: it flushes the already-closed
    # stdin and raises ValueError.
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
        proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()
        raise RuntimeError(f"server did not exit within {timeout} s")
    for t in readers:
        t.join(timeout=10)
    elapsed = time.monotonic() - t0
    stdout = b"".join(bufs["out"])
    stderr = b"".join(bufs["err"])
    parsed = []
    for line in stdout.decode(errors="replace").splitlines():
        try:
            parsed.append(json.loads(line))
        except json.JSONDecodeError:
            parsed.append({"_non_json": line[:200]})
    return proc.returncode, parsed, elapsed, stderr.decode(errors="replace")[-500:]


def check(name, cond, detail=""):
    if cond:
        print(f"PASS  {name} {detail}")
    else:
        print(f"FAIL  {name} {detail}")
        sys.exit(1)


def by_id(messages, rid):
    return next((m for m in messages if m.get("id") == rid), None)


def main():
    try:
        # (a) slow call + EOF: the render must still be answered.
        rc, msgs, dt, err = run_session([
            INIT, INITIALIZED,
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
             "params": {"name": "render_demo",
                        "arguments": {"style": "pbr", "frames": 120,
                                      "out_dir": OUT_DIR}}},
        ])
        slow = by_id(msgs, 2)
        check("slow call + EOF: process exits 0", rc == 0, f"-> rc={rc} stderr={err!r}")
        check("slow call + EOF: render response arrives",
              slow is not None and "result" in slow,
              f"-> {dt:.1f} s, ids={[m.get('id') for m in msgs]}")
        check("slow call + EOF: render took past the 5 s drain",
              dt > 5,
              f"-> {dt:.1f} s (rmcp's post-EOF drain is 5 s)")
        check("slow call + EOF: 120 hashes returned",
              slow is not None
              and len(json.loads(slow["result"]["content"][0]["text"])["hashes"]) == 120)

        # (b) fast call + EOF.
        rc, msgs, dt, err = run_session([
            INIT, INITIALIZED,
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
             "params": {"name": "list_styles", "arguments": {}}},
        ])
        fast = by_id(msgs, 2)
        check("fast call + EOF: process exits 0", rc == 0, f"-> rc={rc}")
        check("fast call + EOF: response arrives",
              fast is not None and "result" in fast,
              f"-> ids={[m.get('id') for m in msgs]}")
        check("fast call + EOF: styles listed",
              fast is not None
              and set(json.loads(fast["result"]["content"][0]["text"])["styles"])
              >= {"pbr", "toon", "flat", "wire"})

        # (c) multiple requests + EOF: every one answered, in order.
        rc, msgs, dt, err = run_session([
            INIT, INITIALIZED,
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
             "params": {"name": "list_styles", "arguments": {}}},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call",
             "params": {"name": "list_mechanisms", "arguments": {}}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call",
             "params": {"name": "render_demo",
                        "arguments": {"style": "toon", "frames": 2,
                                      "out_dir": OUT_DIR}}},
        ])
        check("multiple + EOF: process exits 0", rc == 0, f"-> rc={rc}")
        check("multiple + EOF: all four responses arrive in order",
              [m.get("id") for m in msgs] == [1, 2, 3, 4],
              f"-> ids={[m.get('id') for m in msgs]}")
        check("multiple + EOF: all four are results, not errors",
              all("result" in m for m in msgs))
        check("multiple + EOF: render_demo answered 2 hashes",
              len(json.loads(by_id(msgs, 4)["result"]["content"][0]["text"])["hashes"]) == 2)

        # (d) malformed requests + EOF: proper JSON-RPC errors, not silence.
        rc, msgs, dt, err = run_session([
            INIT, INITIALIZED,
            {"foo": "bar"},
            {"jsonrpc": "2.0", "id": 9, "method": "no/such/method", "params": {}},
            {"jsonrpc": "2.0", "id": 10, "method": "tools/call",
             "params": {"name": "render_scene",
                        "arguments": {"scene_toml": 'name = "x"\nstyle = "neon"\n'
                                      'duration_frames = 1\nwidth = 64\nheight = 64\n'}}},
        ])
        check("malformed + EOF: process exits 0", rc == 0, f"-> rc={rc}")
        check("malformed + EOF: initialize still answered",
              by_id(msgs, 1) is not None and "result" in by_id(msgs, 1),
              f"-> ids={[m.get('id') for m in msgs]}")
        shapeless = next((m for m in msgs
                          if m.get("error", {}).get("code") == -32600), None)
        check("malformed + EOF: shapeless JSON gets -32600 Invalid Request",
              shapeless is not None, f"-> {msgs}")
        unknown = by_id(msgs, 9)
        check("malformed + EOF: unknown method gets -32601 with its id",
              unknown is not None
              and unknown.get("error", {}).get("code") == -32601,
              f"-> {unknown}")
        bad_tool = by_id(msgs, 10)
        check("malformed + EOF: bad tool call gets -32602 with its id",
              bad_tool is not None
              and bad_tool.get("error", {}).get("code") == -32602
              and "neon" in bad_tool["error"]["message"],
              f"-> {bad_tool}")
    finally:
        shutil.rmtree(os.path.join(ROOT, OUT_DIR), ignore_errors=True)
    print("MCP STDIO EOF OK: all cases passed")


if __name__ == "__main__":
    main()
