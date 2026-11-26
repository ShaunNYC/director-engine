#!/usr/bin/env python3
"""Consistency check: mechanisms.toml (the registry) vs the engine.

Fails on drift — exit 0 only if ALL of these hold:

  * every stable mechanism's example scene exists and (for
    verify = "pinned-hash") still reproduces its pinned frame hash;
  * verify = "render-twice" (determinism) renders twice with identical
    hashes; verify = "renders" renders cleanly (rc 0, frame count);
  * verify = "trace-hash" (loop 12 physics) renders with --trace and
    the state-trace file's SHA-256 matches example_trace_hash;
  * every MCP tool named anywhere in the registry exists in the live
    `director mcp` tools/list output;
  * every `[style-params]` knob named in the registry parses: each knob
    appears in its style's defaults probe scene
    (scenes/spec-toon-defaults.toml / scenes/spec-flat-defaults.toml),
    the defaults scene renders byte-identical to the same scene without
    the table (its pinned hash equals the no-table style hash), an
    out-of-range value for every knob is a hard error naming the knob,
    the shadow<mid ordering rule errors, and an unknown key errors
    naming the key;
  * reserved entries (status = "reserved") are skipped, never failed —
    they are slots for future work (loop-7 A/B), not claims.

Run from the project root:

    python3 scripts/check-mechanisms.py

BIN: set DIRECTOR_BIN to use a different binary (default
./target/debug/director — a fresh worktree never built the release
binary, so the default here is DEBUG, unlike check-determinism.sh).

Render outputs go to renders/check-mech/<mechanism>/ (gitignored).
Temp scene copies (style swaps) go to renders/check-mech-tmp/ and are
removed at the end. Hash logs are written to files, never piped through
`head` (SIGPIPE truncates a render mid-flight). Only hash VALUES are
compared, never whole log lines (output embeds per-run out-dir paths).
"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# Absolute: some checks run the binary with cwd="/tmp", so a relative
# DIRECTOR_BIN (e.g. ./target/release/director) used to crash them.
BIN = os.path.abspath(os.environ.get("DIRECTOR_BIN", os.path.join(ROOT, "target", "debug", "director")))
REGISTRY = os.path.join(ROOT, "mechanisms.toml")
OUT_ROOT = os.path.join(ROOT, "renders", "check-mech")
TMP_ROOT = os.path.join(ROOT, "renders", "check-mech-tmp")

FAILURES = []
PASSES = []
SKIPPED = []
# Loop 11 TRUST (Team T): environment mismatches are neither passes
# nor failures — the manifest was recorded on a different host/driver/
# engine, so hashes were NOT compared. See check_trust() and
# manifest_env_status() below (BEGIN/END TRUST markers delimit all
# Team T changes in this file so the loop-11 merges stay manageable).
ENV_MISMATCHES = []


def ok(name, detail=""):
    PASSES.append(name)
    print(f"PASS  {name} {detail}")


def fail(name, detail=""):
    FAILURES.append(name)
    print(f"FAIL  {name} {detail}")


def skip(name, detail=""):
    SKIPPED.append(name)
    print(f"SKIP  {name} {detail}")


# --- BEGIN LOOP 11 TRUST (Team T) -------------------------------------------
def env_mismatch(name, detail=""):
    ENV_MISMATCHES.append(name)
    print(f"ENV-MISMATCH  {name} {detail}")


def _current_env():
    """This host's environment, in the exact form the Rust manifest
    records it (manifest.rs: host_cpu from /proc/cpuinfo or macOS sysctl, driver
    `lavapipe (mesa-vulkan-drivers <version>)`, git commit, crate
    version from Cargo.toml)."""
    cpu = "unknown"
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    cpu = line.split(":", 1)[1].strip()
                    break
    except OSError:
        pass
    if cpu == "unknown" and sys.platform == "darwin":
        # macOS has no /proc: manifest.rs asks sysctl (e.g. "Apple M6").
        try:
            r = subprocess.run(
                ["sysctl", "-n", "machdep.cpu.brand_string"],
                capture_output=True, text=True, timeout=30,
            )
            if r.returncode == 0 and r.stdout.strip():
                cpu = r.stdout.strip()
        except Exception:
            pass
    mesa = None
    try:
        r = subprocess.run(
            ["dpkg-query", "-W", "-f=${Version}", "mesa-vulkan-drivers"],
            capture_output=True, text=True, timeout=30,
        )
        if r.returncode == 0 and r.stdout.strip():
            mesa = r.stdout.strip()
    except Exception:
        pass
    driver = (f"lavapipe (mesa-vulkan-drivers {mesa})" if mesa
              else "unknown (mesa-vulkan-drivers not installed)")
    # Native backends (manifest.rs driver_label): mesa is irrelevant.
    if sys.platform == "darwin":
        driver = "Metal (macOS)"
    elif sys.platform == "win32":
        driver = "DirectX 12 (Windows)"
    commit = "unknown"
    try:
        r = subprocess.run(
            ["git", "-C", ROOT, "rev-parse", "HEAD"],
            capture_output=True, text=True, timeout=30,
        )
        if r.returncode == 0 and r.stdout.strip():
            commit = r.stdout.strip()
    except Exception:
        pass
    version = "unknown"
    try:
        text = open(os.path.join(ROOT, "Cargo.toml")).read()
        m = re.search(r'(?m)^version\s*=\s*"([^"]+)"', text)
        if m:
            version = m.group(1)
    except OSError:
        pass
    return {"host_cpu": cpu, "driver": driver,
            "git_commit": commit, "version": version}


def manifest_env_status(out_dir):
    """Compare a render's manifest.json environment to this host.

    Returns ("ok", []) / ("env-mismatch", [field diffs]) /
    ("missing", [reason]). A missing manifest is NOT an env mismatch:
    every render must write one, so it is a failure of the render,
    not of the environment.
    """
    path = os.path.join(out_dir, "manifest.json")
    if not os.path.isfile(path):
        return "missing", ["manifest.json not written by the render"]
    try:
        with open(path) as f:
            manifest = json.load(f)
    except (OSError, ValueError) as e:
        return "missing", [f"manifest.json unreadable: {e}"]
    current = _current_env()
    diffs = []
    env = manifest.get("environment", {})
    if env.get("host_cpu") != current["host_cpu"]:
        diffs.append(
            f"host_cpu: manifest {env.get('host_cpu')!r} "
            f"vs current {current['host_cpu']!r}")
    if env.get("driver") != current["driver"]:
        diffs.append(
            f"driver: manifest {env.get('driver')!r} "
            f"vs current {current['driver']!r}")
    eng = manifest.get("engine", {})
    if eng.get("git_commit") != current["git_commit"]:
        diffs.append(
            f"git_commit: manifest {eng.get('git_commit')!r} "
            f"vs current {current['git_commit']!r}")
    if eng.get("version") != current["version"]:
        diffs.append(
            f"version: manifest {eng.get('version')!r} "
            f"vs current {current['version']!r}")
    if diffs:
        return "env-mismatch", diffs
    return "ok", []
# --- END LOOP 11 TRUST (Team T) ---------------------------------------------


# --- BEGIN WP5 PIN DRIVER ----------------------------------------------------
# Registry pixel pins were recorded on lavapipe (mechanisms.toml header).
# manifest_env_status() compares a fresh render's manifest with THIS host,
# so it can never see that the pins came from another driver: on a Mac
# (Metal) every pixel pin used to FAIL as "wrong pixels". Pixel hashes are
# per backend/driver/GPU (docs/determinism.md), so on a host whose driver
# is not the pin driver a pixel pin is not compared: the entry is
# rendered twice instead (same-host determinism must hold on every
# backend) and reported as ENV-MISMATCH (exit 2), never as PASS. Physics
# trace pins are CPU-side and stay exact on every host.
PIN_DRIVER_PREFIX = "lavapipe (mesa-vulkan-drivers "


def pin_driver_mismatch():
    """None when this host's driver is the pin driver, else the label."""
    driver = _current_env()["driver"]
    return None if driver.startswith(PIN_DRIVER_PREFIX) else driver
# --- END WP5 PIN DRIVER ------------------------------------------------------


def slug(name):
    return re.sub(r"[^A-Za-z0-9_.-]+", "-", name)


def run_cli(args, timeout=600):
    return subprocess.run(
        [BIN] + args, cwd=ROOT, capture_output=True, text=True, timeout=timeout
    )


def sha256_file(path):
    """SHA-256 of a file's bytes (for trace/log identity checks)."""
    import hashlib
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def render_hashes(scene_path, frames, out_dir, trace=None):
    """Render scene_path; return (returncode, stderr, [hashes in order]).

    The --hash output goes to a log file (never a pipe through head).
    Frame counts are asserted by counting frame_*.png files, not by
    trusting the log length. `trace` (loop 12): when given, pass
    `--trace <path>` so the physics state trace is written alongside
    the frames.
    """
    log_path = out_dir + ".hash.log"
    os.makedirs(os.path.dirname(out_dir) or ".", exist_ok=True)
    cmd = [BIN, "render", scene_path, "--frames", str(frames),
           "--out", out_dir, "--hash"]
    if trace is not None:
        cmd += ["--trace", trace]
    with open(log_path, "w") as log:
        r = subprocess.run(
            cmd,
            cwd=ROOT, stdout=log, stderr=subprocess.PIPE, text=True, timeout=600,
        )
    hashes = []
    if os.path.isfile(log_path):
        with open(log_path) as log:
            for line in log:
                parts = line.split()
                if len(parts) == 2 and parts[0].endswith((".png", ".exr")) and "/frame_" in parts[0]:
                    hashes.append(parts[1])
    n_files = 0
    if os.path.isdir(out_dir):
        n_files = len([f for f in os.listdir(out_dir)
                       if f.startswith("frame_") and f.endswith((".png", ".exr"))])
    return r.returncode, r.stderr, hashes, n_files


def run_headless_hashes(scene_path, frames, out_dir, trace=None):
    """Run scene_path headless (`director run --headless`); return
    (returncode, stderr, [hashes in order], n_files). Mirrors
    render_hashes exactly — same --hash log format, same frame files
    — so a run and a render of the same scene compare directly.
    `trace` (loop 13): when given, pass `--trace <path>` so the
    physics state trace is written alongside the frames."""
    log_path = out_dir + ".hash.log"
    os.makedirs(os.path.dirname(out_dir) or ".", exist_ok=True)
    cmd = [BIN, "run", "--headless", "--scene", scene_path,
           "--frames", str(frames), "--out", out_dir, "--hash"]
    if trace is not None:
        cmd += ["--trace", trace]
    with open(log_path, "w") as log:
        r = subprocess.run(
            cmd,
            cwd=ROOT, stdout=log, stderr=subprocess.PIPE, text=True, timeout=600,
        )
    hashes = []
    if os.path.isfile(log_path):
        with open(log_path) as log:
            for line in log:
                parts = line.split()
                if len(parts) == 2 and parts[0].endswith((".png", ".exr")) and "/frame_" in parts[0]:
                    hashes.append(parts[1])
    n_files = 0
    if os.path.isdir(out_dir):
        n_files = len([f for f in os.listdir(out_dir)
                       if f.startswith("frame_") and f.endswith((".png", ".exr"))])
    return r.returncode, r.stderr, hashes, n_files


def scene_for_example(mech):
    """Resolve an example scene to a renderable path.

    The scene file wins over --style, so when the registry's example
    style differs from the file's own style, render a temp copy with
    the style swapped (and check the rendered hash against the expected
    style before trusting it — the known trap).
    """
    scene = mech["example_scene"]
    src = os.path.join(ROOT, scene)
    with open(src, "rb") as f:
        file_style = tomllib.load(f).get("style")
    want = mech.get("example_style", file_style)
    if want == file_style:
        return scene, None
    os.makedirs(TMP_ROOT, exist_ok=True)
    tmp = os.path.join(TMP_ROOT, slug(mech["name"]) + ".toml")
    text = open(src).read()
    new_text, n = re.subn(r'(?m)^style\s*=\s*"[^"]*"',
                          f'style = "{want}"', text, count=1)
    assert n == 1, f"{scene}: no style line to swap"
    open(tmp, "w").write(new_text)
    return os.path.relpath(tmp, ROOT), tmp


class McpClient:
    """Minimal line-delimited JSON-RPC client over the server's stdio."""

    def __init__(self):
        self.proc = subprocess.Popen(
            [BIN, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, text=True, bufsize=1, cwd=ROOT,
        )
        self.next_id = 1

    def request(self, method, params=None):
        rid = self.next_id
        self.next_id += 1
        msg = {"jsonrpc": "2.0", "id": rid, "method": method}
        if params is not None:
            msg["params"] = params
        self.proc.stdin.write(json.dumps(msg) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            raise RuntimeError(f"server closed stdout (exit={self.proc.poll()})")
        resp = json.loads(line)
        assert resp.get("id") == rid, f"response id mismatch: {resp}"
        return resp

    def close(self):
        try:
            self.proc.stdin.close()
        except BrokenPipeError:
            pass
        try:
            self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def check_schema(reg):
    assert reg.get("registry_version") == 1, "registry_version must be 1"
    names = set()
    for m in reg["mechanisms"]:
        for field in ("name", "kind", "status", "summary"):
            assert field in m, f"mechanism {m.get('name')}: missing {field}"
        assert m["name"] not in names, f"duplicate mechanism name {m['name']}"
        names.add(m["name"])
        assert m["kind"] in ("style", "style-params", "light", "fog",
                             "environment", "timeline", "kit", "gltf",
                             "determinism", "mcp-tool", "reserved",
                             "scene", "material", "decal", "culling",
                             "water", "trust", "web",
                             # Loop 12 (Team 1): fixed loop, input,
                             # behaviours, level loading.
                             "game-loop", "input", "gameplay-script",
                             "assets", "physics", "animation", "audio", "ui", "gameplay", "game-state", "feedback",
                             # WP-H3: simulated particle systems (particles.lights).
                             "particles"), \
            f"{m['name']}: unknown kind {m['kind']}"
        assert m["status"] in ("stable", "reserved"), \
            f"{m['name']}: unknown status {m['status']}"
        assert m.get("verify", "pinned-hash") in (
            "pinned-hash", "render-twice", "renders", "tool-exists", "skip",
            # Loop 12 (Team 1): `director run --headless` twice, hashes
            # identical, one frame pinned, trace + log identical.
            "run-headless", "trace-hash",
            # Loop 14 (Team 1): xvfb windowed run, trace + log + state
            # assertions, no hash pin (windowed frames are never pinned).
            "windowed"), \
            f"{m['name']}: unknown verify {m.get('verify')}"
        if m["status"] == "stable" and m.get("verify") in ("pinned-hash", "run-headless"):
            h = m.get("example_hash", "")
            assert re.fullmatch(r"[0-9a-f]{64}", h or ""), \
                f"{m['name']}: example_hash must be a 64-hex raw-pixel hash"
        # Loop 12 physics: a trace-hash entry pins the state trace
        # (per-tick body state + collision events), not pixels.
        if m["status"] == "stable" and m.get("verify") == "trace-hash":
            h = m.get("example_trace_hash", "")
            assert re.fullmatch(r"[0-9a-f]{64}", h or ""), \
                f"{m['name']}: example_trace_hash must be a 64-hex SHA-256"
        for p in m.get("parameters", []):
            assert "name" in p and "type" in p and "effect" in p, \
                f"{m['name']}: parameter missing name/type/effect: {p}"
    ok("registry schema", f"-> {len(reg['mechanisms'])} mechanisms, names unique")


def check_mcp_tools(reg):
    client = McpClient()
    try:
        init = client.request("initialize", {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "check-mechanisms", "version": "0.1"},
        })
        assert init["result"]["serverInfo"]["name"] == "director"
        client.proc.stdin.write(
            json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        client.proc.stdin.flush()
        tools = client.request("tools/list")["result"]["tools"]
        live = {t["name"] for t in tools}
    finally:
        client.close()
    named = set()
    for m in reg["mechanisms"]:
        named.update(m.get("mcp_tools", []))
        if m["kind"] == "mcp-tool":
            assert m["name"].startswith("mcp."), \
                f"{m['name']}: mcp-tool mechanisms must be named mcp.<tool>"
            named.add(m["name"][len("mcp."):])
    missing = sorted(named - live)
    if missing:
        fail("registry MCP tools exist", f"-> missing from tools/list: {missing}")
    else:
        ok("registry MCP tools exist", f"-> {len(named)} tools named, all live")


def check_example(mech):
    name = mech["name"]
    verify = mech.get("verify", "pinned-hash")
    if mech["status"] != "stable" or verify == "skip":
        skip(f"example {name}", f"-> status={mech['status']} verify={verify}")
        return
    scene = mech.get("example_scene")
    if scene is None:
        if verify == "tool-exists":
            ok(f"example {name}", "-> tool-exists (no scene)")
            return
        fail(f"example {name}", "-> stable mechanism with no example_scene")
        return
    if not os.path.isfile(os.path.join(ROOT, scene)):
        fail(f"example {name}", f"-> example scene missing: {scene}")
        return
    frames = mech.get("example_frames", 1)
    frame_idx = mech.get("example_frame", 0)
    out = os.path.join(OUT_ROOT, slug(name))
    if verify == "windowed":
        # Loop 14 (windowed physics): routed here, BEFORE any
        # mech["example_hash"] indexing below — the windowed entry
        # carries no hash by design (windowed frames are never
        # pinned), so it must never reach those lines.
        check_physics_in_windowed(mech)
        return
    if verify == "render-twice":
        _, err_a, ha, na = render_hashes(*scene_for_example(mech)[:1], frames, out + "-a")
        _, err_b, hb, nb = render_hashes(*scene_for_example(mech)[:1], frames, out + "-b")
        if na != frames or nb != frames:
            fail(f"example {name}", f"-> frame counts {na}/{nb}, want {frames}")
        elif ha == hb:
            # Loop 12 (Team 4, audio): a render-twice scene that emits
            # an audio trigger log must reproduce the log byte-for-byte
            # too — frame hashes alone would not catch a trigger
            # firing at a different tick.
            log_a = os.path.join(out + "-a", "audio-triggers.json")
            log_b = os.path.join(out + "-b", "audio-triggers.json")
            if os.path.isfile(log_a) or os.path.isfile(log_b):
                if not (os.path.isfile(log_a) and os.path.isfile(log_b)):
                    fail(f"example {name}",
                         "-> trigger log present in one render only")
                elif open(log_a, "rb").read() != open(log_b, "rb").read():
                    fail(f"example {name}", "-> two renders' trigger logs differ")
                else:
                    ok(f"example {name}",
                       f"-> render-twice identical ({frames} frames, trigger log identical)")
            else:
                ok(f"example {name}", f"-> render-twice identical ({frames} frames)")
            # Loop 12 (ui-state): gameplay renders also write
            # events.json — when both runs wrote one, the logs must be
            # byte-identical too (same events, same order). A render
            # that only reproduces pixels but not its event log is not
            # deterministic gameplay.
            ea = os.path.join(out + "-a", "events.json")
            eb = os.path.join(out + "-b", "events.json")
            if os.path.isfile(ea) and os.path.isfile(eb):
                if open(ea, "rb").read() == open(eb, "rb").read():
                    ok(f"example {name} events.json",
                       "-> byte-identical across the two renders")
                else:
                    fail(f"example {name} events.json",
                         "-> two renders wrote different event logs")
        else:
            fail(f"example {name}", "-> two renders differ")
        return
    path, _ = scene_for_example(mech)
    if verify == "run-headless":
        # Loop 12 (Team 1): run headless twice — hashes identical, one
        # frame pinned, and the state trace + input log identical too
        # (they are run outputs, not render byproducts).
        # Loop 13: an entry that ALSO carries a non-zero
        # example_trace_hash gets the physics trace as a second pinned
        # artifact (same treatment as pinned-hash render entries):
        # both runs pass --trace, the two traces must agree, and the
        # trace hash must equal the pin.
        want_trace = mech.get("example_trace_hash", "")
        trace_a = trace_b = None
        if want_trace and set(want_trace) != {"0"}:
            trace_a = os.path.join(out + "-a", "trace.txt")
            trace_b = os.path.join(out + "-b", "trace.txt")
        rc_a, err_a, ha, na = run_headless_hashes(path, frames, out + "-a", trace=trace_a)
        rc_b, err_b, hb, nb = run_headless_hashes(path, frames, out + "-b", trace=trace_b)
        if rc_a != 0 or rc_b != 0:
            fail(f"example {name}",
                 f"-> run rc={rc_a}/{rc_b}: {(err_a or err_b).strip()[-200:]}")
            return
        if na != frames or nb != frames or len(ha) != frames or len(hb) != frames:
            fail(f"example {name}", f"-> {na}/{nb} files, want {frames}")
            return
        if ha != hb:
            fail(f"example {name}", "-> two headless runs differ")
            return
        for fname in ("state-trace.json", "input-log.json"):
            a = os.path.join(out + "-a", fname)
            b = os.path.join(out + "-b", fname)
            if not (os.path.isfile(a) and os.path.isfile(b)):
                fail(f"example {name}", f"-> missing {fname} in a headless run output")
                return
            if sha256_file(a) != sha256_file(b):
                fail(f"example {name}", f"-> {fname} differs between two runs")
                return
        status, diffs = manifest_env_status(out + "-a")
        if status == "missing":
            fail(f"example {name}", f"-> {diffs[0]}")
            return
        if status == "env-mismatch":
            env_mismatch(f"example {name}",
                         "-> " + "; ".join(diffs) + " (hashes not compared)")
            return
        want = mech["example_hash"]
        got = ha[frame_idx]
        other_driver = pin_driver_mismatch()
        if other_driver is not None:
            # Both runs already agreed (ha == hb above): same-host
            # determinism holds; the lavapipe pixel pin does not apply.
            want = got
        if got != want:
            fail(f"example {name}",
                 f"-> frame {frame_idx} hash {got[:12]}, want {want[:12]}")
            return
        if other_driver is not None and trace_a is None:
            env_mismatch(f"example {name}",
                         f"-> driver {other_driver!r} is not the pin driver; "
                         "run-twice identical, trace+log identical (pixel pin not compared)")
            return
        if trace_a is None:
            ok(f"example {name}",
               f"-> run-headless frame {frame_idx} hash {got[:12]} exact, trace+log identical")
            return
        # Loop 13: this entry pins the physics trace as well as a
        # frame. Both runs already passed --trace above.
        if not (os.path.isfile(trace_a) and os.path.isfile(trace_b)):
            fail(f"example {name}",
                 "-> no trace file written by a headless run (scene has no [physics]? or run --trace not threaded?)")
            return
        if sha256_file(trace_a) != sha256_file(trace_b):
            fail(f"example {name}",
                 "-> physics trace differs between two runs")
            return
        got_trace = sha256_file(trace_a)
        if got_trace == want_trace and other_driver is not None:
            env_mismatch(f"example {name}",
                         f"-> driver {other_driver!r} is not the pin driver; "
                         f"run-twice identical, trace {got_trace[:12]} exact (pixel pin not compared)")
        elif got_trace == want_trace:
            ok(f"example {name}",
               f"-> run-headless frame {frame_idx} hash {got[:12]} exact + trace {got_trace[:12]} exact, trace+log identical")
        else:
            fail(f"example {name}",
                 f"-> trace hash {got_trace[:12]}, want {want_trace[:12]}")
        return
    # Loop 12 physics: a trace-hash render also writes the state trace
    # into the output directory (the trace file is the pinned artifact).
    # A pinned-hash entry that ALSO carries a non-zero
    # example_trace_hash gets the same treatment: the trace is a second
    # pinned artifact for that entry (physics.collision and
    # physics.rigid-body pin a frame AND a trace). Entries without one
    # render exactly as before.
    want_trace = mech.get("example_trace_hash", "")
    trace_path = None
    if verify == "trace-hash" or (
        verify == "pinned-hash" and want_trace and set(want_trace) != {"0"}
    ):
        trace_path = os.path.join(out, "trace.txt")
    rc, err, hashes, n_files = render_hashes(path, frames, out, trace=trace_path)
    if rc != 0:
        fail(f"example {name}", f"-> render rc={rc}: {err.strip()[-200:]}")
        return
    if n_files != frames or len(hashes) != frames:
        fail(f"example {name}",
             f"-> {n_files} files / {len(hashes)} hashes, want {frames}")
        return
    if verify == "renders":
        ok(f"example {name}", f"-> renders ({frames} frame(s))")
        return
    if verify == "trace-hash":
        # Same environment gate as pinned-hash (loop 11 TRUST): a
        # trace recorded on another host/driver/engine is expected to
        # differ — loop 12 claims LOCAL determinism only, so an
        # env-mismatch is neither a pass nor a failure.
        status, diffs = manifest_env_status(out)
        if status == "missing":
            fail(f"example {name}", f"-> {diffs[0]}")
            return
        if status == "env-mismatch":
            env_mismatch(f"example {name}",
                         "-> " + "; ".join(diffs) + " (hashes not compared)")
            return
        if not os.path.isfile(trace_path):
            fail(f"example {name}", "-> no trace file written (scene has no [physics]?)")
            return
        with open(trace_path, "rb") as f:
            got = hashlib.sha256(f.read()).hexdigest()
        want = mech["example_trace_hash"]
        if got == want:
            ok(f"example {name}", f"-> trace hash {got[:12]} exact")
        else:
            fail(f"example {name}",
                 f"-> trace hash {got[:12]}, want {want[:12]}")
        return
    # pinned-hash
    # --- BEGIN LOOP 11 TRUST (Team T): environment gate. Registry pins
    # are (manifest -> hash) tuples: verify the manifest's environment
    # BEFORE comparing hashes. On mismatch, report ENV-MISMATCH and
    # skip the hash comparison — a hash from another host is expected
    # to differ (loop 10: orbit 4c1a8334... AMD vs bf7d15b5... Intel),
    # and calling that a pixel FAIL would be wrong. A missing manifest
    # is a FAIL (every render must write one).
    status, diffs = manifest_env_status(out)
    if status == "missing":
        fail(f"example {name}", f"-> {diffs[0]}")
        return
    if status == "env-mismatch":
        env_mismatch(f"example {name}",
                     "-> " + "; ".join(diffs) + " (hashes not compared)")
        return
    # --- END LOOP 11 TRUST (Team T)
    want = mech["example_hash"]
    got = hashes[frame_idx]
    other_driver = pin_driver_mismatch()
    if other_driver is not None:
        # WP5: render a second time; the two renders must agree.
        trace_b = os.path.join(out + "-b", "trace.txt") if trace_path else None
        _, _, hashes_b, _ = render_hashes(path, frames, out + "-b", trace=trace_b)
        if hashes_b != hashes:
            fail(f"example {name}",
                 f"-> driver {other_driver!r}: two renders differ (same-host determinism broken)")
            return
        want = got
    if got != want:
        fail(f"example {name}",
             f"-> frame {frame_idx} hash {got[:12]}, want {want[:12]}")
        return
    if trace_path is None and other_driver is not None:
        env_mismatch(f"example {name}",
                     f"-> driver {other_driver!r} is not the pin driver; "
                     f"render-twice identical ({frames} frames, pixel pin not compared)")
        return
    if trace_path is None:
        ok(f"example {name}", f"-> frame {frame_idx} hash {got[:12]} exact")
        return
    # Loop 12 physics: this entry pins a trace as well as a frame.
    if not os.path.isfile(trace_path):
        fail(f"example {name}", "-> no trace file written (scene has no [physics]?)")
        return
    with open(trace_path, "rb") as f:
        got_trace = hashlib.sha256(f.read()).hexdigest()
    if got_trace == want_trace and other_driver is not None:
        env_mismatch(f"example {name}",
                     f"-> driver {other_driver!r} is not the pin driver; render-twice "
                     f"identical, trace {got_trace[:12]} exact (pixel pin not compared)")
    elif got_trace == want_trace:
        ok(f"example {name}",
           f"-> frame {frame_idx} hash {got[:12]} exact + trace {got_trace[:12]} exact")
    else:
        fail(f"example {name}",
             f"-> trace hash {got_trace[:12]}, want {want_trace[:12]}")


def check_style_params(reg):
    """Every registry [style-params] knob: parses, defaults hold,
    bad values + unknown keys are hard errors naming the knob."""
    knobs = {}  # toml_key -> (mechanism, parameter)
    for m in reg["mechanisms"]:
        if m["status"] != "stable":
            continue
        for p in m.get("parameters", []):
            key = p.get("toml_key", "")
            if key.startswith("style-params."):
                knobs[key] = (m["name"], p)
    if not knobs:
        fail("style-params knobs", "-> registry names no style-params knobs")
        return
    probes = {
        "toon": "scenes/spec-toon-defaults.toml",
        "flat": "scenes/spec-flat-defaults.toml",
    }
    # 1. Each knob appears in its style's defaults probe scene, and the
    # defaults scene's pinned hash equals the no-table style hash.
    by_style = {"toon": [], "flat": []}
    for key, (mech_name, p) in knobs.items():
        style = "toon" if key.split(".")[1].startswith("toon_") else "flat"
        by_style[style].append(key)
        text = open(os.path.join(ROOT, probes[style])).read()
        knob = key.split(".", 1)[1]
        if re.search(rf"(?m)^{re.escape(knob)}\s*=", text):
            ok(f"knob parses: {key}", "-> present in defaults probe scene")
        else:
            fail(f"knob parses: {key}",
                 f"-> not found in {probes[style]}")
    # 2. Defaults hold bit-for-bit: the defaults scenes ARE the pinned
    # examples of style-params.toon / style-params.flat, and their hashes
    # must equal the plain style hashes (checked here, not just trusted).
    reg_by_name = {m["name"]: m for m in reg["mechanisms"]}
    for style, plain in (("toon", "style.toon"), ("flat", "style.flat")):
        probe_mech = reg_by_name.get(f"style-params.{style}")
        plain_mech = reg_by_name.get(plain)
        if probe_mech and plain_mech and probe_mech.get("example_hash") \
                and plain_mech.get("example_hash"):
            if probe_mech["example_hash"] == plain_mech["example_hash"]:
                ok(f"defaults hold: {style}",
                   "-> defaults-scene hash == no-table hash")
            else:
                fail(f"defaults hold: {style}",
                     "-> defaults-scene hash != no-table hash")
    # 3. Out-of-range value for every knob: hard error naming the knob.
    # Probes fail at parse time (no render runs), so they are fast.
    for key, (mech_name, p) in sorted(knobs.items()):
        style = "toon" if key.split(".")[1].startswith("toon_") else "flat"
        knob = key.split(".", 1)[1]
        mx = p.get("max")
        bad = (mx + 1.0) if isinstance(mx, (int, float)) else 999.0
        text = open(os.path.join(ROOT, probes[style])).read()
        probe_text, n = re.subn(rf"(?m)^{re.escape(knob)}\s*=.*$",
                                f"{knob} = {bad}", text, count=1)
        assert n == 1, f"{probes[style]}: no line for {knob}"
        os.makedirs(TMP_ROOT, exist_ok=True)
        tmp = os.path.join(TMP_ROOT, f"bad-{slug(key)}.toml")
        open(tmp, "w").write(probe_text)
        r = run_cli(["render", os.path.relpath(tmp, ROOT), "--frames", "1",
                     "--out", os.path.join(OUT_ROOT, "probe-bad")])
        if r.returncode != 0 and knob in r.stderr:
            ok(f"knob range error: {key}",
               f"-> rc={r.returncode}, names {knob}")
        else:
            fail(f"knob range error: {key}",
                 f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")
    # 4. Ordering rule: shadow boundary above the mid boundary errors.
    text = open(os.path.join(ROOT, probes["toon"])).read()
    probe_text = re.sub(r"(?m)^toon_shadow_boundary\s*=.*$",
                        "toon_shadow_boundary = 0.9", text, count=1)
    tmp = os.path.join(TMP_ROOT, "bad-ordering.toml")
    open(tmp, "w").write(probe_text)
    r = run_cli(["render", os.path.relpath(tmp, ROOT), "--frames", "1",
                 "--out", os.path.join(OUT_ROOT, "probe-bad")])
    if r.returncode != 0 and "toon_shadow_boundary" in r.stderr \
            and "toon_mid_boundary" in r.stderr:
        ok("knob ordering error", "-> shadow >= mid names both knobs")
    else:
        fail("knob ordering error",
             f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")
    # 5. Unknown key in [style-params]: hard error naming the key.
    probe_text = text.replace("[style-params]",
                              "[style-params]\nbogus_knob = 1", 1)
    tmp = os.path.join(TMP_ROOT, "bad-unknown-key.toml")
    open(tmp, "w").write(probe_text)
    r = run_cli(["render", os.path.relpath(tmp, ROOT), "--frames", "1",
                 "--out", os.path.join(OUT_ROOT, "probe-bad")])
    if r.returncode != 0 and "bogus_knob" in r.stderr:
        ok("knob unknown-key error", "-> rc=%d, names bogus_knob" % r.returncode)
    else:
        fail("knob unknown-key error",
             f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")
    # 6. Sensitivity: every knob, moved alone, MUST change the picture.
    # The proof scene is a sphere (spec-sphere-toon/flat.toml): a sphere
    # has every surface normal, so NdotL/NdotH sweep continuously and
    # every band/spec knob moves pixels. (On orbit's cube the faces sit
    # at fixed NdotL and NdotH never reaches 0.92 in 24 frames, so the
    # spec/shadow knobs are unobservable there — a defaults-only proof
    # would be vacuous, and a silently ignored table would pass it.
    # That is exactly how the missing-serde-rename incident was caught.)
    moved = {
        "style-params.toon_shadow_boundary": 0.15,
        "style-params.toon_mid_boundary": 0.55,
        "style-params.toon_spec_threshold": 0.97,
        "style-params.toon_rim_strength": 0.9,
        "style-params.toon_rim_power": 1.0,
        "style-params.toon_emissive_strength": 1.0,
        "style-params.flat_ambient_floor": 0.55,
        "style-params.flat_diffuse_scale": 0.5,
    }
    sphere = {
        "toon": "scenes/spec-sphere-toon.toml",
        "flat": "scenes/spec-sphere-flat.toml",
    }
    baselines = {}
    for style, scene in sphere.items():
        rc, _, hashes, n_files = render_hashes(
            scene, 1, os.path.join(OUT_ROOT, f"sphere-{style}-base"))
        if rc != 0 or n_files != 1 or len(hashes) != 1:
            fail(f"knob sensitivity baseline ({style})",
                 f"-> rc={rc} files={n_files}")
            return
        baselines[style] = hashes[0]
    for key, (mech_name, p) in sorted(knobs.items()):
        style = "toon" if key.split(".")[1].startswith("toon_") else "flat"
        knob = key.split(".", 1)[1]
        text = open(os.path.join(ROOT, sphere[style])).read()
        probe_text = text + f"\n[style-params]\n{knob} = {moved[key]}\n"
        tmp = os.path.join(TMP_ROOT, f"sens-{slug(key)}.toml")
        open(tmp, "w").write(probe_text)
        rc, _, hashes, n_files = render_hashes(
            os.path.relpath(tmp, ROOT), 1,
            os.path.join(OUT_ROOT, f"sens-{slug(key)}"))
        if rc == 0 and n_files == 1 and hashes and hashes[0] != baselines[style]:
            ok(f"knob moves pixels: {key}",
               f"-> {knob}={moved[key]} hash {hashes[0][:12]}")
        else:
            fail(f"knob moves pixels: {key}",
                 f"-> rc={rc} hash={hashes[0][:12] if hashes else None} "
                 f"baseline={baselines[style][:12]}")
    # ... and a moved-knob scene is deterministic (re-render one).
    key = "style-params.toon_spec_threshold"
    tmp = os.path.join(TMP_ROOT, f"sens-{slug(key)}.toml")
    _, _, h1, _ = render_hashes(os.path.relpath(tmp, ROOT), 1,
                                os.path.join(OUT_ROOT, "sens-rerun-a"))
    _, _, h2, _ = render_hashes(os.path.relpath(tmp, ROOT), 1,
                                os.path.join(OUT_ROOT, "sens-rerun-b"))
    if h1 and h1 == h2:
        ok("moved-knob scene deterministic", f"-> {key} re-render identical")
    else:
        fail("moved-knob scene deterministic",
             f"-> {h1} vs {h2}")


# --- LOOP 14 RENUMBER (Team 3) ----------------------------------------------
# U+00A7 SECTION SIGN, built from its code point: this file is itself
# inside the grep scope below (scripts/), so the section-17 needle
# must never appear as a literal in this source — not in code, not in
# comments, not in string literals. All messages below say
# "section 17" in plain words for the same reason.
_SECTION_SIGN = chr(0xA7)


def _section_numbers(path):
    """Section numbers cited after a section sign in one file.

    Returns every integer cited as a section number: the integer right
    after the sign, plus any further integers in the same dotted /
    listed / ranged citation ("7.10" -> 7, 10; "1, 2, 6, 9" ->
    1, 2, 6, 9; "17-21" -> 17, 21). A sign NOT followed by a digit
    (e.g. a table name) cites no section and is skipped.
    """
    text = open(path, encoding="utf-8", errors="replace").read()
    pat = _SECTION_SIGN + r"+\s*([0-9][0-9.,\s\u2013\-/]*)"
    nums = []
    for m in re.finditer(pat, text):
        nums.extend(int(n) for n in re.findall(r"\d+", m.group(1)))
    return nums


def check_section_numbers():
    """Loop 14 item 6: the five sections numbered 17 are renumbered
    17/18/19/20/21, and no stale section-17 reference survives.

    Four sub-checks, one ok line:
    1. docs/mechanisms.md numbered headings are unique across 1..21.
    2. Every section cross-reference inside that file resolves to an
       existing heading number.
    3. The agent guide's sections 17-21 map table lists the same five
       titles as the mechanisms headings.
    4. Repo-wide: grep src/ (including src/mcp.rs as a sub-scope of
       src/, not a fifth scope), mechanisms.toml, scripts/, docs/ for
       a bare section-17 mark and assert the result EQUALS the
       allow-list exactly — no extra, no missing. Stale means any
       occurrence outside the allow-list; a correct reference to the
       game-loop section (which stays section 17) is allow-listed,
       not residue. Docs entries are recorded here as written, each
       with its game-loop referent cited.
    """
    problems = []
    mech_path = os.path.join(ROOT, "docs", "mechanisms.md")
    guide_path = os.path.join(ROOT, "docs", "agent-guide.md")
    mech_text = open(mech_path, encoding="utf-8").read()

    # 1. Numbered headings unique across 1..21.
    headings = {}  # number -> title
    for m in re.finditer(r"^## (\d+)\.\s+(.*)$", mech_text, re.M):
        n, title = int(m.group(1)), m.group(2).strip()
        if n in headings:
            problems.append(f"duplicate heading ## {n} in docs/mechanisms.md")
        headings[n] = title
    if set(headings) != set(range(1, 22)):
        missing = sorted(set(range(1, 22)) - set(headings))
        extra = sorted(set(headings) - set(range(1, 22)))
        problems.append(
            f"numbered headings are not exactly 1..21 "
            f"(missing {missing}, extra {extra})")

    # 2. Every section cross-reference inside the file resolves.
    for n in _section_numbers(mech_path):
        if n not in headings:
            problems.append(
                f"docs/mechanisms.md cites section {n}, "
                f"which has no heading")

    # 3. Agent guide map table lists the same five titles.
    guide_text = open(guide_path, encoding="utf-8").read()
    game_mode = guide_text.split("## Game mode", 1)
    map_titles = {}
    if len(game_mode) < 2:
        problems.append("docs/agent-guide.md has no Game mode section")
    else:
        section = game_mode[1].split("\n## ", 1)[0]
        for line in section.splitlines():
            m = re.match(r"^(\d+) (.+)$", line)
            if m and int(m.group(1)) in range(17, 22):
                map_titles[int(m.group(1))] = m.group(2).strip()
        for n in range(17, 22):
            if n not in map_titles:
                problems.append(
                    f"agent guide map table is missing section {n}")
            elif map_titles[n] != headings.get(n):
                problems.append(
                    f"agent guide map table section {n} title differs: "
                    f"{map_titles[n]!r} != {headings.get(n)!r}")

    # 4. Repo-wide bare section-17 grep must EQUAL the allow-list.
    # Allow-list entries: (repo-relative path, line, game-loop referent).
    allow = [
        ("src/game.rs", 1620, "game-loop section, behaviours ref"),
        ("src/gameplay.rs", 2256, "game-loop section, tick-cap rule"),
        ("scripts/check-mechanisms.py", 3170,
         "game-loop section, zone-boundary-float probe comment"),
        ("scripts/check-mechanisms.py", 3203,
         "game-loop section, zone-boundary-float probe fail label"),
        ("scripts/check-mechanisms.py", 3216,
         "game-loop section, zone-boundary-float probe fail label"),
        ("scripts/check-mechanisms.py", 3218,
         "game-loop section, zone-boundary-float probe ok label"),
        ("docs/mechanisms.md", 4968,
         "game-loop section, loop-contract pointer in section 18"),
        ("docs/agent-guide.md", 291,
         "game-loop section, sections 17-21 map-table line"),
        ("docs/agent-guide.md", 363,
         "game-loop section, [input] game-systems line"),
        ("docs/agent-guide.md", 365,
         "game-loop section, [[behaviour]] game-systems line"),
        ("docs/agent-guide.md", 366,
         "game-loop section, [[zone]] game-systems line"),
    ]
    allow_set = {f"{p}:{ln}" for p, ln, _ in allow}
    needle = _SECTION_SIGN + "17"
    found = set()
    for scope in ("src", "mechanisms.toml", "scripts", "docs"):
        scope_path = os.path.join(ROOT, scope)
        if os.path.isfile(scope_path):
            paths = [scope_path]
        else:
            paths = []
            for dirpath, dirnames, filenames in os.walk(scope_path):
                dirnames[:] = [d for d in dirnames if d != "__pycache__" and not os.path.exists(os.path.join(dirpath, d, ".no-mechanism-scan"))]  # marker file: archived history, not scanned
                paths.extend(os.path.join(dirpath, f) for f in filenames)
        for path in paths:
            try:
                with open(path, encoding="utf-8", errors="replace") as f:
                    for i, line in enumerate(f, 1):
                        if needle in line:
                            rel = os.path.relpath(path, ROOT)
                            found.add(f"{rel}:{i}")
            except OSError as e:
                problems.append(f"cannot read {path}: {e}")
    extra = sorted(found - allow_set)
    missing = sorted(allow_set - found)
    if extra:
        problems.append(
            f"stale section-17 refs outside the allow-list: {extra}")
    if missing:
        problems.append(
            f"allow-listed section-17 refs not found: {missing}")

    if problems:
        fail("section-numbers", "-> " + "; ".join(problems))
    else:
        ok("section-numbers",
           f"-> headings 1..21 unique, guide map table matches, "
           f"{len(allow_set)} allow-listed section-17 refs, 0 stale")


def check_shader_patch(reg):
    """Loop 11 (shader-patch): patch applies (pixels change), invalid
    patches are hard errors naming the problem, identity patches are
    inert, and patched scenes are deterministic. The pinned example
    scenes are covered by check_example (pinned-hash); this covers the
    differential properties a pin cannot prove."""
    def write_tmp(name, text):
        os.makedirs(TMP_ROOT, exist_ok=True)
        tmp = os.path.join(TMP_ROOT, name)
        open(tmp, "w").write(text)
        return os.path.relpath(tmp, ROOT)

    def strip_patch(text):
        idx = text.find("\n[shader-patch]\n")
        assert idx != -1, "example scene has no [shader-patch] table"
        return text[:idx] + "\n"

    def hash_one(scene, out_name):
        rc, err, hashes, n_files = render_hashes(
            scene, 1, os.path.join(OUT_ROOT, out_name))
        if rc != 0 or n_files != 1 or len(hashes) != 1:
            return None, f"rc={rc} files={n_files} err={err.strip()[-160:]}"
        return hashes[0], ""

    # Baselines: the unpatched sphere scenes (1 frame each).
    base_toon, why = hash_one("scenes/spec-sphere-toon.toml", "patch-base-toon")
    base_flat, why2 = hash_one("scenes/spec-sphere-flat.toml", "patch-base-flat")
    post_text = open(os.path.join(ROOT, "scenes/shader-patch-post.toml")).read()
    base_post_scene = write_tmp("patch-base-post.toml", strip_patch(post_text))
    base_post, why3 = hash_one(base_post_scene, "patch-base-post")
    if base_toon is None:
        fail("shader-patch baseline (toon)", f"-> {why}")
        return
    if base_flat is None:
        fail("shader-patch baseline (flat)", f"-> {why2}")
        return
    if base_post is None:
        fail("shader-patch baseline (post)", f"-> {why3}")
        return

    # 1. Patch applies: each pinned example differs from its unpatched twin.
    for scene, base, label in (
        ("scenes/shader-patch-toon.toml", base_toon, "toon"),
        ("scenes/shader-patch-flat.toml", base_flat, "flat"),
        ("scenes/shader-patch-post.toml", base_post, "post"),
    ):
        got, why = hash_one(scene, f"patch-applies-{label}")
        if got is None:
            fail(f"shader-patch applies ({label})", f"-> render failed: {why}")
        elif got != base:
            ok(f"shader-patch applies ({label})", f"-> hash {got[:12]} != base {base[:12]}")
        else:
            fail(f"shader-patch applies ({label})", "-> patched hash == unpatched hash (silent no-op?)")

    # 2. Frame-driven: the toon example's tint ramps with patch_frame,
    # so frame 0 and frame 2 of the same 3-frame render differ.
    rc, _, hashes, n = render_hashes(
        "scenes/shader-patch-toon.toml", 3, os.path.join(OUT_ROOT, "patch-frames"))
    if rc == 0 and n == 3 and len(hashes) == 3 and hashes[0] != hashes[2]:
        ok("shader-patch frame-driven", f"-> frame 0 {hashes[0][:12]} != frame 2 {hashes[2][:12]}")
    else:
        fail("shader-patch frame-driven", f"-> rc={rc} hashes={[h[:12] for h in hashes]}")

    # 3. Identity patches are inert: `color = color;` must reproduce
    # the unpatched hash exactly (proves the splice + extra uniform
    # fields + post pass change nothing by themselves).
    sphere_toon = open(os.path.join(ROOT, "scenes/spec-sphere-toon.toml")).read()
    ident_toon = write_tmp("patch-ident-toon.toml", sphere_toon +
        '\n[shader-patch]\nhook = "toon.fragment_color"\ncode = "color = color;"\n')
    got, why = hash_one(ident_toon, "patch-ident-toon")
    if got is None:
        fail("shader-patch identity inert (toon)", f"-> render failed: {why}")
    elif got == base_toon:
        ok("shader-patch identity inert (toon)", "-> identity patch == unpatched hash")
    else:
        fail("shader-patch identity inert (toon)", f"-> {got[:12]} != base {base_toon[:12]}")
    ident_post = write_tmp("patch-ident-post.toml", strip_patch(post_text) +
        '\n[shader-patch]\nhook = "post.color"\ncode = "color = color;"\n')
    got, why = hash_one(ident_post, "patch-ident-post")
    if got is None:
        fail("shader-patch identity inert (post)", f"-> render failed: {why}")
    elif got == base_post:
        ok("shader-patch identity inert (post)", "-> identity patch == unpatched hash")
    else:
        fail("shader-patch identity inert (post)", f"-> {got[:12]} != base {base_post[:12]}")
    # 3b. `var` locals are contract-legal too (loop 12 gaps): a
    # var-local identity patch must reproduce the unpatched hash
    # exactly, like the identity above — the contract allows `let`
    # and plain `var` alike; only `var<...>` is banned.
    ident_var = write_tmp("patch-ident-var.toml", sphere_toon +
        '\n[shader-patch]\nhook = "toon.fragment_color"\ncode = """\nvar c: vec3<f32> = color;\ncolor = c;\n"""\n')
    got, why = hash_one(ident_var, "patch-ident-var")
    if got is None:
        fail("shader-patch identity inert (var local)", f"-> render failed: {why}")
    elif got == base_toon:
        ok("shader-patch identity inert (var local)", "-> var-local identity patch == unpatched hash")
    else:
        fail("shader-patch identity inert (var local)", f"-> {got[:12]} != base {base_toon[:12]}")

    # 4. Invalid patches: hard errors naming the problem (parse time —
    # no render runs, so these are fast).
    bad_cases = [
        ("unknown hook", "pbr.fragment_color", "color = color;", {},
         "pbr.fragment_color"),
        ("bad WGSL", "toon.fragment_color", "color = 1.0;", {}, "WGSL"),
        ("undeclared uniform", "toon.fragment_color",
         "color = mix(color, vec3<f32>(1.0), strength);", {}, "strength"),
        ("banned time", "post.color",
         "color = color * (0.5 + 0.5 * sin(time));", {}, "time"),
        ("hook/style mismatch", "toon.fragment_color", "color = color;", {},
         "toon.fragment_color"),
        ("address-space var", "toon.fragment_color",
         "var<private> x: f32 = 1.0;\ncolor = color;", {}, "var<"),
    ]
    base_text = sphere_toon
    for label, hook, code, _u, needle in bad_cases:
        style = "flat" if label == "hook/style mismatch" else (
            "toon" if "toon" in hook else "pbr")
        text = base_text.replace('style = "toon"', f'style = "{style}"', 1)
        text += f'\n[shader-patch]\nhook = "{hook}"\ncode = """\n{code}\n"""\n'
        tmp = write_tmp(f"patch-bad-{slug(label)}.toml", text)
        r = run_cli(["render", tmp, "--frames", "1",
                     "--out", os.path.join(OUT_ROOT, "probe-bad-patch")])
        if r.returncode != 0 and needle in r.stderr:
            ok(f"shader-patch invalid: {label}", f"-> rc={r.returncode}, names {needle}")
        else:
            fail(f"shader-patch invalid: {label}",
                 f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")

    # 5. Determinism: the patched toon scene renders twice identically.
    _, _, h1, _ = render_hashes(
        "scenes/shader-patch-toon.toml", 3, os.path.join(OUT_ROOT, "patch-det-a"))
    _, _, h2, _ = render_hashes(
        "scenes/shader-patch-toon.toml", 3, os.path.join(OUT_ROOT, "patch-det-b"))
    if h1 and h1 == h2:
        ok("shader-patch deterministic", "-> patched toon re-render identical (3 frames)")
    else:
        fail("shader-patch deterministic", f"-> {h1} vs {h2}")

    # 6. MCP validate_shader_patch: a valid patch validates, a bad one
    # errors naming the problem — same validator as the loader.
    try:
        client = McpClient()
        try:
            client.request("initialize", {
                "protocolVersion": "2025-03-26", "capabilities": {},
                "clientInfo": {"name": "check-mechanisms", "version": "0.1"},
            })
            client.proc.stdin.write(
                json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
            client.proc.stdin.flush()
            good = client.request("tools/call", {
                "name": "validate_shader_patch",
                "arguments": {
                    "hook": "post.color",
                    "code": "color = mix(color, vec3<f32>(1.0, 0.9, 0.2), tint);",
                    "uniforms": {"tint": 0.35},
                },
            })
            good_text = good.get("result", {}).get("content", [{}])[0].get("text", "")
            bad = client.request("tools/call", {
                "name": "validate_shader_patch",
                "arguments": {
                    "hook": "post.color",
                    "code": "color = mix(color, vec3<f32>(1.0), strength);",
                },
            })
            bad_err = bad.get("error", {})
            # The tool returns compact JSON (`"valid":true`, no space) —
            # parse it, don't substring-match the spacing.
            try:
                good_json = json.loads(good_text)
            except Exception:
                good_json = {}
            if good_json.get("valid") is True and good_json.get("hook") == "post.color":
                ok("mcp validate_shader_patch (valid)", "-> valid:true, hook post.color")
            else:
                fail("mcp validate_shader_patch (valid)", f"-> {good_text[:160]!r}")
            if bad_err.get("code") == -32602 and "strength" in str(bad_err.get("message", "")):
                ok("mcp validate_shader_patch (invalid)", "-> -32602, names strength")
            else:
                fail("mcp validate_shader_patch (invalid)", f"-> {str(bad)[:200]!r}")
            # 6b. `style` parameter (loop 12 gaps): the registry lists
            # it, the guide documents it — the tool must accept it and
            # honour it. A post.color patch validates under an explicit
            # toon style (style echoed back); a toon hook under an
            # explicit flat style is a -32602 naming the hook.
            styled = client.request("tools/call", {
                "name": "validate_shader_patch",
                "arguments": {
                    "hook": "post.color",
                    "code": "color = color;",
                    "style": "toon",
                },
            })
            try:
                styled_json = json.loads(styled.get("result", {}).get("content", [{}])[0].get("text", ""))
            except Exception:
                styled_json = {}
            if styled_json.get("valid") is True and styled_json.get("style") == "toon":
                ok("mcp validate_shader_patch (style param)", "-> valid:true, style toon echoed")
            else:
                fail("mcp validate_shader_patch (style param)", f"-> {str(styled)[:200]!r}")
            styled_bad = client.request("tools/call", {
                "name": "validate_shader_patch",
                "arguments": {
                    "hook": "toon.fragment_color",
                    "code": "color = color;",
                    "style": "flat",
                },
            })
            styled_bad_err = styled_bad.get("error", {})
            if styled_bad_err.get("code") == -32602 and "toon.fragment_color" in str(styled_bad_err.get("message", "")):
                ok("mcp validate_shader_patch (style mismatch)", "-> -32602, names toon.fragment_color")
            else:
                fail("mcp validate_shader_patch (style mismatch)", f"-> {str(styled_bad)[:200]!r}")
        finally:
            client.close()
    except Exception as e:
        fail("mcp validate_shader_patch", f"-> {e}")

    # 7. Post-pipeline readiness watchdog (loop 12 gaps): a broken
    # generated post shader must FAIL the render (non-zero exit,
    # watchdog diagnostic), not complete silently with unpatched
    # frames — the loop-11 failure mode, reproduced in the spike as
    # exit 0 + the unpatched hash. A pipeline that never becomes ready
    # must fail with exit code 2 (the main-world watchdog half).
    # Both use test-only env vars (DIRECTOR_TEST_*); the vars are set
    # only for the child render and restored right after.
    def render_with_env(env_name, out_name):
        old = os.environ.get(env_name)
        os.environ[env_name] = "1"
        try:
            return run_cli(["render", "scenes/shader-patch-post.toml",
                            "--frames", "1",
                            "--out", os.path.join(OUT_ROOT, out_name)])
        finally:
            if old is None:
                del os.environ[env_name]
            else:
                os.environ[env_name] = old

    r = render_with_env("DIRECTOR_TEST_BREAK_POST_SHADER", "watchdog-broken")
    if r.returncode != 0 and "watchdog" in r.stderr:
        ok("shader-patch watchdog (broken shader fails)", f"-> rc={r.returncode}, names watchdog")
    else:
        fail("shader-patch watchdog (broken shader fails)",
             f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")
    r = render_with_env("DIRECTOR_TEST_POST_PIPELINE_NEVER_READY", "watchdog-never-ready")
    if r.returncode == 2 and "watchdog" in r.stderr:
        ok("shader-patch watchdog (never-ready fails rc 2)", "-> rc=2, names watchdog")
    else:
        fail("shader-patch watchdog (never-ready fails rc 2)",
             f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")
# --- END LOOP 11 SHADER PATCH ------------------------------------------------
# --- BEGIN LOOP 15 HALFTONE (Team 2) -----------------------------------------
def check_loop15_halftone():
    """Loop 15 halftone (`post.halftone`): the first-class post pass
    applies (dots at the declared size/angle), white stays clean /
    black fills, strength 0 is bit-identical to the control, halftone
    composes with grain (grain still last, sky not crushed) and with
    auto-exposure, bad values and sub-knobs without the switch are
    hard errors, the example is deterministic, and a red-dot variant
    proves the colour uniform lands at the right offsets. PIL decodes
    PNG pixels directly (Pillow 10.2.0 in the gate environment). All
    renders are 1 frame (dots have no frame term). Region derivations
    are computed from the control frame at gate time:
    the flat mid-grey / near-white regions are the largest flat
    (within +/-5 levels) rectangles >= 40x40 px with the stated mean
    range; the sky region is rows 0..59 restricted to control
    luminance >= 150; the black region is control pixels with all
    channels <= 5."""
    import numpy as np
    from PIL import Image

    def write_tmp(name, text):
        os.makedirs(TMP_ROOT, exist_ok=True)
        tmp = os.path.join(TMP_ROOT, name)
        open(tmp, "w").write(text)
        return os.path.relpath(tmp, ROOT)

    def hash_one(scene, out_name):
        rc, err, hashes, n_files = render_hashes(
            scene, 1, os.path.join(OUT_ROOT, out_name))
        if rc != 0 or n_files != 1 or len(hashes) != 1:
            return None, f"rc={rc} files={n_files} err={err.strip()[-160:]}"
        return hashes[0], ""

    def frame_png(out_name):
        return os.path.join(OUT_ROOT, out_name, "frame_000000.png")

    def load_rgb(path):
        return np.asarray(Image.open(path).convert("RGB")).astype(np.float64)

    def lum_of(rgb):
        return 0.2126 * rgb[:, :, 0] + 0.7152 * rgb[:, :, 1] + 0.0722 * rgb[:, :, 2]

    def diff_stats(png_a, png_b):
        a, b = load_rgb(png_a), load_rgb(png_b)
        d = np.abs(a - b)
        mean_abs = float(d.mean())
        pct = float((d.max(axis=2) > 0).mean() * 100.0)
        return mean_abs, pct

    def find_flat_region(lum, mean_lo, mean_hi, target, min_size=40, stride=4):
        """Largest-ish flat rectangle: best 40x40 seed (mean closest to
        target), then greedy expansion while the whole rect stays flat
        (range <= 10, i.e. within +/-5 levels) and its mean stays in
        [mean_lo, mean_hi]. Returns (x0, y0, x1, y1) or None."""
        H, W = lum.shape
        best = None
        for y in range(0, H - min_size + 1, stride):
            for x in range(0, W - min_size + 1, stride):
                w = lum[y:y + min_size, x:x + min_size]
                if w.max() - w.min() > 10.0:
                    continue
                m = float(w.mean())
                if not (mean_lo <= m <= mean_hi):
                    continue
                if best is None or abs(m - target) < best[0]:
                    best = (abs(m - target), x, y)
        if best is None:
            return None
        _, x0, y0 = best
        x1, y1 = x0 + min_size, y0 + min_size

        def ok_rect(ax0, ay0, ax1, ay1):
            w = lum[ay0:ay1, ax0:ax1]
            return (w.max() - w.min() <= 10.0
                    and mean_lo <= float(w.mean()) <= mean_hi)
        changed = True
        while changed:
            changed = False
            if x1 < W and ok_rect(x0, y0, x1 + 1, y1):
                x1 += 1
                changed = True
            if y1 < H and ok_rect(x0, y0, x1, y1 + 1):
                y1 += 1
                changed = True
            if x0 > 0 and ok_rect(x0 - 1, y0, x1, y1):
                x0 -= 1
                changed = True
            if y0 > 0 and ok_rect(x0, y0 - 1, x1, y1):
                y0 -= 1
                changed = True
        return (x0, y0, x1, y1)

    def autocorr_peak(profile, lo=2, hi=16):
        p = np.asarray(profile, dtype=np.float64)
        p = p - p.mean()
        if float(np.dot(p, p)) == 0:
            return None
        ac = np.correlate(p, p, mode="full")[len(p) - 1:]
        ac = ac / ac[0]
        lags = list(range(lo, min(hi, len(ac) - 1) + 1))
        return max(lags, key=lambda l: ac[l])

    example = open(os.path.join(ROOT, "scenes/post-halftone.toml")).read()
    post_block = ("halftone_strength = 0.8\nhalftone_dot_size = 4\n"
                  "halftone_angle = 45.0\nhalftone_color = [0, 0, 0]\n")
    assert post_block in example, "example scene [post] block changed shape"

    # Baselines: example + control, 1 frame each.
    h_ex, why = hash_one("scenes/post-halftone.toml", "ht-example")
    h_ctrl, why2 = hash_one("scenes/post-halftone-off.toml", "ht-control")
    if h_ex is None:
        fail("halftone applies", f"-> example render failed: {why}")
        return
    if h_ctrl is None:
        fail("halftone applies", f"-> control render failed: {why2}")
        return
    png_ex, png_ctrl = frame_png("ht-example"), frame_png("ht-control")
    ctrl_rgb = load_rgb(png_ctrl)
    ctrl_lum = lum_of(ctrl_rgb)

    # 1. Halftone applies.
    mean_abs, pct = diff_stats(png_ex, png_ctrl)
    if mean_abs >= 2 and pct >= 10.0:
        ok("halftone applies", f"-> mean abs diff {mean_abs:.2f}, {pct:.1f}% pixels")
    else:
        fail("halftone applies", f"-> mean abs diff {mean_abs:.2f}, {pct:.1f}% pixels (need >= 2 / >= 10%)")

    # 2. Dot period on angle-0 variants (4 +/- 1 px, 8 +/- 1 px), on the
    # flat mid-grey region derived from the control frame. The example
    # itself is angle 45, where the horizontal period is
    # dot_size / cos(45) ~= 5.66 px, not dot_size — never asserted here.
    mid_rect = find_flat_region(ctrl_lum, 80, 180, 130)
    a0 = write_tmp("ht-angle0.toml",
                   example.replace("halftone_angle = 45.0", "halftone_angle = 0.0", 1))
    a0d8 = write_tmp("ht-angle0-dot8.toml",
                     example.replace("halftone_angle = 45.0", "halftone_angle = 0.0", 1)
                     .replace("halftone_dot_size = 4", "halftone_dot_size = 8", 1))
    h_a0, why_a0 = hash_one(a0, "ht-angle0")
    h_a0d8, why_a0d8 = hash_one(a0d8, "ht-angle0-dot8")
    if mid_rect is None:
        fail("halftone dot period", "-> no flat mid-grey region in the control frame (measurement broken)")
    elif h_a0 is None or h_a0d8 is None:
        fail("halftone dot period", f"-> angle-0 renders failed: {why_a0} / {why_a0d8}")
    else:
        x0, y0, x1, y1 = mid_rect
        p4 = autocorr_peak(lum_of(load_rgb(frame_png("ht-angle0")))[y0:y1, x0:x1].mean(axis=0))
        p8 = autocorr_peak(lum_of(load_rgb(frame_png("ht-angle0-dot8")))[y0:y1, x0:x1].mean(axis=0))
        if p4 is not None and abs(p4 - 4) <= 1 and p8 is not None and abs(p8 - 8) <= 1:
            ok("halftone dot period", f"-> region {mid_rect}: period {p4} px at dot 4, {p8} px at dot 8")
        else:
            fail("halftone dot period", f"-> region {mid_rect}: period {p4} px at dot 4, {p8} px at dot 8 (need 4 +/- 1 / 8 +/- 1)")

    # 3. Angle works: angle-0 differs from angle-45.
    if h_a0 is None:
        fail("halftone angle works", f"-> angle-0 render failed: {why_a0}")
    elif h_a0 != h_ex:
        ok("halftone angle works", f"-> angle-0 {h_a0[:12]} != angle-45 {h_ex[:12]}")
    else:
        fail("halftone angle works", "-> angle-0 hash == angle-45 hash (angle is a no-op?)")

    # 4. White clean / black full — three sub-checks on the same renders
    # as leg 1. (a) is the discriminating one; (b) and (c) are sanity
    # only (they pass trivially under black dots) and labelled as such.
    ex_rgb = load_rgb(png_ex)
    ex_lum = lum_of(ex_rgb)
    leg4 = []
    if mid_rect is None:
        fail("halftone white clean black full", "-> no flat mid-grey region (measurement broken)")
        leg4 = None
    else:
        x0, y0, x1, y1 = mid_rect
        c, p = ctrl_lum[y0:y1, x0:x1], ex_lum[y0:y1, x0:x1]
        drop = float(c.mean() - p.mean())
        cov = float(((c - p) >= 10.0).mean() * 100.0)
        a_ok = drop >= 10 and cov >= 20.0
        leg4.append(("mid-grey", a_ok, f"region {mid_rect} drop {drop:.1f} levels, coverage {cov:.1f}%"))
        white_rect = find_flat_region(ctrl_lum, 230, 255, 245)
        if white_rect is None:
            leg4.append(("near-white", True, "no such region in the example frame — sub-check omitted (recorded)"))
        else:
            wx0, wy0, wx1, wy1 = white_rect
            wc, wp = ctrl_lum[wy0:wy1, wx0:wx1], ex_lum[wy0:wy1, wx0:wx1]
            Lbar = float(wc.mean()) / 255.0
            bound = 0.8 * 1.57 * (1 - Lbar) * 255 + 5
            wdrop = float(wc.mean() - wp.mean())
            brighten = float((wp - wc).max())
            b_ok = wdrop <= bound and brighten <= 3
            leg4.append(("near-white", b_ok,
                         f"region {white_rect} drop {wdrop:.1f} <= bound {bound:.1f}, max brighten {brighten:.1f} (sanity only)"))
        black_mask = (ctrl_rgb[:, :, 0] <= 5) & (ctrl_rgb[:, :, 1] <= 5) & (ctrl_rgb[:, :, 2] <= 5)
        n_black = int(black_mask.sum())
        if n_black == 0:
            leg4.append(("black", True, "no black pixels in the control frame — sub-check omitted (recorded)"))
        else:
            stay = float((ex_rgb[black_mask].max(axis=1) <= 5).mean() * 100.0)
            c_ok = stay >= 95.0
            leg4.append(("black", c_ok, f"n={n_black}, {stay:.1f}% stay within 5 of black (sanity only)"))
        if all(s[1] for s in leg4):
            ok("halftone white clean black full", "-> " + "; ".join(f"{n}: {d}" for n, _, d in leg4))
        else:
            fail("halftone white clean black full", "-> " + "; ".join(f"{n} {'PASS' if s else 'FAIL'}: {d}" for n, s, d in leg4))

    # 5. Strength 0 is bit-identical to the control. The variant is
    # strength 0.0 with the sub-knobs DELETED: a sub-knob set while
    # strength is 0.0 is a hard error by design (§4.3 — leg 11 tests
    # exactly that), so keeping dot_size/angle/color here would make
    # this leg error out instead of measuring inertness.
    s0 = write_tmp("ht-strength0.toml",
                   example.replace(post_block, "halftone_strength = 0.0\n", 1))
    h_s0, why_s0 = hash_one(s0, "ht-strength0")
    if h_s0 is None:
        fail("halftone strength 0 identical", f"-> render failed: {why_s0}")
    elif h_s0 == h_ctrl:
        ok("halftone strength 0 identical", "-> strength-0 hash == control hash")
    else:
        fail("halftone strength 0 identical", f"-> {h_s0[:12]} != control {h_ctrl[:12]}")

    # 6. Halftone + grain compose (the placement probe — shipped as
    # fallback (C), fused into the grain pass: placement (A) hit the
    # loop-9 ping-pong sky crush, so the both-together frame differing
    # from each single-effect frame AND the sky not being crushed is
    # the proof the fused pass composes): the both-together frame
    # differs from each single-effect frame, and the sky is not
    # crushed (both-together sky mean >= halftone-only sky mean - 15
    # levels and >= 10). Grain-only = the example with the halftone
    # table removed and film_grain_strength = 0.25; both-together =
    # the example + film_grain_strength = 0.25 (grain seed omitted =
    # default 2654435769).
    grain_only = write_tmp("ht-grain-only.toml",
                           example.replace(post_block, "film_grain_strength = 0.25\n", 1))
    both = write_tmp("ht-both.toml",
                     example.replace("halftone_color = [0, 0, 0]",
                                     "halftone_color = [0, 0, 0]\nfilm_grain_strength = 0.25", 1))
    h_grain, why_g = hash_one(grain_only, "ht-grain-only")
    h_both, why_b = hash_one(both, "ht-both")
    if h_grain is None or h_both is None:
        fail("halftone grain composes", f"-> renders failed: grain {why_g} / both {why_b}")
    else:
        sky_mask = np.zeros(ctrl_lum.shape, dtype=bool)
        sky_mask[0:60, :] = ctrl_lum[0:60, :] >= 150
        n_sky = int(sky_mask.sum())
        if n_sky < 1000:
            fail("halftone grain composes", f"-> only {n_sky} sky pixels (need >= 1000; measurement broken)")
        else:
            sky_ht = float(ex_lum[sky_mask].mean())
            sky_both = float(lum_of(load_rgb(frame_png("ht-both")))[sky_mask].mean())
            if h_both != h_ex and h_both != h_grain and sky_both >= sky_ht - 15 and sky_both >= 10:
                ok("halftone grain composes",
                   f"-> both {h_both[:12]} != halftone-only {h_ex[:12]} and != grain-only {h_grain[:12]}; "
                   f"sky both {sky_both:.1f} vs halftone-only {sky_ht:.1f} (n={n_sky})")
            else:
                fail("halftone grain composes",
                     f"-> both {h_both[:12]} vs halftone-only {h_ex[:12]} / grain-only {h_grain[:12]}; "
                     f"sky both {sky_both:.1f} vs halftone-only {sky_ht:.1f} (need >= {sky_ht - 15:.1f} and >= 10)")

    # 7. Halftone + auto-exposure compose: AE+halftone differs from
    # AE-only (dots present), no crash; the AE+halftone frame mean is
    # <= the AE-only frame mean (holds ONLY because the dots are black).
    ae_only = write_tmp("ht-ae-only.toml",
                        example.replace(post_block, "auto_exposure = true\n", 1))
    ae_ht = write_tmp("ht-ae-halftone.toml",
                      example.replace("halftone_color = [0, 0, 0]",
                                      "halftone_color = [0, 0, 0]\nauto_exposure = true", 1))
    h_ae, why_ae = hash_one(ae_only, "ht-ae-only")
    h_aeht, why_aeht = hash_one(ae_ht, "ht-ae-halftone")
    if h_ae is None or h_aeht is None:
        fail("halftone auto-exposure composes", f"-> renders failed: AE {why_ae} / AE+halftone {why_aeht}")
    else:
        mean_ae = float(lum_of(load_rgb(frame_png("ht-ae-only"))).mean())
        mean_aeht = float(lum_of(load_rgb(frame_png("ht-ae-halftone"))).mean())
        if h_aeht != h_ae and mean_aeht <= mean_ae:
            ok("halftone auto-exposure composes",
               f"-> AE+halftone {h_aeht[:12]} != AE-only {h_ae[:12]}; frame mean {mean_aeht:.1f} <= {mean_ae:.1f}")
        else:
            fail("halftone auto-exposure composes",
                 f"-> AE+halftone {h_aeht[:12]} vs AE-only {h_ae[:12]}; frame mean {mean_aeht:.1f} vs {mean_ae:.1f}")

    # 8-13. Invalid variants: render attempts that must fail fast.
    invalid = [
        ("halftone invalid: dot_size = 0", "ht-bad-dotsize0.toml",
         example.replace("halftone_dot_size = 4", "halftone_dot_size = 0", 1), None),
        ("halftone invalid: strength = 1.5", "ht-bad-strength15.toml",
         example.replace("halftone_strength = 0.8", "halftone_strength = 1.5", 1), None),
        ("halftone invalid: strength = nan", "ht-bad-strengthnan.toml",
         example.replace("halftone_strength = 0.8", "halftone_strength = nan", 1), None),
        ("halftone invalid: dot_size without strength", "ht-bad-noswitch-dot.toml",
         example.replace("halftone_strength = 0.8\n", "", 1),
         "halftone_dot_size is set but halftone_strength is off"),
        ("halftone invalid: angle = nan", "ht-bad-anglenan.toml",
         example.replace("halftone_angle = 45.0", "halftone_angle = nan", 1), None),
        ("halftone invalid: color without strength", "ht-bad-noswitch-color.toml",
         # Isolate color: dot_size/angle are deleted too, so the error
         # names the color rule under test (the resolver reports the
         # first set sub-knob — keeping dot_size would report dot_size,
         # which is leg 11's case, not this one).
         example.replace("halftone_strength = 0.8\n", "", 1).replace(
             "halftone_dot_size = 4\n", "", 1).replace("halftone_angle = 45.0\n", "", 1),
         "halftone_color is set but halftone_strength is off"),
    ]
    for label, name, text, needle in invalid:
        tmp = write_tmp(name, text)
        r = run_cli(["render", tmp, "--frames", "1",
                     "--out", os.path.join(OUT_ROOT, "probe-bad-halftone")])
        if needle is None:
            if r.returncode != 0:
                ok(label, f"-> rc={r.returncode}")
            else:
                fail(label, "-> render succeeded (expected a hard error)")
        else:
            if r.returncode != 0 and needle in r.stderr:
                ok(label, f"-> rc={r.returncode}, names the rule")
            else:
                fail(label, f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")

    # 14. Render-twice determinism: the example rendered twice, frame-0
    # hashes agree.
    h_ex2, why_ex2 = hash_one("scenes/post-halftone.toml", "ht-example-again")
    if h_ex2 is None:
        fail("halftone render-twice", f"-> re-render failed: {why_ex2}")
    elif h_ex2 == h_ex:
        ok("halftone render-twice", "-> example re-render identical (frame 0)")
    else:
        fail("halftone render-twice", f"-> {h_ex2[:12]} != {h_ex[:12]}")

    # 15. Red dots: a halftone_color = [255, 0, 0] variant differs from
    # the black-dot example AND from the control — the only gate proof
    # the colour uniform lands at the right offsets (black reads as
    # black under ANY uniform misalignment).
    red = write_tmp("ht-red.toml",
                    example.replace("halftone_color = [0, 0, 0]", "halftone_color = [255, 0, 0]", 1))
    h_red, why_red = hash_one(red, "ht-red")
    if h_red is None:
        fail("halftone color leg", f"-> render failed: {why_red}")
    elif h_red != h_ex and h_red != h_ctrl:
        ok("halftone color leg", f"-> red {h_red[:12]} != black-dot {h_ex[:12]} and != control {h_ctrl[:12]}")
    else:
        fail("halftone color leg", f"-> red {h_red[:12]} vs black-dot {h_ex[:12]} / control {h_ctrl[:12]}")
# --- END LOOP 15 HALFTONE (Team 2) -------------------------------------------
# --- BEGIN LOOP 12 AUDIO (Team 4) -------------------------------------------
def _audio_sample(track, frame):
    """Sample one TOML track at a frame: hold outside the keyframe
    range, per-segment easing (the starting keyframe's easing) inside.
    Independent reimplementation of timeline.rs Track::sample — the
    point is that the expected trigger log is derived from the scene
    file alone, not from the Rust code under test."""
    kfs = sorted(track["keyframes"], key=lambda k: k["frame"])
    if frame <= kfs[0]["frame"]:
        return kfs[0]["value"]
    if frame >= kfs[-1]["frame"]:
        return kfs[-1]["value"]
    for a, b in zip(kfs, kfs[1:]):
        if a["frame"] <= frame <= b["frame"]:
            span = b["frame"] - a["frame"]
            t = (frame - a["frame"]) / span if span else 0.0
            e = a.get("easing", "linear")
            e = t * t * (3 - 2 * t) if e == "smoothstep" else t
            return [x + (y - x) * e for x, y in zip(a["value"], b["value"])]
    return kfs[-1]["value"]


def _audio_expected_events(scene_path):
    """Expected trigger-log events for a scene, derived from the TOML
    alone: listener = camera at the trigger tick (first position track
    — the example has no cuts — + paired look-at track), right =
    normalize(cross(forward, +Y)), pan = clamp(dot(normalize(src -
    listener), right)). Returns [(tick, clip, mode, volume, pan,
    distance, source, listener)]."""
    import math
    with open(scene_path, "rb") as f:
        scene = tomllib.load(f)
    tracks = {t["name"]: t for t in scene["track"]}
    entities = {e["name"]: e for e in scene["entity"]}
    clips = {c["name"]: c for c in scene["audio"]["clip"]}

    def sub(a, b):
        return [x - y for x, y in zip(a, b)]

    def norm(v):
        n = math.sqrt(sum(x * x for x in v))
        return [x / n for x in v] if n > 0 else [0.0, 0.0, 0.0]

    def cross(a, b):
        return [a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0]]

    def dot(a, b):
        return sum(x * y for x, y in zip(a, b))

    out = []
    for trig in scene["audio"]["trigger"]:
        tick = trig["tick"]
        clip = clips[trig["clip"]]
        vol = clip.get("volume", 1.0) * trig.get("volume", 1.0)
        lpos = _audio_sample(tracks["cam_a"], tick)
        tgt = _audio_sample(tracks["cam_a_target"], tick)
        fwd = norm(sub(tgt, lpos))
        right = norm(cross(fwd, [0, 1, 0]))
        if "at" in trig:
            src = [float(x) for x in trig["at"]]
        elif "entity" in trig:
            tr = [t for t in scene["track"]
                  if t["kind"] == "translation" and t["target"] == trig["entity"]]
            src = ([float(x) for x in _audio_sample(tr[0], tick)] if tr
                   else [float(x) for x in entities[trig["entity"]]["position"]])
        else:
            src = None
        if src is None:
            pan, dist = trig.get("pan", 0.0), None
        else:
            d = sub(src, lpos)
            dist = math.sqrt(sum(x * x for x in d))
            pan = max(-1.0, min(1.0, dot(norm(d), right))) if dist > 1e-6 else 0.0
        out.append((tick, trig["clip"], clip.get("mode", "once"), vol,
                    pan, dist, src, lpos))
    return out


def _close(a, b, tol):
    return a is not None and b is not None and abs(a - b) <= tol


def check_loop15_speedlines():
    """Loop 15 (Team 1, speed lines): the speedlines preset applies,
    moves, is steady-state from frame 0, is yaw-aimed and seeded,
    restores the control on removal, responds to stretch and to the
    entity colour, and hard-errors on a bad effect / stretch on a
    non-streak effect / stretch 0 / -1 / NaN. The pinned example is
    covered by check_example (pinned-hash); this covers the
    differential properties a pin cannot prove."""
    from PIL import Image
    import numpy as np

    def write_tmp(name, text):
        os.makedirs(TMP_ROOT, exist_ok=True)
        tmp = os.path.join(TMP_ROOT, name)
        open(tmp, "w").write(text)
        return os.path.relpath(tmp, ROOT)

    def frame_diff(path_a, path_b):
        """(mean_abs_diff, pct_diff) for two frame PNGs, in the
        `director diff` metric: mean absolute per-channel difference
        over RGBA (alpha is identical in both frames, so the RGB mean
        is scaled by 3/4) and % of pixels where any channel differs."""
        a = np.asarray(Image.open(path_a).convert("RGB")).astype(float)
        b = np.asarray(Image.open(path_b).convert("RGB")).astype(float)
        d = np.abs(a - b)
        return d.mean() * 0.75, 100.0 * (d.max(axis=2) > 0).mean()

    def render13(scene, out_name):
        rc, err, hashes, n = render_hashes(
            scene, 13, os.path.join(OUT_ROOT, out_name))
        if rc != 0 or n != 13 or len(hashes) != 13:
            return None, f"rc={rc} files={n} err={err.strip()[-160:]}"
        return hashes, ""

    def frame_path(out_name, idx):
        return os.path.join(OUT_ROOT, out_name, f"frame_{idx:06d}.png")

    example = open(os.path.join(ROOT, "scenes/particles-speedlines.toml")).read()
    # Gate-time variants (each built from the shipped example text).
    yaw0_text = example.replace(
        "rotation = [0.0, 90.0, 0.0]", "rotation = [0.0, 0.0, 0.0]", 1)
    seed8_text = example.replace("seed = 7", "seed = 8", 1)
    stretch6_text = example.replace(
        "[entity.particles]\n", "[entity.particles]\nstretch = 6.0\n", 1)
    black_text = example.replace(
        "size = [0.05]\n", "size = [0.05]\ncolor = [0, 0, 0]\n", 1)
    # Stripped example: remove the speedlines emitter [[entity]]
    # block (up to the next [[entity]]).
    start = example.find('[[entity]]\nname = "speedlines"')
    assert start != -1, "example scene has no speedlines emitter block"
    nxt = example.find("[[entity]]", start + 1)
    assert nxt != -1, "example scene has no entity after the emitter"
    stripped_text = example[:start] + example[nxt:]
    for label, text in (("yaw0", yaw0_text), ("seed8", seed8_text),
                        ("stretch6", stretch6_text), ("black", black_text)):
        assert text != example, f"variant {label} did not change the example"
    assert stripped_text != example, "stripped scene is unchanged"
    assert 'name = "speedlines"' not in stripped_text, "emitter not stripped"

    variants = {
        "yaw0": write_tmp("loop15-speedlines-yaw0.toml", yaw0_text),
        "seed8": write_tmp("loop15-speedlines-seed8.toml", seed8_text),
        "stretch6": write_tmp("loop15-speedlines-stretch6.toml", stretch6_text),
        "black": write_tmp("loop15-speedlines-black.toml", black_text),
        "stripped": write_tmp("loop15-speedlines-stripped.toml", stripped_text),
    }
    r1, why = render13("scenes/particles-speedlines.toml", "loop15-speedlines-r1")
    r2, why2 = render13("scenes/particles-speedlines-off.toml", "loop15-speedlines-r2")
    if r1 is None:
        fail("speedlines applies", f"-> example render failed: {why}")
        return
    if r2 is None:
        fail("speedlines applies", f"-> control render failed: {why2}")
        return
    r3, why3 = render13(variants["yaw0"], "loop15-speedlines-r3")
    r4, why4 = render13(variants["seed8"], "loop15-speedlines-r4")
    r5, why5 = render13("scenes/particles-speedlines.toml", "loop15-speedlines-r5")
    r6, why6 = render13(variants["stretch6"], "loop15-speedlines-r6")
    r7, why7 = render13(variants["black"], "loop15-speedlines-r7")
    r8, why8 = render13(variants["stripped"], "loop15-speedlines-r8")
    for label, got, w in (("yaw-0", r3, why3), ("seed-8", r4, why4),
                          ("re-render", r5, why5), ("stretch-6", r6, why6),
                          ("black", r7, why7), ("stripped", r8, why8)):
        if got is None:
            fail(f"speedlines {label} render", f"-> render failed: {w}")
            return

    # 1. Speedlines applies: example frame 12 vs control frame 12.
    m1, p1 = frame_diff(frame_path("loop15-speedlines-r1", 12),
                        frame_path("loop15-speedlines-r2", 12))
    if m1 >= 0.5 and p1 >= 1.0:
        ok("speedlines applies", f"-> frame 12 mean_abs_diff {m1:.4f}, pct_diff {p1:.2f}%")
    else:
        fail("speedlines applies", f"-> frame 12 mean_abs_diff {m1:.4f}, pct_diff {p1:.2f}% (want >= 0.5 / >= 1.0%)")

    # 2. Speedlines moves: example frame 0 vs frame 12.
    _, p2 = frame_diff(frame_path("loop15-speedlines-r1", 0),
                       frame_path("loop15-speedlines-r1", 12))
    if p2 >= 0.5:
        ok("speedlines moves", f"-> frame 0 vs 12 pct_diff {p2:.2f}%")
    else:
        fail("speedlines moves", f"-> frame 0 vs 12 pct_diff {p2:.2f}% (want >= 0.5%)")

    # 3. Steady state from frame 0: example frame 0 vs control frame 0.
    _, p3 = frame_diff(frame_path("loop15-speedlines-r1", 0),
                       frame_path("loop15-speedlines-r2", 0))
    if p3 >= 1.0:
        ok("speedlines steady-state frame 0", f"-> frame 0 pct_diff {p3:.2f}%")
    else:
        fail("speedlines steady-state frame 0", f"-> frame 0 pct_diff {p3:.2f}% (want >= 1.0%)")

    # 4. Yaw aims the travel direction: yaw 90 vs yaw 0 differ.
    if r1[12] != r3[12]:
        ok("speedlines yaw aims", f"-> yaw-90 {r1[12][:12]} != yaw-0 {r3[12][:12]}")
    else:
        fail("speedlines yaw aims", "-> yaw-90 frame 12 == yaw-0 frame 12 (yaw does nothing?)")

    # 5. Determinism + seed: re-render identical, seed 8 differs.
    if r5 == r1 and r4[12] != r1[12]:
        ok("speedlines seed", "-> re-render identical (13 frames), seed 8 differs")
    else:
        fail("speedlines seed", f"-> re-render identical={r5 == r1}, seed-8 differs={r4[12] != r1[12]}")

    # 6. Removing the emitter restores the control bit-for-bit.
    if r8[12] == r2[12]:
        ok("speedlines removal restores control", "-> stripped frame 12 == control frame 12")
    else:
        fail("speedlines removal restores control", f"-> stripped {r8[12][:12]} != control {r2[12][:12]}")

    # 7. Stretch moves the picture.
    if r6[12] != r1[12]:
        ok("speedlines stretch moves picture", f"-> stretch-6 {r6[12][:12]} != default {r1[12][:12]}")
    else:
        fail("speedlines stretch moves picture", "-> stretch-6 frame 12 == default frame 12")

    # 8. Black streaks (the colour-override path renders).
    if r7[12] != r1[12]:
        ok("speedlines black streaks", f"-> black {r7[12][:12]} != white {r1[12][:12]}")
    else:
        fail("speedlines black streaks", "-> black-streak frame 12 == white-streak frame 12")

    # 9. Unknown effect: hard error listing all six valid effects.
    warp_text = example.replace(
        'effect = "speedlines"', 'effect = "warp"', 1)
    warp_tmp = write_tmp("loop15-speedlines-warp.toml", warp_text)
    r = run_cli(["render", warp_tmp, "--frames", "1",
                 "--out", os.path.join(OUT_ROOT, "loop15-speedlines-bad-effect")])
    if (r.returncode != 0 and '"warp"' in r.stderr
            and "rain, snow, smoke, fire, dust, speedlines" in r.stderr):
        ok("speedlines invalid: unknown effect", "-> rc!=0, names warp and lists all six effects")
    else:
        fail("speedlines invalid: unknown effect",
             f"-> rc={r.returncode} stderr={r.stderr.strip()[-160:]!r}")

    # 10. Stretch on snow: hard error naming the rule (exact string).
    snow_text = open(os.path.join(ROOT, "scenes/particles-snow.toml")).read()
    snow_text = snow_text.replace(
        "[entity.particles]\n", "[entity.particles]\nstretch = 6.0\n", 1)
    snow_tmp = write_tmp("loop15-speedlines-stretch-snow.toml", snow_text)
    r = run_cli(["render", snow_tmp, "--frames", "1",
                 "--out", os.path.join(OUT_ROOT, "loop15-speedlines-bad-snow")])
    want = (f"{snow_tmp}: entity \"snow\" (kind \"particles\"): "
            f"`stretch` is set on effect \"snow\"; "
            f"stretch is only valid on rain and speedlines")
    if r.returncode != 0 and want in r.stderr:
        ok("speedlines invalid: stretch on snow", "-> rc!=0, names the rule")
    else:
        fail("speedlines invalid: stretch on snow",
             f"-> rc={r.returncode} stderr={r.stderr.strip()[-200:]!r}")

    # 11-13. Stretch 0 / -1 / NaN: hard errors.
    for label, value in (("stretch = 0", "0.0"), ("stretch = -1", "-1.0"),
                         ("stretch = nan", "nan")):
        bad_text = example.replace(
            "[entity.particles]\n",
            f"[entity.particles]\nstretch = {value}\n", 1)
        bad_tmp = write_tmp(f"loop15-speedlines-bad-{label.split()[-1]}.toml", bad_text)
        r = run_cli(["render", bad_tmp, "--frames", "1",
                     "--out", os.path.join(OUT_ROOT, "loop15-speedlines-bad-stretch")])
        if r.returncode != 0:
            ok(f"speedlines invalid: {label}", f"-> rc={r.returncode}")
        else:
            fail(f"speedlines invalid: {label}", "-> render succeeded (want a hard error)")


def check_audio(reg):
    """Loop 12 audio: the trigger log is the pinnable piece.
    Renders scenes/audio-trigger-log.toml twice and checks:
    (a) both renders succeed with 12 frames; (b) audio-triggers.json
    exists in both and is byte-identical (render-twice); (c) the log
    contents match the independently re-derived expectation (tick /
    clip / mode exact; volume 1e-6, pan 1e-4, distance 1e-3, positions
    1e-4); (d) stderr never says "No audio device found" — the
    headless render must not initialise the audio plugin at all;
    (e) the no-audio twin renders pixel-identical frames (the [audio]
    table changes no pixels); (f) thirteen invalid [audio] scenes
    are all hard errors naming the problem; (g) MCP describe_scene
    reports the resolved clips/triggers."""
    audio_entries = [m for m in reg["mechanisms"] if m["kind"] == "audio"]
    if not audio_entries:
        skip("audio", "-> no audio mechanisms in registry")
        return
    scene = os.path.join(ROOT, "scenes", "audio-trigger-log.toml")
    twin = os.path.join(ROOT, "scenes", "audio-trigger-log-noaudio.toml")
    if not os.path.isfile(scene) or not os.path.isfile(twin):
        fail("audio trigger log", "-> example scene or no-audio twin missing")
        return
    out_a = os.path.join(OUT_ROOT, "audio-trigger-log-a")
    out_b = os.path.join(OUT_ROOT, "audio-trigger-log-b")
    rc_a, err_a, ha, na = render_hashes(
        "scenes/audio-trigger-log.toml", 12, out_a)
    rc_b, err_b, hb, nb = render_hashes(
        "scenes/audio-trigger-log.toml", 12, out_b)
    if rc_a != 0 or rc_b != 0:
        fail("audio trigger log", f"-> render rc={rc_a}/{rc_b}")
        return
    if na != 12 or nb != 12:
        fail("audio trigger log", f"-> frame counts {na}/{nb}, want 12")
        return
    if ha != hb:
        fail("audio trigger log", "-> two renders differ (frames)")
        return
    if "No audio device found" in (err_a + err_b):
        fail("audio headless gating",
             "-> render initialised the audio plugin (stderr says no device)")
        return
    ok("audio headless gating",
       "-> render never opens an audio device (no stderr warning)")
    log_a = os.path.join(out_a, "audio-triggers.json")
    log_b = os.path.join(out_b, "audio-triggers.json")
    if not os.path.isfile(log_a) or not os.path.isfile(log_b):
        fail("audio trigger log", "-> audio-triggers.json missing from a render")
        return
    if open(log_a, "rb").read() != open(log_b, "rb").read():
        fail("audio trigger log", "-> two renders' logs differ")
        return
    log = json.load(open(log_a))
    if log.get("format") != "director-audio-trigger-log/1":
        fail("audio trigger log", f"-> format {log.get('format')!r}")
        return
    if log.get("frames") != {"start": 0, "end": 11, "stride": 1}:
        fail("audio trigger log", f"-> frames {log.get('frames')!r}")
        return
    events = log.get("events", [])
    expected = _audio_expected_events(scene)
    if len(events) != len(expected):
        fail("audio trigger log",
             f"-> {len(events)} events, want {len(expected)}")
        return
    for got, want in zip(events, expected):
        tick, clip, mode, vol, pan, dist, src, lpos = want
        bad = []
        if got.get("tick") != tick or got.get("clip") != clip:
            bad.append("tick/clip")
        if got.get("mode") != mode:
            bad.append("mode")
        if not _close(got.get("volume"), vol, 1e-6):
            bad.append(f"volume {got.get('volume')} != {vol}")
        if not _close(got.get("pan"), pan, 1e-4):
            bad.append(f"pan {got.get('pan')} != {pan:.6f}")
        if dist is None:
            if got.get("distance") is not None or got.get("source") is not None:
                bad.append("distance/source should be null")
        else:
            if not _close(got.get("distance"), dist, 1e-3):
                bad.append(f"distance {got.get('distance')} != {dist:.6f}")
            if got.get("source") is None or any(
                    not _close(g, w, 1e-4)
                    for g, w in zip(got["source"], src)):
                bad.append(f"source {got.get('source')} != {src}")
        if got.get("listener") is None or any(
                not _close(g, w, 1e-4)
                for g, w in zip(got["listener"], lpos)):
            bad.append(f"listener {got.get('listener')} != {lpos}")
        if bad:
            fail("audio trigger log",
                 f"-> tick {tick} {clip}: " + "; ".join(bad))
            return
    ok("audio trigger log",
       f"-> render-twice identical, {len(events)} events match expectation")
    # (e) No-audio twin: pixel-identical frames.
    out_twin = os.path.join(OUT_ROOT, "audio-trigger-log-twin")
    rc_t, _, ht, nt = render_hashes(
        "scenes/audio-trigger-log-noaudio.toml", 12, out_twin)
    if rc_t != 0 or nt != 12:
        fail("audio pixel identity", f"-> twin render rc={rc_t}, files={nt}")
    elif ht != ha:
        fail("audio pixel identity", "-> [audio] table changed frame pixels")
    elif os.path.isfile(os.path.join(out_twin, "audio-triggers.json")):
        fail("audio pixel identity", "-> twin wrote a trigger log without [audio]")
    else:
        ok("audio pixel identity", "-> twin frames identical, no log written")
    # (f) Invalid [audio] scenes: hard errors naming the problem.
    base = open(scene).read()
    cases = [
        ("unknown clip",
         base.replace('clip = "drone"\ntick = 0', 'clip = "nope"\ntick = 0', 1),
         "is not a declared [[audio.clip]]"),
        ("tick out of range",
         base.replace('clip = "chime"\ntick = 9', 'clip = "chime"\ntick = 12', 1),
         "outside duration_frames"),
        ("bad mode",
         base.replace('mode = "once"', 'mode = "reverse"', 1),
         "unknown mode"),
        ("mp3 file",
         base.replace('file = "audio/chime.wav"', 'file = "audio/chime.mp3"', 1),
         "must end in .wav or .ogg"),
        ("missing file",
         base.replace('file = "audio/chime.wav"', 'file = "audio/missing.wav"', 1),
         "not found under the asset root"),
        ("pan out of range",
         base.replace('pan = -0.5', 'pan = 1.5', 1),
         "pan must be finite and in [-1, 1]"),
        ("duplicate clip",
         base.replace('[[audio.clip]]\nname = "drone"',
                     '[[audio.clip]]\nname = "chime"', 1),
         "duplicate clip name"),
        ("pan + fixed source",
         base.replace('at = [3.0, 1.0, 0.0]', 'at = [3.0, 1.0, 0.0]\npan = 0.5', 1),
         "conflict"),
        ("at + entity",
         base.replace('entity = "bell"', 'entity = "bell"\nat = [0.0, 1.0, 0.0]', 1),
         "exactly one of `at`"),
        ("unknown entity",
         base.replace('entity = "bell"', 'entity = "ghost"', 1),
         "is not an [[entity]]"),
        ("untriggered clip",
         base + '\n[[audio.clip]]\nname = "unused"\nfile = "audio/chime.wav"\n',
         "is never triggered"),
        ("empty audio table",
         base[:base.index("\n[audio]\n")] + "\n[audio]\n",
         "declares no [[audio.clip]]"),
        ("unknown key",
         base.replace("global_volume = 0.9", "global_volume = 0.9\nbogus = 1", 1),
         "unknown field"),
    ]
    os.makedirs(TMP_ROOT, exist_ok=True)
    for i, (label, text, want) in enumerate(cases):
        path = os.path.join(TMP_ROOT, f"audio-invalid-{i}.toml")
        open(path, "w").write(text)
        out = os.path.join(TMP_ROOT, f"audio-invalid-{i}")
        r = subprocess.run(
            [BIN, "render", path, "--frames", "1", "--out", out],
            cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            text=True, timeout=300,
        )
        if r.returncode == 0:
            fail(f"audio invalid: {label}", "-> rendered rc=0, want a hard error")
        elif want not in r.stderr:
            fail(f"audio invalid: {label}",
                 f"-> stderr lacks {want!r}: {r.stderr.strip()[-160:]!r}")
        else:
            ok(f"audio invalid: {label}", f"-> rc!=0, names {want!r}")
    # (g) MCP describe_scene reports the resolved audio table.
    try:
        client = McpClient()
        try:
            client.request("initialize", {
                "protocolVersion": "2025-03-26", "capabilities": {},
                "clientInfo": {"name": "check-mechanisms", "version": "0.1"},
            })
            client.proc.stdin.write(
                json.dumps({"jsonrpc": "2.0",
                            "method": "notifications/initialized"}) + "\n")
            client.proc.stdin.flush()
            resp = client.request("tools/call", {
                "name": "describe_scene",
                "arguments": {"scene_path": "scenes/audio-trigger-log.toml"},
            })
            text = resp["result"]["content"][0]["text"]
            desc = json.loads(text)
            clips = [c["name"] for c in (desc.get("audio") or {}).get("clips", [])]
            trigs = (desc.get("audio") or {}).get("triggers", [])
            if clips == ["chime", "drone"] and len(trigs) == 4:
                ok("audio mcp describe_scene", "-> clips [chime, drone], 4 triggers")
            else:
                fail("audio mcp describe_scene", f"-> {text[:200]!r}")
        finally:
            client.close()
    except Exception as e:
        fail("audio mcp describe_scene", f"-> {e}")
# --- END LOOP 12 AUDIO (Team 4) ---------------------------------------------
# --- BEGIN LOOP 12 UI-STATE (Team 5) ---------------------------------------
def check_save_load():
    """Save/load round-trip gate (game-state.save-load): the CLI
    command renders full / part (snapshot at tick 3) / restore and
    compares the per-tick state traces. Exit 0 + PASS = the
    round-trip preserves the trace."""
    out = os.path.join(OUT_ROOT, "save-load")
    r = run_cli(["save-load-check", "scenes/gameplay-damage.toml",
                 "--tick", "3", "--out", out])
    if r.returncode == 0 and "save-load-check: PASS" in r.stdout:
        ok("save-load round-trip",
           "-> rc=0 PASS (snapshot at tick 3, traces match)")
    else:
        fail("save-load round-trip",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-300:]!r} "
             f"stderr={r.stderr.strip()[-200:]!r}")
# --- END LOOP 12 UI-STATE (Team 5) -----------------------------------------
# --- BEGIN LOOP 14 SNAPSHOT V2 (Team 4) ------------------------------------
def check_save_load_v2():
    """Snapshot v2 gate (game-state.snapshot-v2): four legs of
    `save-load-check --mode run`, each comparing the part run
    (0..=T) and the restore run (T+1..=frames-1) against the
    uninterrupted full run. The CLI compares trace.jsonl on every
    leg, state-trace.json on every leg in run mode, and the
    physics trace trace.txt on every leg whose scene has a
    [physics] table (the physics leg and the state-values leg;
    the character and tick-0 scenes have none, so no trace.txt
    exists there). Legs run in order character -> physics ->
    tick-0 -> state-values and the function stops at the first
    failing leg.
    THEN, after all four legs, `cargo test --release --lib snapshot` runs LAST:
    a non-zero rc FAILS the whole check EVEN IF all four ok
    lines already printed (tally 4 ok lines + fail) — the unit
    tests print no ok line of their own, so their pass is
    asserted only by rc (§6.1 item 5, §6.5 item 5)."""
    legs = [
        ("save-load-v2 character", "scenes/save-load-character.toml",
         "3", "save-load-v2-character"),
        ("save-load-v2 physics", "scenes/save-load-physics.toml",
         "3", "save-load-v2-physics"),
        ("save-load-v2 tick-0 zone restore",
         "scenes/zone-only-coverage.toml", "0", "save-load-v2-tick0-zone"),
        # Loop 14 fix-up (acceptance B): a [[behaviour]] sets
        # `score` to 1.0 on zone enter (~tick 17); the snapshot at
        # tick 20 must carry that runtime value, or the restore
        # run's state-trace diverges at tick 21 (score 1.0 vs 0.0).
        ("save-load-v2 state-values", "scenes/accept14-b.toml",
         "20", "save-load-v2-state-values"),
    ]
    for name, scene, tick, out_name in legs:
        out = os.path.join(OUT_ROOT, out_name)
        # NOTE: the scene is a POSITIONAL argument (SaveLoadCheck's
        # `scene: PathBuf` carries no #[arg(long)] — same as
        # check_save_load's call); `--scene` is not a flag and clap
        # rejects it.
        r = run_cli(["save-load-check", "--mode", "run", scene,
                     "--tick", tick, "--out", out])
        if r.returncode == 0 and "save-load-check: PASS" in r.stdout:
            ok(name, f"-> rc=0 PASS (snapshot at tick {tick}, traces match)")
        else:
            fail(name,
                 f"-> rc={r.returncode} stdout={r.stdout.strip()[-300:]!r} "
                 f"stderr={r.stderr.strip()[-200:]!r}")
            return
    # Unit tests LAST (see docstring): v1/v2 validate cases, the
    # v1-derivation helper case, and the rule-(7) state-values
    # cases (loop 14 fix-up, acceptance B). No ok line — rc only.
    cargo = shutil.which("cargo") or os.path.expanduser("~/.rust/bin/cargo")
    if not os.path.isfile(cargo):
        fail("save-load-v2 unit tests",
             "-> cargo not found (neither on PATH nor at ~/.rust/bin/cargo)")
        return
    try:
        r = subprocess.run([cargo, "test", "--release", "--lib", "snapshot"],
                           cwd=ROOT, capture_output=True, text=True,
                           timeout=600)
    except subprocess.TimeoutExpired:
        fail("save-load-v2 unit tests", "-> cargo test timed out after 600 s")
        return
    if r.returncode != 0:
        tail = (r.stdout + r.stderr).strip()[-300:]
        fail("save-load-v2 unit tests",
             f"-> rc={r.returncode} {tail!r}")
# --- END LOOP 14 SNAPSHOT V2 (Team 4) --------------------------------------
# --- BEGIN LOOP 11 TRUST (Team T) -------------------------------------------
def check_trust():
    """Perceptual verification + render manifest, end to end.

    Renders orbit in PBR (twice) and in toon, then:
      * `director verify` on the two identical PBR renders -> rc 0 PASS
        (SSIM 1.0, mean abs 0.0);
      * `director verify` PBR vs toon -> rc 1 FAIL (SSIM ~0.6);
      * `director diff --perceptual` on the identical pair -> rc 0,
        SSIM column + `verify: PASS` line present;
      * `director verify-manifest` on a fresh render -> rc 0 MATCH;
      * the same manifest with a forged host_cpu -> rc 2 ENV-MISMATCH;
      * the same manifest with a forged frame hash -> rc 1 MISMATCH;
      * MCP `get_render_manifest` on the fresh render -> MATCH.
    """
    trust_root = os.path.join(OUT_ROOT, "trust")
    os.makedirs(trust_root, exist_ok=True)
    orbit = "scenes/orbit.toml"
    # Fresh renders (1 frame each — the metric needs only frame 0).
    dir_a = os.path.join(trust_root, "orbit-a")
    dir_b = os.path.join(trust_root, "orbit-b")
    _, err_a, ha, na = render_hashes(orbit, 1, dir_a)
    _, err_b, hb, nb = render_hashes(orbit, 1, dir_b)
    if na != 1 or nb != 1 or ha != hb:
        fail("trust verify identical renders",
             f"-> renders disagree before verifying ({ha} vs {hb})")
        return
    # The toon twin: same scene file, style swapped (scene_for_example
    # does the swap; the toon entry's example is the same file).
    toon_mech = {"name": "trust.toon-twin", "example_scene": orbit,
                 "example_style": "toon"}
    toon_scene, _ = scene_for_example(toon_mech)
    dir_toon = os.path.join(trust_root, "orbit-toon")
    _, _, ht, nt = render_hashes(toon_scene, 1, dir_toon)
    if nt != 1:
        fail("trust verify different scene renders",
             "-> toon twin did not render")
        return

    r = run_cli(["verify", dir_a, dir_b])
    if r.returncode == 0 and "verify: PASS" in r.stdout:
        ok("trust verify identical renders",
           "-> rc=0 PASS (SSIM 1.000000, mean abs 0.0000)")
    else:
        fail("trust verify identical renders",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-200:]!r}")

    r = run_cli(["verify", dir_a, dir_toon])
    if r.returncode == 1 and "verify: FAIL" in r.stdout:
        ssim = [l for l in r.stdout.splitlines() if "frame_000000" in l]
        ok("trust verify different scenes fail",
           f"-> rc=1 FAIL {ssim[0].strip() if ssim else ''}")
    else:
        fail("trust verify different scenes fail",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-200:]!r}")

    r = run_cli(["diff", dir_a, dir_b, "--perceptual",
                 "--out", os.path.join(trust_root, "sheet.png")])
    if r.returncode == 0 and "ssim" in r.stdout and "verify: PASS" in r.stdout:
        ok("trust diff --perceptual", "-> rc=0, SSIM column + verify: PASS")
    else:
        fail("trust diff --perceptual",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-200:]!r}")

    # Manifest round-trip on dir_a (rendered above by this binary).
    manifest_path = os.path.join(dir_a, "manifest.json")
    if not os.path.isfile(manifest_path):
        fail("trust manifest round-trip", "-> no manifest.json written")
        return
    r = run_cli(["verify-manifest", dir_a])
    if r.returncode == 0 and "verify-manifest: MATCH" in r.stdout:
        ok("trust manifest round-trip", "-> rc=0 MATCH")
    else:
        fail("trust manifest round-trip",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-200:]!r}")

    # Forged host -> ENV-MISMATCH (rc 2), hashes not compared.
    forged = os.path.join(trust_root, "orbit-forged-host")
    shutil.rmtree(forged, ignore_errors=True)
    shutil.copytree(dir_a, forged)
    with open(os.path.join(forged, "manifest.json")) as f:
        m = json.load(f)
    m["environment"]["host_cpu"] = "Intel Xeon Platinum 8321HC (forged)"
    with open(os.path.join(forged, "manifest.json"), "w") as f:
        json.dump(m, f, indent=2)
    r = run_cli(["verify-manifest", forged])
    if r.returncode == 2 and "ENV-MISMATCH" in r.stdout:
        ok("trust manifest env-mismatch",
           "-> rc=2 ENV-MISMATCH (forged Intel host_cpu)")
    else:
        fail("trust manifest env-mismatch",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-200:]!r}")

    # Forged frame hash -> MISMATCH (rc 1).
    tampered = os.path.join(trust_root, "orbit-tampered-hash")
    shutil.rmtree(tampered, ignore_errors=True)
    shutil.copytree(dir_a, tampered)
    with open(os.path.join(tampered, "manifest.json")) as f:
        m = json.load(f)
    m["frames"][0]["raw_hash"] = "0" * 64
    with open(os.path.join(tampered, "manifest.json"), "w") as f:
        json.dump(m, f, indent=2)
    r = run_cli(["verify-manifest", tampered])
    if r.returncode == 1 and "MISMATCH" in r.stdout:
        ok("trust manifest frame-tamper",
           "-> rc=1 MISMATCH (forged frame hash)")
    else:
        fail("trust manifest frame-tamper",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-200:]!r}")

    # Forged image hash -> MISMATCH (rc 1). Fresh render dir_a is
    # schema 2, so its images map is checked; the forged entry points
    # at the recorded scene file (which exists) with a wrong hash.
    tampered_img = os.path.join(trust_root, "orbit-tampered-image")
    shutil.rmtree(tampered_img, ignore_errors=True)
    shutil.copytree(dir_a, tampered_img)
    with open(os.path.join(tampered_img, "manifest.json")) as f:
        m = json.load(f)
    m["inputs"]["images"] = {m["inputs"]["scene_file"]: "0" * 64}
    with open(os.path.join(tampered_img, "manifest.json"), "w") as f:
        json.dump(m, f, indent=2)
    r = run_cli(["verify-manifest", tampered_img])
    if (r.returncode == 1 and "MISMATCH" in r.stdout
            and "image " in r.stdout and "!= manifest" in r.stdout):
        ok("trust manifest image-tamper",
           "-> rc=1 MISMATCH (forged image hash)")
    else:
        fail("trust manifest image-tamper",
             f"-> rc={r.returncode} stdout={r.stdout.strip()[-200:]!r}")

    # MCP get_render_manifest on the fresh render -> MATCH.
    client = McpClient()
    try:
        client.request("initialize", {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "check-mechanisms-trust", "version": "0.1"},
        })
        client.proc.stdin.write(
            json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        client.proc.stdin.flush()
        resp = client.request("tools/call", {
            "name": "get_render_manifest",
            "arguments": {"renders_dir": dir_a},
        })
        content = resp["result"]["content"]
        text = "".join(c.get("text", "") for c in content)
        payload = json.loads(text)
        status = payload["verification"]["status"]
        if status == "MATCH":
            ok("trust MCP get_render_manifest", "-> MATCH")
        else:
            fail("trust MCP get_render_manifest", f"-> status={status}")
    except Exception as e:
        fail("trust MCP get_render_manifest", f"-> {e}")
    finally:
        client.close()
# --- END LOOP 11 TRUST (Team T) ---------------------------------------------


# --- BEGIN LOOP 12 REALTIME (Team 1) ----------------------------------------
def check_game_loop():
    """Loop 12 §1: render-vs-run equivalence for the 6-frame fixed-step
    scene, plus a windowed smoke test under Xvfb (the window opens,
    live input is sampled, the run exits after --frames ticks and
    writes a valid input log)."""
    scene = "scenes/game-loop-fixed.toml"
    out_render = os.path.join(OUT_ROOT, "game-loop-render")
    out_run = os.path.join(OUT_ROOT, "game-loop-run")
    rc, err, hr, nr = render_hashes(scene, 6, out_render)
    if rc != 0:
        fail("game-loop render-vs-run", f"-> render rc={rc}: {err.strip()[-200:]}")
        return
    rc, err, hu, nu = run_headless_hashes(scene, 6, out_run)
    if rc != 0:
        fail("game-loop render-vs-run", f"-> run rc={rc}: {err.strip()[-200:]}")
        return
    if nr != 6 or nu != 6 or hr != hu:
        fail("game-loop render-vs-run",
             f"-> render {len(hr)} hashes vs run {len(hu)} hashes (equal: {hr == hu})")
        return
    ok("game-loop render-vs-run", "-> 6-frame render and headless run identical")
    if shutil.which("xvfb-run") is None:
        skip("game-loop windowed", "-> xvfb-run not installed")
        return
    out_win = os.path.join(OUT_ROOT, "game-loop-windowed")
    r = subprocess.run(
        ["xvfb-run", "-a", BIN, "run", "--scene", scene,
         "--frames", "6", "--out", out_win],
        cwd=ROOT, capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        fail("game-loop windowed", f"-> rc={r.returncode}: {r.stderr.strip()[-200:]}")
        return
    log_path = os.path.join(out_win, "input-log.json")
    try:
        with open(log_path) as f:
            log = json.load(f)
        assert log["format"] == "director-input-log-v1"
        assert [t["tick"] for t in log["ticks"]] == list(range(6))
        assert all(t["events"] == [] for t in log["ticks"])
    except Exception as e:
        fail("game-loop windowed", f"-> bad input-log.json: {e}")
        return
    ok("game-loop windowed", "-> xvfb run exits 0, input-log.json has ticks 0..5")


def check_input_replay():
    """Loop 12 §2: replaying a run's input log reproduces the run
    exactly — same frame hashes and same state trace."""
    scene = "scenes/input-jump.toml"
    out_a = os.path.join(OUT_ROOT, "input-replay-a")
    out_b = os.path.join(OUT_ROOT, "input-replay-b")
    rc, err, ha, na = run_headless_hashes(scene, 12, out_a)
    if rc != 0:
        fail("input replay", f"-> run rc={rc}: {err.strip()[-200:]}")
        return
    log_path = os.path.join(out_a, "input-log.json")
    if not os.path.isfile(log_path):
        fail("input replay", "-> no input-log.json from the first run")
        return
    log2 = out_b + ".hash.log"
    os.makedirs(os.path.dirname(out_b) or ".", exist_ok=True)
    with open(log2, "w") as logf:
        r = subprocess.run(
            [BIN, "run", "--headless", "--scene", scene, "--frames", "12",
             "--out", out_b, "--hash", "--replay", log_path],
            cwd=ROOT, stdout=logf, stderr=subprocess.PIPE, text=True, timeout=600)
    if r.returncode != 0:
        fail("input replay", f"-> replay rc={r.returncode}: {r.stderr.strip()[-200:]}")
        return
    hb = []
    with open(log2) as logf:
        for line in logf:
            parts = line.split()
            if len(parts) == 2 and parts[0].endswith((".png", ".exr")) and "/frame_" in parts[0]:
                hb.append(parts[1])
    if ha != hb:
        fail("input replay", "-> replay frame hashes differ from the original run")
        return
    ta = os.path.join(out_a, "state-trace.json")
    tb = os.path.join(out_b, "state-trace.json")
    if not (os.path.isfile(ta) and os.path.isfile(tb)) \
            or sha256_file(ta) != sha256_file(tb):
        fail("input replay", "-> state trace differs between original and replay")
        return
    ok("input replay", "-> replay reproduces 12 frames + state trace exactly")


def check_behaviours():
    """Loop 12 §6: behaviour validation errors (each names the invalid
    thing) and the demo scene's state trace (firings land on the
    ticks the scene comments promise)."""
    demo = os.path.join(ROOT, "scenes", "behaviour-demo.toml")
    text = open(demo).read()
    os.makedirs(TMP_ROOT, exist_ok=True)
    cases = [
        # (name, replacement, needle the error must contain)
        ("bad-condition",
         ('condition = { type = "zone", zone = "goal", on = "enter" }',
          'condition = { type = "loop", count = 3 }'), "loop"),
        ("bad-action",
         ('{ type = "set_state", state = "score", value = 1.0 }',
          '{ type = "teleport", state = "score", value = 1.0 }'), "teleport"),
        ("bad-track",
         ('{ type = "set_track_value", track = "key_light_intensity", value = 1500.0 }',
          '{ type = "set_track_value", track = "no_such_track", value = 1500.0 }'),
         "no_such_track"),
        ("bad-state",
         ('{ type = "set_state", state = "score", value = 1.0 }',
          '{ type = "set_state", state = "no_such_state", value = 1.0 }'),
         "no_such_state"),
        ("bad-zone",
         ('condition = { type = "zone", zone = "goal", on = "enter" }',
          'condition = { type = "zone", zone = "no_such_zone", on = "enter" }'),
         "no_such_zone"),
        ("bad-template",
         ('{ type = "spawn", template = "beacon", name = "beacon-1", position = [2.0, 0.8, 0.0] }',
          '{ type = "spawn", template = "no_such_template", name = "beacon-1", position = [2.0, 0.8, 0.0] }'),
         "no_such_template"),
        ("random-without-seed",
         ("seed = 7\n", ""), "seed"),
    ]
    for name, (old, new), needle in cases:
        assert old in text, f"behaviour demo scene changed: {old!r} not found"
        tmp = os.path.join(TMP_ROOT, f"behaviour-{name}.toml")
        open(tmp, "w").write(text.replace(old, new, 1))
        r = run_cli(["run", "--headless", "--scene", tmp, "--frames", "1",
                     "--out", os.path.join(TMP_ROOT, f"behaviour-{name}-out")])
        if r.returncode == 0:
            fail(f"behaviours {name}", "-> invalid scene ran cleanly (want a parse error)")
            return
        if needle not in (r.stderr + r.stdout):
            fail(f"behaviours {name}",
                 f"-> error does not name {needle!r}: {(r.stderr + r.stdout).strip()[-200:]}")
            return
    ok("behaviours validation", "-> 7 invalid scenes hard-error naming the problem")
    # The demo trace: firings on the promised ticks.
    out = os.path.join(OUT_ROOT, "behaviour-demo-trace")
    rc, err, hashes, n = run_headless_hashes("scenes/behaviour-demo.toml", 12, out)
    if rc != 0:
        fail("behaviours trace", f"-> run rc={rc}: {err.strip()[-200:]}")
        return
    try:
        with open(os.path.join(out, "state-trace.json")) as f:
            trace = json.load(f)["ticks"]
        by_tick = {t["tick"]: t for t in trace}
        assert len(trace) == 12, f"{len(trace)} trace ticks, want 12"
        assert by_tick[2]["behaviours_fired"] == ["jump-jingle"]
        assert by_tick[2]["events"] == ["jumped"]
        assert by_tick[3]["behaviours_fired"] == ["score-on-goal", "light-on-score"]
        assert by_tick[3]["state"]["score"] == 1.0
        assert by_tick[3]["audio_triggers"][0]["clip"] == "goal"
        assert by_tick[3]["events"] == ["goal_reached"]
        assert by_tick[4]["behaviours_fired"] == ["light-on-score", "beep-every-four"]
        wobble = by_tick[5]["state"]["wobble"]
        assert 0.0 <= wobble <= 1.0, f"wobble {wobble} outside [0, 1]"
        assert by_tick[5]["behaviours_fired"] == ["light-on-score", "wobble-at-five"]
        assert by_tick[8]["behaviours_fired"] == ["light-on-score", "beep-every-four", "beacon-at-eight"]
        # Player at tick 8: 7 ticks of +x motion (0.7) at the jump peak (y = 1.5).
        # (The move_x axis event is tick 2, so motion runs ticks 2..8
        # inclusive — 7 increments of 0.1. The old comment said 6 ticks /
        # 0.6, which is inconsistent with the scene's own zone-enter
        # claim: entering at tick 3 with the zone starting at x = 0.2
        # already requires motion at tick 2.)
        pos = by_tick[8]["player_position"]
        assert abs(pos[0] - 0.7) < 1e-4 and abs(pos[1] - 1.5) < 1e-4, f"tick-8 pos {pos}"
    except (AssertionError, KeyError, OSError) as e:
        fail("behaviours trace", f"-> trace does not match the scene: {e}")
        return
    ok("behaviours trace", "-> firings, state and player position land on the promised ticks")


def check_level_loading():
    """Loop 12 §9: include == inlined (byte-identical frames),
    verify-manifest from a different CWD (loop-11 (f)), include
    cycles, and unknown templates — all parse-time errors."""
    out_inc = os.path.join(OUT_ROOT, "level-include")
    out_inl = os.path.join(OUT_ROOT, "level-inlined")
    rc, err, ha, na = render_hashes("scenes/level-two-file.toml", 6, out_inc)
    if rc != 0:
        fail("level include==inlined", f"-> include render rc={rc}: {err.strip()[-200:]}")
        return
    rc, err, hb, nb = render_hashes("scenes/level-two-file-inlined.toml", 6, out_inl)
    if rc != 0:
        fail("level include==inlined", f"-> inlined render rc={rc}: {err.strip()[-200:]}")
        return
    if na != 6 or nb != 6 or ha != hb:
        fail("level include==inlined", "-> include and inlined frames differ")
        return
    ok("level include==inlined", "-> 6 frames byte-identical")
    # (f): the manifest's canonical scene path verifies from any CWD.
    r = subprocess.run([BIN, "verify-manifest", os.path.abspath(out_inc)],
                       cwd="/tmp", capture_output=True, text=True, timeout=120)
    if r.returncode != 0 or "MATCH" not in r.stdout:
        fail("level verify-manifest CWD",
             f"-> rc={r.returncode}: {(r.stdout + r.stderr).strip()[-200:]}")
        return
    ok("level verify-manifest CWD", "-> MATCH from /tmp")
    # Include cycle: a <-> b must be a parse-time error naming the cycle.
    os.makedirs(TMP_ROOT, exist_ok=True)
    a = os.path.join(TMP_ROOT, "cycle-a.toml")
    b = os.path.join(TMP_ROOT, "cycle-b.toml")
    open(a, "w").write(
        'name = "cycle-a"\nstyle = "pbr"\nduration_frames = 1\nwidth = 640\nheight = 360\n'
        '[[entity]]\nname = "cube"\nshape = "cube"\nsize = [1.0, 1.0, 1.0]\n'
        'position = [0.0, 0.5, 0.0]\ncolor = [124, 144, 255]\n'
        '[[include]]\npath = "cycle-b.toml"\n')
    open(b, "w").write('[[include]]\npath = "cycle-a.toml"\n')
    r = run_cli(["render", a, "--frames", "1",
                 "--out", os.path.join(TMP_ROOT, "cycle-out")])
    if r.returncode == 0 or "cycle" not in (r.stderr + r.stdout).lower():
        fail("level include-cycle",
             f"-> rc={r.returncode}, no cycle error: {(r.stderr + r.stdout).strip()[-200:]}")
        return
    ok("level include-cycle", "-> cycle is a parse-time error")
    # Unknown template: parse-time error naming the available templates.
    tmp = os.path.join(TMP_ROOT, "bad-template.toml")
    open(tmp, "w").write(
        'name = "bad-template"\nstyle = "pbr"\nduration_frames = 1\nwidth = 640\nheight = 360\n'
        '[[template]]\nname = "marker"\nshape = "sphere"\nsize = [0.25]\ncolor = [255, 200, 0]\n'
        '[[entity]]\nname = "flag"\ntemplate = "no_such_template"\nposition = [0.0, 1.5, 0.0]\n')
    r = run_cli(["render", tmp, "--frames", "1",
                 "--out", os.path.join(TMP_ROOT, "bad-template-out")])
    if r.returncode == 0 or "no_such_template" not in (r.stderr + r.stdout):
        fail("level unknown-template",
             f"-> rc={r.returncode}: {(r.stderr + r.stdout).strip()[-200:]}")
        return
    ok("level unknown-template", "-> unknown template is a parse-time error")


# --- BEGIN LOOP 13 STEPPING (Team Stepping-2) -------------------------------
def _hashes_from_log(log_path):
    """Frame hashes in order from a --hash log file (same parse as
    render_hashes / run_headless_hashes)."""
    hashes = []
    if os.path.isfile(log_path):
        with open(log_path) as log:
            for line in log:
                parts = line.split()
                if len(parts) == 2 and parts[0].endswith((".png", ".exr")) and "/frame_" in parts[0]:
                    hashes.append(parts[1])
    return hashes


def _physics_trace_ball_y(trace_path):
    """Parse a physics state trace: {tick: ball y} for the body named
    'ball'. Lines look like
    `tick 12 ball pos=0.000000,0.512345,0.000000 rot=...`."""
    ys = {}
    with open(trace_path) as f:
        for line in f:
            m = re.match(
                r"tick (\d+) ball pos=(-?[0-9.]+),(-?[0-9.]+),(-?[0-9.]+)", line)
            if m:
                ys[int(m.group(1))] = float(m.group(3))
    return ys


def check_physics_in_run():
    """Loop 13 (stepping): physics steps in headless `director run`.
    The registry entry physics.in-run (run-headless) already pins
    frame 5 + the trace and proves run-twice identity; this check
    proves the ball actually MOVES — run frame 45 differs from
    frame 0 and the run-mode trace shows y falling 2.0 -> ~0.5 —
    and that the render path is untouched (the same assertions on
    the registry render pin's outputs, physics.drop-run). On
    loop-12 code every run-side assertion fails: the run frames are
    all identical and there is no run trace at all (run had no
    --trace and the clock never advanced)."""
    out_run = os.path.join(OUT_ROOT, "physics.in-run-a")
    hashes = _hashes_from_log(out_run + ".hash.log")
    if len(hashes) < 46:
        fail("physics-in-run ball moves",
             f"-> {len(hashes)} run frame hashes, want >= 46 "
             "(registry run-headless check must have run first)")
        return
    if hashes[45] == hashes[0]:
        fail("physics-in-run ball moves",
             "-> run frame 45 hash == frame 0 hash: the ball never "
             "moved (physics clock still paused?)")
        return
    ok("physics-in-run ball moves", "-> run frame 45 differs from frame 0")
    trace_path = os.path.join(out_run, "trace.txt")
    if not os.path.isfile(trace_path):
        fail("physics-in-run trace falls",
             "-> no trace.txt in the run-headless output "
             "(run --trace not threaded?)")
        return
    ys = _physics_trace_ball_y(trace_path)
    if 0 not in ys or 45 not in ys:
        fail("physics-in-run trace falls",
             f"-> trace covers ticks {sorted(ys)[:3]}...{sorted(ys)[-3:]}, "
             "want ticks 0 and 45")
        return
    if abs(ys[0] - 2.0) > 1e-6 or abs(ys[45] - 0.5) > 0.05 \
            or ys[45] > ys[0] - 1.0:
        fail("physics-in-run trace falls",
             f"-> ball y tick 0 = {ys[0]}, tick 45 = {ys[45]} "
             "(want 2.0 -> ~0.5)")
        return
    ok("physics-in-run trace falls",
       f"-> run trace ball y {ys[0]} -> {ys[45]} (rested at ~0.5)")
    # Render side: the registry render pin (physics.drop-run) must
    # show the same fall — the fix must not have moved the render
    # path. Its trace hash is already pinned by check_example; here
    # the movement itself is asserted, so a render regression that
    # kept the hash by luck would still fail.
    out_render = os.path.join(OUT_ROOT, "physics.drop-run")
    rhashes = _hashes_from_log(out_render + ".hash.log")
    if len(rhashes) < 46:
        fail("physics-in-run render untouched",
             f"-> {len(rhashes)} render frame hashes, want >= 46")
        return
    if rhashes[45] == rhashes[0]:
        fail("physics-in-run render untouched",
             "-> render frame 45 hash == frame 0 hash: the render "
             "path regressed (ball no longer falls under render)")
        return
    rtrace = os.path.join(out_render, "trace.txt")
    if not os.path.isfile(rtrace):
        fail("physics-in-run render untouched",
             "-> no trace.txt in the render output")
        return
    rys = _physics_trace_ball_y(rtrace)
    if 0 not in rys or 45 not in rys or abs(rys[0] - 2.0) > 1e-6 \
            or abs(rys[45] - 0.5) > 0.05:
        fail("physics-in-run render untouched",
             f"-> render trace ball y tick 0 = {rys.get(0)}, "
             f"tick 45 = {rys.get(45)} (want 2.0 -> ~0.5)")
        return
    ok("physics-in-run render untouched",
       f"-> render trace ball y {rys[0]} -> {rys[45]}, frames move too")


# --- BEGIN LOOP 14 WINDOWED (Team 1) --------------------------------------
def _windowed_trace_state_counts(trace_path):
    """Count physics state lines (non-event `tick N <name> pos=...`
    lines) per tick. A dict keyed by tick would silently overwrite a
    duplicate tick-0 line set, so the raw lines are counted here."""
    counts = {}
    with open(trace_path) as f:
        for line in f:
            m = re.match(r"tick (\d+) \S+ pos=", line)
            if m:
                tick = int(m.group(1))
                counts[tick] = counts.get(tick, 0) + 1
    return counts


def check_physics_in_windowed(mech):
    """Loop 14 (windowed physics): the same drop scene as
    physics.drop-run / physics.in-run, run under `director run`
    (xvfb) — Avian default scheduling in FixedPostUpdate, unpaused
    clock, wall-clock accumulation capped by --max-steps. Asserts the
    ball actually falls (tick 0/1 = 2.0 EXACT, tick 45 ~= 0.5),
    cross-mode value equality with a self-contained headless
    reference run, input-log + state-trace coverage, the lag
    predicate, and two-run byte identity (a HARD FAIL, not a skip,
    if the second run differs). NO pixel comparison anywhere."""
    if shutil.which("xvfb-run") is None:
        skip("physics-windowed", "-> xvfb-run not installed")
        return
    scene = mech["example_scene"]
    frames = mech.get("example_frames", 60)
    # Self-contained headless reference run (no xvfb).
    out_ref = os.path.join(OUT_ROOT, "physics.windowed-ref")
    trace_ref = os.path.join(out_ref, "trace.txt")
    r = subprocess.run(
        [BIN, "run", "--headless", "--scene", scene,
         "--frames", str(frames), "--out", out_ref,
         "--trace", trace_ref],
        cwd=ROOT, capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        fail("physics-windowed trace falls",
             f"-> headless reference rc={r.returncode}: {r.stderr.strip()[-200:]}")
        return
    if not os.path.isfile(trace_ref):
        fail("physics-windowed trace falls",
             "-> headless reference wrote no trace.txt")
        return
    ref_ys = _physics_trace_ball_y(trace_ref)
    # Windowed run A.
    out_a = os.path.join(OUT_ROOT, "physics.windowed-a")
    trace_a = os.path.join(out_a, "trace.txt")
    ra = subprocess.run(
        ["xvfb-run", "-a", BIN, "run", "--scene", scene,
         "--frames", str(frames), "--out", out_a, "--trace", trace_a],
        cwd=ROOT, capture_output=True, text=True, timeout=600)
    if ra.returncode != 0:
        fail("physics-windowed trace falls",
             f"-> windowed run rc={ra.returncode}: {ra.stdout.strip()[-200:]}")
        return
    if not os.path.isfile(trace_a):
        fail("physics-windowed trace falls",
             "-> no trace.txt from the windowed run")
        return
    try:
        ys = _physics_trace_ball_y(trace_a)
        counts = _windowed_trace_state_counts(trace_a)
        assert set(counts) == set(range(frames)), \
            f"trace covers ticks {sorted(counts)[:3]}...{sorted(counts)[-3:]}, want 0..{frames - 1}"
        assert len(set(counts.values())) == 1, \
            f"state-line counts differ per tick: {sorted(set(counts.values()))}"
        assert 0 in ys and 1 in ys and 45 in ys, \
            f"trace missing ticks 0/1/45: {sorted(ys)[:3]}...{sorted(ys)[-3:]}"
        # EXACT means bitwise == 2.0f32: the spawn pose, untouched by
        # solver arithmetic — no solver step has run, so exact
        # equality is meaningful, not a tolerance accident.
        assert ys[0] == 2.0, f"tick 0 y = {ys[0]}, want exactly 2.0"
        assert ys[1] == 2.0, f"tick 1 y = {ys[1]}, want exactly 2.0 (A3 tick contract)"
        assert abs(ys[45] - 0.5) <= 0.05, f"tick 45 y = {ys[45]}, want ~0.5"
        assert ys[45] < ys[0] - 1.0, f"tick 45 y = {ys[45]} did not fall from {ys[0]}"
        # Cross-mode value check vs the headless reference: ticks 0/1
        # EXACT, ticks 2/34/45 within 1e-6 (computed values, where
        # arithmetic is involved).
        assert ys[0] == ref_ys[0] and ys[1] == ref_ys[1], \
            f"windowed y 0/1 = {ys[0]}/{ys[1]}, reference {ref_ys[0]}/{ref_ys[1]}"
        for tick in (2, 34, 45):
            assert abs(ys[tick] - ref_ys[tick]) <= 1e-6, \
                f"tick {tick}: windowed y = {ys[tick]}, reference {ref_ys[tick]}"
    except (AssertionError, KeyError, OSError) as e:
        fail("physics-windowed trace falls", f"-> {e}")
        return
    ok("physics-windowed trace falls",
       f"-> windowed trace ball y {ys[0]} -> {ys[45]} (== headless reference)")
    # input-log.json + state-trace.json, ticks 0..59.
    try:
        with open(os.path.join(out_a, "input-log.json")) as f:
            log = json.load(f)
        assert log["format"] == "director-input-log-v1"
        assert [t["tick"] for t in log["ticks"]] == list(range(frames))
        assert all(t["events"] == [] for t in log["ticks"])
        with open(os.path.join(out_a, "state-trace.json")) as f:
            trace = json.load(f)["ticks"]
        assert [t["tick"] for t in trace] == list(range(frames))
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("physics-windowed input-log + state-trace", f"-> {e}")
        return
    # Lag predicate: rc 0 + full tick coverage (already asserted
    # above — lag never drops a tick) AND, if the combined output
    # contains the exit line `director run: N lag frames (rendered
    # frames dropped, simulation ticks preserved)`, N parses as an
    # integer >= 1 and the line matches that exact format; absence
    # of the line means zero lag frames. (The per-frame `report_lag`
    # line has a different format and is NOT what is parsed here.)
    # NOTE: the line is searched in `ra.stdout`, NOT `ra.stderr`:
    # xvfb-run merges the child's stderr into stdout
    # (`/usr/bin/xvfb-run:184`, `"$@" 2>&1`), so with
    # capture_output the run's combined output is in stdout and
    # stderr is empty. The design doc's "stderr" wording (§6.5)
    # means the combined run output under xvfb-run.
    m = re.search(
        r"director run: (\d+) lag frames \(rendered frames dropped, "
        r"simulation ticks preserved\)", ra.stdout)
    if m is not None and int(m.group(1)) < 1:
        fail("physics-windowed input-log + state-trace",
             f"-> lag line reports {m.group(1)} lag frames (want >= 1)")
        return
    ok("physics-windowed input-log + state-trace",
       "-> input-log.json + state-trace.json cover ticks "
       f"0..{frames - 1}" + (f", {m.group(1)} lag frames reported" if m else ", no lag"))
    # Second identical xvfb run: byte identity across all three
    # files. Any difference is a HARD FAILURE — it falsifies the
    # §1.1 reproducibility claim; never re-run until it passes.
    out_b = os.path.join(OUT_ROOT, "physics.windowed-b")
    trace_b = os.path.join(out_b, "trace.txt")
    rb = subprocess.run(
        ["xvfb-run", "-a", BIN, "run", "--scene", scene,
         "--frames", str(frames), "--out", out_b, "--trace", trace_b],
        cwd=ROOT, capture_output=True, text=True, timeout=600)
    if rb.returncode != 0:
        fail("physics-windowed trace reproducible",
             f"-> second windowed run rc={rb.returncode}: {rb.stdout.strip()[-200:]}")
        return
    for fname in ("trace.txt", "input-log.json", "state-trace.json"):
        a = os.path.join(out_a, fname)
        b = os.path.join(out_b, fname)
        if not (os.path.isfile(a) and os.path.isfile(b)):
            fail("physics-windowed trace reproducible",
                 f"-> missing {fname} in a windowed run output")
            return
        if open(a, "rb").read() != open(b, "rb").read():
            fail("physics-windowed trace reproducible",
                 f"-> {fname} differs between two identical windowed runs")
            return
    ok("physics-windowed trace reproducible",
       "-> trace.txt + input-log.json + state-trace.json byte-identical across two xvfb runs")


def check_windowed_gameplay():
    """Loop 14 (windowed gameplay/HUD/audio): a windowed `[gameplay]`
    run asserts `state-trace.json` + `trace.jsonl` + `events.json`,
    a HUD-spawned output line, and audio-trigger output lines.
    (xvfb-run merges the child's stderr into stdout, so the lines
    are asserted in the combined output, not in stderr — see the
    lag-predicate note in check_physics_in_windowed.) A
    missing gameplay file, HUD line, or audio line FAILS naming the
    system — that is what makes the §6.6 NO-GO ("windowed App wires
    physics but leaves gameplay/HUD/audio unwired") enforceable.
    NO pixel comparison anywhere. No audio device exists under xvfb
    and none is needed (the plugin warns and runs dry; missing lines
    are a wiring failure, never a device failure)."""
    if shutil.which("xvfb-run") is None:
        skip("windowed-gameplay", "-> xvfb-run not installed")
        return
    # Run 1 (gameplay + HUD).
    scene = "scenes/zone-initial-enter.toml"
    out = os.path.join(OUT_ROOT, "windowed-gameplay")
    r = subprocess.run(
        ["xvfb-run", "-a", BIN, "run", "--scene", scene,
         "--frames", "6", "--out", out],
        cwd=ROOT, capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        fail("windowed-gameplay files+HUD",
             f"-> run rc={r.returncode}: {r.stdout.strip()[-200:]}")
        return
    try:
        with open(os.path.join(out, "state-trace.json")) as f:
            trace = json.load(f)["ticks"]
        by_tick = {t["tick"]: t for t in trace}
        assert [t["tick"] for t in trace] == list(range(6)), \
            f"state-trace ticks {[t['tick'] for t in trace]}, want 0..5"
        assert by_tick[0]["zones"] == {"goal": True}, \
            f"tick-0 zones {by_tick[0]['zones']}, want {{'goal': True}}"
        assert by_tick[0]["state"]["score"] == 0.0, \
            f"tick-0 score {by_tick[0]['state']['score']}, want 0.0"
        assert by_tick[1]["state"]["score"] == 1.0, \
            f"tick-1 score {by_tick[1]['state']['score']}, want 1.0 (behaviour fired)"
        lines = [json.loads(line) for line in open(os.path.join(out, "trace.jsonl"))
                 if line.strip()]
        tlines = {line["tick"]: line for line in lines}
        assert tlines[0]["inside"] == {"goal": True}, \
            f"tick-0 inside {tlines[0]['inside']}, want {{'goal': True}}"
        assert not any(e.startswith("enter:") for e in tlines[0]["events"]), \
            f"tick-0 trace.jsonl carries an enter event: {tlines[0]['events']}"
        assert any(e.startswith("enter:goal:") for e in tlines[1]["events"]), \
            f"tick-1 trace.jsonl has no enter:goal event: {tlines[1]['events']}"
        events = json.load(open(os.path.join(out, "events.json")))["events"]
        assert any(e.get("tick") == 1 and e.get("kind") == "enter:goal"
                   for e in events), \
            f"events.json carries no tick-1 enter:goal event: {events}"
        # xvfb-run merges the child's stderr into stdout (see the
        # lag-predicate note in check_physics_in_windowed), so the
        # HUD line is asserted in r.stdout, not r.stderr.
        assert "director run: windowed HUD spawned: text=1 bars=0 buttons=1" \
            in r.stdout, \
            "output has no HUD-spawned line (HUD never spawned?)"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("windowed-gameplay files+HUD", f"-> {e}")
        return
    ok("windowed-gameplay files+HUD",
       "-> state-trace + trace.jsonl + events.json agree (enter at tick 1), HUD spawned")
    # Run 2 (audio).
    out_audio = os.path.join(OUT_ROOT, "windowed-audio")
    r2 = subprocess.run(
        ["xvfb-run", "-a", BIN, "run", "--scene", "scenes/audio-trigger-log.toml",
         "--frames", "12", "--out", out_audio],
        cwd=ROOT, capture_output=True, text=True, timeout=600)
    if r2.returncode != 0:
        fail("windowed-audio triggers",
             f"-> run rc={r2.returncode}: {r2.stdout.strip()[-200:]}")
        return
    # The scene declares drone (loop) at tick 0 and chime (once) at
    # tick 2; the gate asserts only those first two lines. The
    # tick-6/9 triggers are NOT asserted here (their pan/distance
    # values belong to the headless audio-triggers.json log).
    # `audio-triggers.json` is headless-only and is NOT asserted
    # here; the output line is the windowed observable.
    for needle in ("director run: audio trigger drone at tick 0",
                   "director run: audio trigger chime at tick 2"):
        if needle not in r2.stdout:
            fail("windowed-audio triggers",
                 f"-> output lacks {needle!r} (audio wiring failure, never a device failure)")
            return
    ok("windowed-audio triggers",
       "-> drone tick 0 + chime tick 2 trigger lines present")
# --- END LOOP 14 WINDOWED (Team 1) ----------------------------------------


def check_gameplay_in_run():
    """Loop 13 (stepping): [gameplay] damage / state machines / HUD
    fire in headless `director run`. The registry entry
    gameplay.in-run (run-headless) pins frame 5 + run-twice
    identity; this check proves the damage actually LANDED —
    events.json has the tick-3 damaged event, trace.jsonl shows
    hero hurt at 75 HP from tick 3, and run frame 5 equals the
    render pin (ui.hud-text), i.e. render-vs-run equivalence for
    gameplay. On loop-12 code the run wrote an empty event log,
    the trace stayed idle at 100 HP, and the HUD stayed at HP 100
    (frame 5 hash == frame 0 hash)."""
    out_run = os.path.join(OUT_ROOT, "gameplay.in-run-a")
    ev_path = os.path.join(out_run, "events.json")
    if not os.path.isfile(ev_path):
        fail("gameplay-in-run damage lands",
             "-> no events.json in the run-headless output")
        return
    try:
        events = json.load(open(ev_path))["events"]
        damaged = [e for e in events
                   if e.get("tick") == 3 and e.get("kind") == "damaged"
                   and e.get("target") == "hero"]
        assert len(damaged) == 1, f"{len(damaged)} tick-3 damaged events"
        assert "amount=25" in damaged[0].get("detail", ""), \
            f"damaged detail {damaged[0].get('detail')!r}"
        state_ev = [e for e in events
                    if e.get("tick") == 3 and e.get("kind") == "state"
                    and e.get("target") == "hero"]
        assert len(state_ev) == 1, f"{len(state_ev)} tick-3 state events"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("gameplay-in-run damage lands", f"-> events.json mismatch: {e}")
        return
    ok("gameplay-in-run damage lands",
       "-> events.json has tick-3 damaged (25) + idle->hurt")
    trace_path = os.path.join(out_run, "trace.jsonl")
    if not os.path.isfile(trace_path):
        fail("gameplay-in-run trace hurt",
             "-> no trace.jsonl in the run-headless output")
        return
    try:
        lines = [json.loads(l) for l in open(trace_path) if l.strip()]
        by_tick = {l["tick"]: l for l in lines}
        assert by_tick[2]["health"]["hero"] == 100.0, \
            f"tick-2 health {by_tick[2]['health']}"
        assert by_tick[2]["state"]["hero"] == "idle"
        assert by_tick[3]["health"]["hero"] == 75.0, \
            f"tick-3 health {by_tick[3]['health']}"
        assert by_tick[3]["state"]["hero"] == "hurt"
        assert by_tick[5]["health"]["hero"] == 75.0
        assert by_tick[5]["state"]["hero"] == "hurt"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("gameplay-in-run trace hurt", f"-> trace.jsonl mismatch: {e}")
        return
    ok("gameplay-in-run trace hurt",
       "-> trace.jsonl idle/100 until tick 2, hurt/75 from tick 3")
    # Render-vs-run equivalence: run frame 5 must equal the render
    # pin for the same scene (ui.hud-text in mechanisms.toml).
    hashes = _hashes_from_log(out_run + ".hash.log")
    if len(hashes) < 6:
        fail("gameplay-in-run render==run",
             f"-> {len(hashes)} run frame hashes, want 6")
        return
    if hashes[5] == hashes[0]:
        fail("gameplay-in-run render==run",
             "-> run frame 5 hash == frame 0 hash: the HUD never "
             "refreshed (damage invisible)")
        return
    with open(REGISTRY, "rb") as f:
        reg = tomllib.load(f)
    render_pin = next(
        (m["example_hash"] for m in reg["mechanisms"]
         if m["name"] == "ui.hud-text"), None)
    if render_pin is None:
        fail("gameplay-in-run render==run",
             "-> ui.hud-text pin missing from the registry")
        return
    # The pin is driver-dependent (lavapipe). Compare against THIS
    # host's live ui.hud-text render first (rendered earlier in this
    # gate run), so render-vs-run equivalence is checked on any
    # backend; the pin itself is the ui.hud-text entry's own check.
    live = _hashes_from_log(os.path.join(OUT_ROOT, "ui.hud-text") + ".hash.log")
    ref, label = ((live[5], "live render") if len(live) >= 6
                  else (render_pin, "render pin"))
    if hashes[5] != ref:
        fail("gameplay-in-run render==run",
             f"-> run frame 5 hash {hashes[5][:12]}, {label} "
             f"{ref[:12]} (gameplay renders differ by path)")
        return
    ok("gameplay-in-run render==run",
       f"-> run frame 5 == {label} (HUD 75/hurt on both paths)")
# --- END LOOP 13 STEPPING (Team Stepping-2) -------------------------------


# --- BEGIN LOOP 14 ZONES + TRACES (Team 2) --------------------------------
def _load_state_trace(out):
    """state-trace.json ticks keyed by tick (raises on missing file)."""
    with open(os.path.join(out, "state-trace.json")) as f:
        ticks = json.load(f)["ticks"]
    return {t["tick"]: t for t in ticks}


def _load_trace_jsonl(out):
    """trace.jsonl lines keyed by tick (raises on missing file)."""
    lines = [json.loads(l) for l in open(os.path.join(out, "trace.jsonl"))
             if l.strip()]
    return {l["tick"]: l for l in lines}


def check_zone_initial_enter():
    """Loop 14 (§5.2, §6.5 item 2): a zone the hero spawns inside
    fires `enter` at tick 1 (iff still inside after tick 1's step),
    on BOTH zone systems; tick 0 records containment but emits no
    transition. The leave-during-tick-1 variant fires neither enter
    nor exit on either system."""
    out = os.path.join(OUT_ROOT, "zone-initial-enter")
    r = run_cli(["run", "--headless", "--scene",
                 "scenes/zone-initial-enter.toml", "--frames", "6",
                 "--out", out], timeout=600)
    if r.returncode != 0:
        fail("zone-initial-enter fires at tick 1",
             f"-> run rc={r.returncode}: {(r.stderr or '').strip()[-200:]}")
        return
    try:
        st = _load_state_trace(out)
        tr = _load_trace_jsonl(out)
        assert st[0]["zones"] == {"goal": True}, \
            f"tick-0 state zones {st[0]['zones']}"
        assert st[0]["behaviours_fired"] == [], \
            f"tick-0 behaviours {st[0]['behaviours_fired']}"
        assert tr[0]["inside"] == {"goal": True}, \
            f"tick-0 trace inside {tr[0]['inside']}"
        assert tr[0]["zones"] == tr[0]["inside"], \
            f"tick-0 zones mirror {tr[0]['zones']} != inside {tr[0]['inside']}"
        assert not any(e.startswith("enter:") or e.startswith("exit:")
                       for e in tr[0]["events"]), \
            f"tick-0 trace events {tr[0]['events']}"
        assert "score-on-goal" in st[1]["behaviours_fired"], \
            f"tick-1 behaviours {st[1]['behaviours_fired']}"
        assert st[1]["state"]["score"] == 1.0, \
            f"tick-1 score {st[1]['state']}"
        assert st[1]["machine_state"] == {"hero": "inside"}, \
            f"tick-1 machine_state {st[1]['machine_state']}"
        assert any(e.startswith("enter:goal:") for e in tr[1]["events"]), \
            f"tick-1 trace events {tr[1]['events']}"
        assert "state:hero:idle->inside on enter:goal" in tr[1]["events"], \
            f"tick-1 trace events {tr[1]['events']}"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("zone-initial-enter fires at tick 1", f"-> traces mismatch: {e}")
        return
    ok("zone-initial-enter fires at tick 1",
       "-> tick 0 inside=true, no transition; tick 1 enter:goal on both systems")
    # Cancel case: hero leaves during tick 1 — no enter, no exit.
    out_leave = os.path.join(OUT_ROOT, "zone-initial-leave")
    r = run_cli(["run", "--headless", "--scene",
                 "scenes/zone-initial-leave.toml", "--frames", "6",
                 "--out", out_leave], timeout=600)
    if r.returncode != 0:
        fail("zone-initial-leave cancels",
             f"-> run rc={r.returncode}: {(r.stderr or '').strip()[-200:]}")
        return
    try:
        st = _load_state_trace(out_leave)
        tr = _load_trace_jsonl(out_leave)
        for tick, line in sorted(tr.items()):
            assert not any(e.startswith("enter:") or e.startswith("exit:")
                           for e in line["events"]), \
                f"tick {tick} trace events {line['events']}"
        for tick, entry in sorted(st.items()):
            assert entry["behaviours_fired"] == [], \
                f"tick {tick} behaviours {entry['behaviours_fired']}"
            assert entry["state"]["score"] == 0.0, \
                f"tick {tick} score {entry['state']}"
        assert all(entry["machine_state"] == {"hero": "idle"}
                   for entry in st.values()), \
            "machine_state left idle on some tick"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("zone-initial-leave cancels", f"-> traces mismatch: {e}")
        return
    ok("zone-initial-leave cancels",
       "-> no enter and no exit on any tick, either trace")


def check_trace_agreement():
    """Loop 14 (§5.2, §6.5 item 3): state-trace.json `zones` is the
    union of both zone systems and agrees with trace.jsonl
    `zones`/`inside` on every tick; health / machine_state match
    across the two files. The [[zone]]-only scene asserts the
    DOCUMENTED different values (state-trace.json is authoritative
    for [[zone]] containment; trace.jsonl `zones` stays {})."""
    out = os.path.join(OUT_ROOT, "trace-agreement")
    r = run_cli(["run", "--headless", "--scene",
                 "scenes/zone-both-systems.toml", "--frames", "6",
                 "--out", out], timeout=600)
    if r.returncode != 0:
        fail("trace-agreement zones agree",
             f"-> run rc={r.returncode}: {(r.stderr or '').strip()[-200:]}")
        return
    try:
        st = _load_state_trace(out)
        tr = _load_trace_jsonl(out)
        assert sorted(st) == sorted(tr) == [0, 1, 2, 3, 4, 5], \
            f"tick coverage state {sorted(st)} trace {sorted(tr)}"
        for tick in range(6):
            assert st[tick]["zones"] == tr[tick]["zones"] == tr[tick]["inside"], \
                (f"tick {tick}: state zones {st[tick]['zones']} vs trace "
                 f"zones {tr[tick]['zones']} vs inside {tr[tick]['inside']}")
        # The scene's own timing: enter tick 2, exit tick 4.
        assert st[1]["zones"] == {"gate": False} and st[2]["zones"] == {"gate": True} \
            and st[4]["zones"] == {"gate": False}, \
            f"zones timeline {[st[t]['zones'] for t in range(6)]}"
        assert any(e.startswith("enter:gate:") for e in tr[2]["events"]), \
            f"tick-2 trace events {tr[2]['events']}"
        assert any(e.startswith("exit:gate:") for e in tr[4]["events"]), \
            f"tick-4 trace events {tr[4]['events']}"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("trace-agreement zones agree", f"-> traces mismatch: {e}")
        return
    ok("trace-agreement zones agree",
       "-> state-trace zones == trace zones == trace inside, every tick")
    # [[zone]]-only case (folded into ok line 1's check; no own line):
    # state-trace.json zones {"goal": true} from tick 0 while
    # trace.jsonl zones is {} on every tick — state-trace.json is
    # authoritative for [[zone]] containment.
    out_only = os.path.join(OUT_ROOT, "zone-only-coverage")
    r = run_cli(["run", "--headless", "--scene",
                 "scenes/zone-only-coverage.toml", "--frames", "6",
                 "--out", out_only], timeout=600)
    if r.returncode != 0:
        fail("trace-agreement health+machine agree",
             f"-> zone-only run rc={r.returncode}: "
             f"{(r.stderr or '').strip()[-200:]}")
        return
    try:
        st_only = _load_state_trace(out_only)
        tr_only = _load_trace_jsonl(out_only)
        for tick in range(6):
            assert st_only[tick]["zones"] == {"goal": True}, \
                (f"tick {tick} state zones {st_only[tick]['zones']} "
                 "(state-trace.json is authoritative for [[zone]] containment)")
            assert tr_only[tick]["zones"] == {}, \
                f"tick {tick} trace zones {tr_only[tick]['zones']}"
        assert tr_only[5]["health"]["hero"] == 75.0, \
            f"tick-5 trace health {tr_only[5]['health']}"
        # Health + machine_state agree across the two files on the
        # both-systems scene. HEALTH HALF IS VACUOUS HERE: that scene
        # declares no Health component and no damage, so health is
        # {} on every tick in both files; only machine_state carries
        # signal (hero idle -> inside at the tick-2 enter, back to
        # idle at the tick-4 exit).
        for tick in range(6):
            # state-trace.json omits `health` / `machine_state` when
            # empty (TraceEntry skip_serializing_if, §5.2) while
            # trace.jsonl always writes them — a missing key IS the
            # empty map here, so .get(..., {}) is the empty-equals-
            # empty comparison the doc specifies for this scene.
            assert st[tick].get("health", {}) == tr[tick]["health"], \
                (f"tick {tick}: state health "
                 f"{st[tick].get('health', {})} vs "
                 f"trace health {tr[tick]['health']}")
            assert st[tick].get("machine_state", {}) == tr[tick]["state"], \
                (f"tick {tick}: state machine_state "
                 f"{st[tick].get('machine_state', {})} vs trace state {tr[tick]['state']}")
        assert st[1]["machine_state"] == {"hero": "idle"} \
            and st[2]["machine_state"] == {"hero": "inside"} \
            and st[4]["machine_state"] == {"hero": "idle"}, \
            f"machine timeline {[st[t]['machine_state'] for t in range(6)]}"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("trace-agreement health+machine agree", f"-> traces mismatch: {e}")
        return
    ok("trace-agreement health+machine agree",
       "-> health + machine_state match across files every tick (health empty==empty here)")


# Loop 14 A4 probe (§5.3 A4, §6.5 item 4, REDESIGNED Round 6):
# the MEASURED f32 x position and inside/outside reading at tick 5
# AND ticks 15-17 of scenes/zone-boundary-float.toml, read from
# state-trace.json (player_position + zones). The axis event starts
# at tick 1 (a tick-0 event is sampled during the 10 pre-roll steps
# and overshoots the far face by 1.0 before tick 1; §6.2), so the
# position after tick N is -1.0 + 0.1*N while the axis is held;
# the axis is released at tick 16, so ticks 16-17 rest at the
# tick-15 far-face position. MEASURED (design doc §17 /
# Appendix B B10, release binary at HEAD 097ea2e): tick 5 x=-0.5,
# face=True (near face — the accumulated f32 value after 5 steps
# is -0.49999994, inside the inclusive face); ticks 15-17 x=0.5,
# face=False (far face — the accumulated f32 value after 15 steps
# is 0.50000024, so the inclusive <= 0.5 test fails while the
# trace's round6 display reads 0.5). The two readings at the same
# nominal |0.5| with OPPOSITE outcomes ARE the probe signal.
BOUNDARY_FLOAT_X = {
    5: -0.5,
    15: 0.5,
    16: 0.5,
    17: 0.5,
}
BOUNDARY_FLOAT_INSIDE = {
    5: True,
    15: False,
    16: False,
    17: False,
}


def check_zone_boundary_float():
    """Loop 14 (§5.2, §6.5 item 4): the A4 probe — hero driven by
    accumulated axis motion to an intended x=-0.5 at tick 5 (near
    face, INSIDE) and x=0.5 at ticks 15-17 (far face, OUTSIDE).
    Asserts the MEASURED f32 x and the inside/outside reading at
    tick 5 AND ticks 15-17, exactly as recorded above."""
    out = os.path.join(OUT_ROOT, "zone-boundary-float")
    r = run_cli(["run", "--headless", "--scene",
                 "scenes/zone-boundary-float.toml", "--frames", "18",
                 "--out", out], timeout=600)
    if r.returncode != 0:
        fail("zone-boundary-float probe matches §17",
             f"-> run rc={r.returncode}: {(r.stderr or '').strip()[-200:]}")
        return
    try:
        st = _load_state_trace(out)
        for tick in (5, 15, 16, 17):
            x = st[tick]["player_position"][0]
            inside = st[tick]["zones"]["face"]
            assert x == BOUNDARY_FLOAT_X[tick], \
                f"tick {tick} x {x!r}, want {BOUNDARY_FLOAT_X[tick]!r}"
            assert inside == BOUNDARY_FLOAT_INSIDE[tick], \
                f"tick {tick} face inside {inside!r}, want {BOUNDARY_FLOAT_INSIDE[tick]!r}"
    except (AssertionError, KeyError, ValueError, OSError) as e:
        fail("zone-boundary-float probe matches §17", f"-> trace mismatch: {e}")
        return
    ok("zone-boundary-float probe matches §17",
       f"-> x tick 5 {st[5]['player_position'][0]}, ticks 15-17 "
       f"{[st[t]['player_position'][0] for t in (15, 16, 17)]}, "
       f"face inside tick 5 {st[5]['zones']['face']}, ticks 15-17 "
       f"{[st[t]['zones']['face'] for t in (15, 16, 17)]}")
# --- END LOOP 14 ZONES + TRACES (Team 2) ----------------------------------


# --- BEGIN LOOP 13 WAVE (Team Wave-2) -------------------------------------
def check_loop13_wave():
    """Loop 13 (wave): the kinematic character controller, mouse-look
    and the TOML-simulated gamepad path — state-trace assertions
    against the measured values (the trace is the primary gate for
    simulation; the frame pins live in the registry) plus the
    parse-time validation errors for the new tables."""
    scenes = {
        "character-fall": "scenes/character-fall.toml",
        "character-slide": "scenes/character-slide.toml",
        "character-jump": "scenes/character-jump.toml",
        "input-mouse-look": "scenes/input-mouse-look.toml",
        "input-gamepad-timeline": "scenes/input-gamepad-timeline.toml",
    }
    traces = {}
    for name, scene in scenes.items():
        out = os.path.join(OUT_ROOT, f"loop13-{name}")
        rc, err, hashes, n = run_headless_hashes(scene, 12, out)
        if rc != 0:
            fail(f"loop13 {name}", f"-> run rc={rc}: {err.strip()[-200:]}")
            return
        try:
            with open(os.path.join(out, "state-trace.json")) as f:
                traces[name] = {t["tick"]: t for t in json.load(f)["ticks"]}
        except (OSError, KeyError, ValueError) as e:
            fail(f"loop13 {name}", f"-> bad state-trace.json: {e}")
            return
    try:
        # character-fall: spawn state at tick 0, landed (y = 0.5,
        # velocity zeroed, grounded) from tick 9 on. (The spike's
        # hand computation said tick 10; the measured f32 arithmetic
        # lands one tick earlier — the gate asserts the measured
        # values, not the hand computation.)
        fall = traces["character-fall"]
        assert fall[0]["player_position"] == [0.0, 1.0, 0.0]
        assert fall[0]["character_velocity"] == [0.0, 0.0, 0.0]
        assert fall[0]["character_grounded"] is False
        for tick in (9, 10, 11):
            assert fall[tick]["player_position"] == [0.0, 0.5, 0.0], f"fall tick {tick}"
            assert fall[tick]["character_velocity"] == [0.0, 0.0, 0.0]
            assert fall[tick]["character_grounded"] is True
        # character-slide: diagonal walk reaches the wall face at
        # tick 5 (x = 0.5), then slides along it — X blocked
        # (velocity x = 0) while Z still moves 0.1/tick.
        slide = traces["character-slide"]
        assert slide[5]["player_position"] == [0.5, 0.5, 0.5]
        assert slide[6]["player_position"] == [0.5, 0.5, 0.6]
        assert slide[6]["character_velocity"] == [0.0, 0.0, 6.0]
        assert slide[11]["player_position"] == [0.5, 0.5, 1.1]
        assert slide[11]["character_grounded"] is True
        # character-jump: grounded at tick 1 (the tick the jump is
        # pressed), near the apex at tick 11 (y in (0.75, 0.85),
        # still rising, not grounded).
        jump = traces["character-jump"]
        assert jump[1]["character_grounded"] is True
        pos11 = jump[11]["player_position"]
        vel11 = jump[11]["character_velocity"]
        assert 0.75 < pos11[1] < 0.85, f"jump tick-11 y {pos11[1]}"
        assert vel11[1] > 0.0, f"jump tick-11 vy {vel11[1]}"
        assert jump[11]["character_grounded"] is False
        # input-mouse-look: baseline tick 1 (no delta), +0.2 x per
        # tick at ticks 2-3 (72 deg yaw), -0.2 y at tick 4
        # (+36 deg pitch). f32 rounding gives 71.99999 / 35.999996.
        look = traces["input-mouse-look"]
        assert look[1]["mouse_look"] == [0.0, 0.0]
        assert abs(look[3]["mouse_look"][0] - 72.0) < 1e-3
        assert look[3]["mouse_look"][1] == 0.0
        assert abs(look[11]["mouse_look"][0] - 72.0) < 1e-3
        assert abs(look[11]["mouse_look"][1] - 36.0) < 1e-3
        # input-gamepad-timeline: stick drives +x from tick 1
        # (behaviour fires, state set), South jumps at tick 2
        # (behaviour fires, event emitted), apex at tick 8
        # (x = 0.8, y = 1.5), and the stick release at tick 10
        # stops the +x motion (x stays 0.9).
        pad = traces["input-gamepad-timeline"]
        assert pad[1]["state"]["stick"] == 1.0
        assert pad[1]["behaviours_fired"] == ["stick-active"]
        assert pad[2]["behaviours_fired"] == ["pad-jumped", "stick-active"]
        assert pad[2]["events"] == ["pad-jumped"]
        pos8 = pad[8]["player_position"]
        assert abs(pos8[0] - 0.8) < 1e-4 and abs(pos8[1] - 1.5) < 1e-4, f"pad tick-8 pos {pos8}"
        assert pad[10]["player_position"][0] == 0.9
    except (AssertionError, KeyError) as e:
        fail("loop13 traces", f"-> trace does not match the scene: {e}")
        return
    ok("loop13 traces", "-> fall/slide/jump/look/gamepad traces match the measured values")
    # Validation errors: each invalid scene must hard-error naming
    # the problem. Built by text replacement on the valid scenes,
    # like check_behaviours.
    os.makedirs(TMP_ROOT, exist_ok=True)
    fall_text = open(os.path.join(ROOT, "scenes", "character-fall.toml")).read()
    slide_text = open(os.path.join(ROOT, "scenes", "character-slide.toml")).read()
    pad_text = open(os.path.join(ROOT, "scenes", "input-gamepad-timeline.toml")).read()
    cases = [
        ("translation-track-on-player", fall_text,
         ('[character]\ngravity = 40.0',
          '[character]\ngravity = 40.0\n\n[[track]]\nname = "player_move"\nkind = "translation"\ntarget = "player"\n[[track.keyframes]]\nframe = 0\nvalue = [0.0, 1.0, 0.0]'),
         "translation track"),
        ("jump-ticks-with-character", fall_text,
         ('[input]\nplayer = "player"',
          '[input]\nplayer = "player"\njump_ticks = 6'),
         "jump_ticks"),
        ("rotated-static-collider", fall_text,
         ('color = [200, 200, 200]\n[entity.collider]\nshape = "cuboid"',
          'color = [200, 200, 200]\nrotation = [0.0, 45.0, 0.0]\n[entity.collider]\nshape = "cuboid"'),
         "rotated"),
        ("ball-non-uniform-scale", fall_text,
         ('color = [200, 200, 200]\n[entity.collider]\nshape = "cuboid"',
          'color = [200, 200, 200]\nscale = [1.0, 2.0, 1.0]\n[entity.collider]\nshape = "ball"\nsize = [1.0]'),
         "non-uniform scale"),
        ("bad-jump-button", fall_text,
         ('[input]\nplayer = "player"',
          '[input]\nplayer = "player"\njump_button = "Nope"'),
         "jump_button"),
        ("bad-gamepad-axis", slide_text,
         ('move_x_axis = "move_x"',
          'move_x_axis = "gamepad:Nope"'),
         "gamepad"),
        ("bad-gamepad-button-condition", pad_text,
         ('condition = { type = "input_event", gamepad_button = "South", action = "press" }',
          'condition = { type = "input_event", gamepad_button = "Nope", action = "press" }'),
         "gamepad_button"),
        ("character-player-disagrees", fall_text,
         ('[character]\ngravity = 40.0',
          '[character]\nplayer = "ground"\ngravity = 40.0'),
         "disagrees"),
    ]
    for name, text, (old, new), needle in cases:
        assert old in text, f"loop13 base scene changed: {old!r} not found"
        tmp = os.path.join(TMP_ROOT, f"loop13-{name}.toml")
        open(tmp, "w").write(text.replace(old, new, 1))
        r = run_cli(["run", "--headless", "--scene", tmp, "--frames", "1",
                     "--out", os.path.join(TMP_ROOT, f"loop13-{name}-out")])
        if r.returncode == 0:
            fail(f"loop13 {name}", "-> invalid scene ran cleanly (want a parse error)")
            return
        if needle not in (r.stderr + r.stdout):
            fail(f"loop13 {name}",
                 f"-> error does not name {needle!r}: {(r.stderr + r.stdout).strip()[-200:]}")
            return
    ok("loop13 validation", "-> 8 invalid scenes hard-error naming the problem")
    # [character] in a fragment is a parse-time error (root-only).
    frag = os.path.join(TMP_ROOT, "loop13-frag.toml")
    open(frag, "w").write('[character]\ngravity = 20.0\n')
    root = os.path.join(TMP_ROOT, "loop13-frag-root.toml")
    open(root, "w").write(
        'name = "loop13-frag-root"\nstyle = "pbr"\nduration_frames = 1\nwidth = 640\nheight = 360\n'
        '[[entity]]\nname = "cube"\nshape = "cube"\nsize = [1.0, 1.0, 1.0]\n'
        'position = [0.0, 0.5, 0.0]\ncolor = [124, 144, 255]\n'
        '[[include]]\npath = "loop13-frag.toml"\n')
    r = run_cli(["run", "--headless", "--scene", root, "--frames", "1",
                 "--out", os.path.join(TMP_ROOT, "loop13-frag-out")])
    if r.returncode == 0 or "character" not in (r.stderr + r.stdout):
        fail("loop13 character-in-fragment",
             f"-> rc={r.returncode}: {(r.stderr + r.stdout).strip()[-200:]}")
        return
    ok("loop13 character-in-fragment", "-> [character] in a fragment is a parse-time error")
    # `director render` of a [character] scene hard-errors (run-only).
    r = run_cli(["render", os.path.join(ROOT, "scenes", "character-fall.toml"),
                 "--frames", "1", "--out", os.path.join(TMP_ROOT, "loop13-render-out")])
    if r.returncode == 0 or "director run" not in (r.stderr + r.stdout):
        fail("loop13 render-refuses-character",
             f"-> rc={r.returncode}: {(r.stderr + r.stdout).strip()[-200:]}")
        return
    ok("loop13 render-refuses-character", "-> director render of a [character] scene hard-errors")


# --- END LOOP 12 REALTIME (Team 1) ------------------------------------------


def main():
    if not os.path.isfile(BIN):
        print(f"error: binary not found: {BIN} (set DIRECTOR_BIN)", file=sys.stderr)
        return 1
    if not os.path.isfile(REGISTRY):
        print(f"error: registry not found: {REGISTRY}", file=sys.stderr)
        return 1
    with open(REGISTRY, "rb") as f:
        reg = tomllib.load(f)
    try:
        check_schema(reg)
        check_mcp_tools(reg)
        for mech in reg["mechanisms"]:
            check_example(mech)
        # --- LOOP 14 WINDOWED (Team 1) ---
        # check_physics_in_windowed ran above, via the check_example
        # dispatch on the physics.windowed-run entry; its companion
        # windowed-gameplay check is standalone (not registry-routed).
        check_windowed_gameplay()
        check_style_params(reg)
        # --- LOOP 14 RENUMBER (Team 3) ---
        check_section_numbers()
        check_shader_patch(reg)
        check_loop15_speedlines()
        # --- LOOP 15 HALFTONE (Team 2) ---
        # Wired after check_loop15_speedlines() per the merge order
        # (Team 1 -> Team 2 -> Team 3).
        check_loop15_halftone()
        # --- LOOP 12 AUDIO (Team 4) ---
        check_audio(reg)
        # --- LOOP 11 TRUST (Team T) ---
        check_trust()
        # --- LOOP 12 REALTIME (Team 1) ---
        check_game_loop()
        check_input_replay()
        check_behaviours()
        check_level_loading()
        # --- LOOP 13 STEPPING (Team Stepping-2) ---
        check_physics_in_run()
        check_gameplay_in_run()
        # --- LOOP 14 ZONES + TRACES (Team 2) ---
        check_zone_initial_enter()
        check_trace_agreement()
        check_zone_boundary_float()
        # --- LOOP 13 WAVE (Team Wave-2) ---
        check_loop13_wave()
        # --- LOOP 12 UI-STATE (Team 5) ---
        check_save_load()
        # --- LOOP 14 SNAPSHOT V2 (Team 4) ---
        check_save_load_v2()
    finally:
        shutil.rmtree(TMP_ROOT, ignore_errors=True)
    print(f"\nCHECK-MECHANISMS: {len(PASSES)} passed, "
          f"{len(SKIPPED)} skipped, {len(ENV_MISMATCHES)} env-mismatch, "
          f"{len(FAILURES)} failed")
    if ENV_MISMATCHES:
        print("ENV-MISMATCH: " + ", ".join(ENV_MISMATCHES))
    if FAILURES:
        print("FAILED: " + ", ".join(FAILURES))
        return 1
    if ENV_MISMATCHES:
        # No pixel failures, but the environment moved under the pins:
        # distinct exit code so a caller can tell "wrong host" (fix by
        # re-rendering on the manifest's host) from "wrong pixels".
        print("CHECK-MECHANISMS ENV-MISMATCH (exit 2)")
        return 2
    print("CHECK-MECHANISMS OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
