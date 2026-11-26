#!/usr/bin/env python3
"""Model gate: one command that re-runs every check that needs the glTF
sample models (see docs/models.md).

  1. The models are present and match their pinned SHA-256
     (scripts/fetch-models.sh --check; with --fetch, downloads first).
  2. The Rust tests that read the models (`cargo test --release model`,
     both the lib and the bin targets). Skipped with --no-cargo.
  3. Every scene under scenes/ and scenes/gltf/ that references a
     model (`model = "..."`):
       * a negative scene (name ends in "-neg") must exit 1 and write
         no frame;
       * every other scene renders frame 0 twice, byte-identical, and
         (when duration_frames > 1) a late frame K = min(duration - 1,
         12 * fps / 24) twice, byte-identical (half a second in);
       * a scene that plays a clip (an `animation =` key or an
         [[animation]] table) must show a different frame at K than at
         frame 0 (the model moves; for gltf-morph-cube.toml this is the
         morph-target check: the clip animates only morph weights);
         a param track on a clip, a morph target or a bone
         (`entity.<m>.clip.* / .morph.* / .bone.*`, WP-E) counts as
         playing;
       * a character-rig scene (WP-E: a fade / stop_frame / mask /
         time_offset key, a clip / morph / bone param track, or a
         `parent = "<model>/<node>"` attachment, or a WP-J1 [[spring]]
         chain, whose shard must re-simulate the skipped frames) also renders frames
         0..K in one run, and its frame K must equal the --frame-range
         K..K render (the pose at frame N is a pure function of N);
       * a step scene (STEP_SCENES: every rig track steps at one frame
         S and nothing else moves) renders all its frames: frames
         before S must equal frame 0, frames from S on must equal frame
         S, and S - 1 must differ from S. A pose track, mirror image or
         attachment one frame early or late breaks it. With a baked
         probe, the probe texels baked at bake_frame S - 1 must differ
         from those at S, and those at S must equal those at the last
         frame (the capture sees the pose of its own frame).

Pinned pixel hashes are NOT compared here: they are host-dependent
(see docs/determinism.md). scripts/check-mechanisms.py compares the
gltf.* pins on the pin host.

usage: python3 scripts/check-models.py [--fetch] [--no-cargo] [--keep DIR]

BIN: set DIRECTOR_BIN to use a different binary (default
./target/release/director). Renders go to a temporary directory
(removed at the end unless --keep DIR is given).
Exit 0 iff every check passes.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.abspath(os.environ.get(
    "DIRECTOR_BIN", os.path.join(ROOT, "target", "release", "director")))
# The asset root: a binary outside <root>/target/<profile> cannot find
# assets/ on its own (see bootstrap_asset_root in src/main.rs).
os.environ.setdefault("CARGO_MANIFEST_DIR", ROOT)
HASH_RE = re.compile(r"frame_(\d+)\.png\s+([0-9a-f]{64})")

FAILURES = []


def ok(name, detail=""):
    print(f"PASS  {name} {detail}".rstrip(), flush=True)


def fail(name, detail=""):
    FAILURES.append(name)
    print(f"FAIL  {name} {detail}".rstrip(), flush=True)


def last_line(text):
    lines = [l for l in text.splitlines() if l.strip()]
    return lines[-1][:300] if lines else ""


def render(scene, out, args):
    """Render; return (rc, {frame: hash}, stderr)."""
    p = subprocess.run([BIN, "render", scene, "--out", out, "--hash", *args],
                       cwd=ROOT, capture_output=True, text=True)
    hashes = {int(f): h for f, h in HASH_RE.findall(p.stdout)}
    return p.returncode, hashes, p.stderr


def frame_hash(scene, out, k):
    """Hash of frame k. Scenes that refuse --frame-range (gameplay state
    is history-dependent) render frames 0..k instead."""
    rc, hashes, err = render(scene, out, ["--frame-range", str(k), str(k)])
    if rc != 0 and "--frame-range" in err:
        shutil.rmtree(out, ignore_errors=True)
        rc, hashes, err = render(scene, out, ["--frames", str(k + 1)])
    if rc != 0:
        return None, f"rc {rc}: {last_line(err)}"
    if k not in hashes:
        return None, f"no hash for frame {k}"
    return hashes[k], ""


RIG_RE = re.compile(
    r'^\s*(fade_in|fade_out|stop_frame|time_offset|bones|exclude_bones|bone_mode|morph_mode)\s*='
    r'|^\s*target\s*=\s*"entity\.[^"]+\.(clip|morph|bone)\.'
    r'|^\s*parent\s*=\s*"[^"/]+/'
    r'|^\s*\[\[spring\]\]', re.M)
RIG_TRACK_RE = re.compile(r'^\s*target\s*=\s*"entity\.[^"]+\.(clip|morph|bone)\.', re.M)


# WP-E step scenes: scene path -> the frame every rig track steps at.
STEP_SCENES = {os.path.join("scenes", "gltf", "gltf-rig-probe-reflector.toml"): 4}


def probe_texels(scene_text, bake_frame, out):
    """Render frame 0 of `scene_text` with bake_frame replaced; return
    the first baked probe's texel hash from the manifest."""
    os.makedirs(out, exist_ok=True)
    path = os.path.join(out, "scene.toml")
    with open(path, "w", encoding="utf-8") as f:
        f.write(re.sub(r"^bake_frame = \d+$", f"bake_frame = {bake_frame}", scene_text, flags=re.M))
    rc, _, err = render(path, os.path.join(out, "r"), ["--frames", "1"])
    if rc != 0:
        return None
    import json
    m = json.load(open(os.path.join(out, "r", "manifest.json"), encoding="utf-8"))
    return m["inputs"]["bake"]["probes"][0]["texels_sha256"]


def check_step_scene(path, text, step, base):
    dur = int(tomllib.loads(text).get("duration_frames", 1))
    rc, hashes, err = render(path, base + "-step", ["--frames", str(dur)])
    if rc != 0 or len(hashes) != dur:
        fail(f"{path} step", f"rc {rc}: {last_line(err)}")
        return
    early = [f for f in range(step) if hashes[f] != hashes[0]]
    late = [f for f in range(step, dur) if hashes[f] != hashes[step]]
    if early or late or hashes[step - 1] == hashes[step]:
        fail(f"{path} step", f"frames changing outside frame {step}: {early + late}; "
             f"frame {step - 1} {'==' if hashes[step - 1] == hashes[step] else '!='} frame {step}")
        return
    detail = f"frames 0..{step - 1} equal, {step}..{dur - 1} equal, {step - 1} != {step}"
    if re.search(r'^source\s*=\s*"bake"', text, re.M):
        t = {f: probe_texels(text, f, f"{base}-bake{f}") for f in (step - 1, step, dur - 1)}
        if None in t.values() or t[step - 1] == t[step] or t[step] != t[dur - 1]:
            fail(f"{path} bake frame", f"probe texels at bake_frame {step - 1} / {step} / {dur - 1}: "
                 + " / ".join((v or "none")[:12] for v in t.values()))
            return
        detail += f"; baked probe at {step - 1} != {step} == {dur - 1}"
    ok(f"{path} step", detail)


def model_scenes():
    out = []
    for sub in ("scenes", os.path.join("scenes", "gltf")):
        d = os.path.join(ROOT, sub)
        for f in sorted(os.listdir(d)):
            if not f.endswith(".toml"):
                continue
            path = os.path.join(sub, f)
            text = open(os.path.join(ROOT, path), encoding="utf-8").read()
            if re.search(r'^\s*model\s*=\s*"', text, re.M):
                out.append((path, text))
    return out


def main():
    argv = sys.argv[1:]
    keep = None
    if "--keep" in argv:
        keep = os.path.abspath(argv[argv.index("--keep") + 1])
    unknown = [a for i, a in enumerate(argv)
               if a not in ("--fetch", "--no-cargo", "--keep")
               and not (i > 0 and argv[i - 1] == "--keep")]
    if unknown:
        print(__doc__, file=sys.stderr)
        sys.exit(2)

    # 1. Models.
    fetch = [os.path.join(ROOT, "scripts", "fetch-models.sh")]
    if "--fetch" not in argv:
        fetch.append("--check")
    p = subprocess.run(fetch, cwd=ROOT, capture_output=True, text=True)
    if p.returncode != 0:
        fail("models", last_line(p.stderr) or last_line(p.stdout))
        print("model gate: models missing or wrong; run ./scripts/fetch-models.sh",
              file=sys.stderr)
        sys.exit(1)
    ok("models", last_line(p.stdout))

    # 2. Rust tests that read the models.
    if "--no-cargo" not in argv:
        p = subprocess.run(["cargo", "test", "--release", "model"], cwd=ROOT,
                           capture_output=True, text=True)
        results = re.findall(r"test result: (\w+)\. (\d+) passed; (\d+) failed", p.stdout)
        detail = "; ".join(f"{r[1]} passed, {r[2]} failed" for r in results)
        if p.returncode == 0 and results and all(r[2] == "0" for r in results):
            ok("cargo test --release model", detail)
        else:
            fail("cargo test --release model", detail or last_line(p.stderr))

    if not os.path.isfile(BIN):
        fail("binary", f"{BIN} not found (cargo build --release)")
        sys.exit(1)

    tmp = keep or tempfile.mkdtemp(prefix="director-model-gate-")
    os.makedirs(tmp, exist_ok=True)
    try:
        # 3. Scenes that reference a model.
        for path, text in model_scenes():
            name = os.path.splitext(os.path.basename(path))[0]
            base = os.path.join(tmp, name)
            if name.endswith("-neg"):
                out = base + "-neg"
                rc, hashes, err = render(path, out, ["--frames", "1"])
                if rc == 1 and not hashes:
                    ok(f"{path} (negative)", last_line(err)[:160])
                else:
                    fail(f"{path} (negative)", f"rc {rc}, {len(hashes)} frame(s)")
                continue
            scene = tomllib.loads(text)
            dur = int(scene.get("duration_frames", 1))
            runs = []
            for r in ("a", "b"):
                h, why = frame_hash(path, f"{base}-f0{r}", 0)
                runs.append(h)
                if h is None:
                    break
            if runs[-1] is None:
                fail(f"{path} f0", why)
                continue
            if runs[0] != runs[1]:
                fail(f"{path} f0", f"two runs differ: {runs[0][:12]} vs {runs[1][:12]}")
                continue
            if dur <= 1:
                ok(path, f"f0 {runs[0][:12]} (x2)")
                continue
            # Frame 12 at 24 fps: half a second into the scene. A scene
            # at another `fps` is checked at the same scene time.
            m = re.search(r'^\s*fps\s*=\s*(\d+)', text, re.M)
            fps = int(m.group(1)) if m else 24
            k = min(dur - 1, round(12 * fps / 24))
            late = []
            for r in ("a", "b"):
                h, why = frame_hash(path, f"{base}-late{r}", k)
                late.append(h)
                if h is None:
                    break
            if late[-1] is None:
                fail(f"{path} frame {k}", why)
                continue
            if late[0] != late[1]:
                fail(f"{path} frame {k}", f"two runs differ: {late[0][:12]} vs {late[1][:12]}")
                continue
            animated = bool(re.search(r'^\s*animation\s*=\s*"', text, re.M)) or \
                "[[animation]]" in text or bool(RIG_TRACK_RE.search(text))
            if animated and late[0] == runs[0]:
                fail(f"{path} animation", f"frame {k} equals frame 0 ({runs[0][:12]}): the clip did not move the model")
                continue
            sharded = ""
            if RIG_RE.search(text):
                full_out = f"{base}-full"
                rc, hashes, err = render(path, full_out, ["--frames", str(k + 1)])
                if rc != 0 or k not in hashes:
                    fail(f"{path} full 0..{k}", f"rc {rc}: {last_line(err)}")
                    continue
                if hashes[k] != late[0]:
                    fail(f"{path} shard", f"frame {k} of a full render {hashes[k][:12]} != --frame-range {k} {late[0][:12]}")
                    continue
                sharded = ", shard == full"
            ok(path, f"f0 {runs[0][:12]}, frame {k} {late[0][:12]} (x2)"
               + (", animated" if animated else "") + sharded)
            if path in STEP_SCENES:
                check_step_scene(path, text, STEP_SCENES[path], base)

    finally:
        if keep is None:
            shutil.rmtree(tmp, ignore_errors=True)

    if FAILURES:
        print(f"model gate: FAILED ({len(FAILURES)}): {', '.join(FAILURES)}")
        sys.exit(1)
    print("model gate: OK")


if __name__ == "__main__":
    main()
