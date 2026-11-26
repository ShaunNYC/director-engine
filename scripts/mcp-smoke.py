#!/usr/bin/env python3
"""MCP smoke test for `director mcp` (M5).

Drives the server with a REAL scripted JSON-RPC session over stdio:
initialize -> tools/list -> tools/call for every tool, asserting on the
responses. Run from the project root:

    python3 scripts/mcp-smoke.py

Exit 0 = every check passed. Each check prints PASS/FAIL; on failure the
script stops at the first failed check and exits 1.

Checks:
  (a) initialize + tools/list return the seventeen expected tools.
  (b) render_scene on scenes/orbit.toml (6 frames) produces real PNGs in
      the returned out dir AND the returned hashes equal the CLI's --hash
      output for the same scene/frames (like-for-like: both are raw-pixel
      SHA-256, not PNG-file hashes).
  (c) check_determinism on scenes/orbit.toml returns pass.
  (d) render_scene with inline TOML (small 2-entity scene, different from
      orbit) works and its frame-0 hash differs from orbit's.
  (e) render_scene with inline TOML style "neon" returns a JSON-RPC error
      (not a crash, not a success).
  (+) list_styles / list_scenes / render_demo smoke checks. list_scenes
      entries carry the parsed metadata (style, entity count,
      has_timeline) for every scene.
  (f) describe_scene on scenes/orbit.toml returns the structured summary
      (name/style/duration, 2 entities, 6 tracks, 1 cut at frame 24,
      environment null) and on scenes/forest.toml an environment object;
      describe/validate create no render output (they never render).
  (g) validate_scene on scenes/orbit.toml returns valid:true; on
      tests/fixtures/bad-kind.toml and tests/fixtures/bad-preset.toml it returns a
      JSON-RPC -32602 error whose message is BYTE-IDENTICAL to the CLI's
      stderr for the same file (same loader, same validation).
  (h) finish_video on the orbit render (6 frames) returns frames=6,
      duration=0.25, and an MP4 ffprobe confirms (6 frames, 0.250 s);
      with audio_bed=true the MP4 also has an AAC audio stream.
  (i) save_scene round-trip: save the inline scene as
      scenes/mcp-smoke-saved.toml (validated first), list_scenes shows
      it with style/entities/has_timeline, render_scene renders it with
      hashes identical to the inline render, finish_video muxes it;
      a second save without overwrite=true errors and leaves the file
      untouched; a bad-TOML save errors and writes nothing. The test
      scene file is removed again at the end.
  (j) list_mechanisms / describe_mechanism (loop 7): the tools read
      mechanisms.toml, so the count, names, kinds and the
      style-params.toon knobs (with defaults) must match the file;
      kind/status filters work; an unknown mechanism name errors with
      -32602 naming known mechanisms; neither tool renders.
  (k) get_render_manifest (loop 11, Team T): the orbit render's
      manifest verifies MATCH on this host; a missing directory
      errors with -32602.
  (l) get_scene_schema: the result parses as JSON, is a draft 2020-12
      schema with properties.entity, and is byte-identical to
      `director schema`; table="light" returns that table's subschema;
      an unknown table errors with -32602 listing the valid names.
  (m) feedback: render_scene with passes + return_frames returns PNG
      image blocks (long edge <= max_edge) and pass files whose colour
      hashes equal the plain render's; get_frames returns the same
      image bytes and a contact sheet with its grid; probe_scene
      returns per-frame objects with visibility, and on the hierarchy
      and geometry-generator scenes its unoccluded screen boxes match
      the object-id boxes within 1 px; bad arguments are -32602 errors.
"""

import base64
import json
import struct
import subprocess
import sys
import os
import hashlib
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("DIRECTOR_BIN", os.path.join(ROOT, "target", "release", "director"))

INLINE_SCENE = """\
name = "mcp-inline"
style = "pbr"
duration_frames = 6
width = 640
height = 360

[[light]]
kind = "point"
position = [4.0, 8.0, 4.0]
intensity = 600.0

[[entity]]
name = "cube"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [0.0, 0.5, 0.0]
color = [255, 80, 40]

[[entity]]
name = "ground"
shape = "disc"
size = [4.0]
position = [0.0, 0.0, 0.0]
color = [255, 255, 255]
"""

INLINE_BAD_STYLE = INLINE_SCENE.replace('style = "pbr"', 'style = "neon"')


class McpClient:
    """Minimal line-delimited JSON-RPC client over a subprocess's stdio."""

    def __init__(self):
        self.proc = subprocess.Popen(
            [BIN, "mcp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
            cwd=ROOT,
        )
        self.next_id = 1

    def send(self, obj):
        self.proc.stdin.write(json.dumps(obj) + "\n")
        self.proc.stdin.flush()

    def read_msg(self, timeout=600):
        # Blocking readline; renders take a while but the pipe stays silent
        # until the tool returns, so a plain read is the honest wait.
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read() if self.proc.poll() is not None else ""
            raise RuntimeError(f"server closed stdout (exit={self.proc.poll()}); stderr: {err[-2000:]}")
        try:
            return json.loads(line)
        except json.JSONDecodeError:
            raise RuntimeError(f"server wrote a non-JSON line to stdout: {line[:500]!r}")

    def request(self, method, params=None):
        rid = self.next_id
        self.next_id += 1
        msg = {"jsonrpc": "2.0", "id": rid, "method": method}
        if params is not None:
            msg["params"] = params
        self.send(msg)
        resp = self.read_msg()
        assert resp.get("id") == rid, f"response id {resp.get('id')} != request {rid}: {resp}"
        return resp

    def notify(self, method):
        self.send({"jsonrpc": "2.0", "method": method})

    def call_tool(self, name, arguments):
        resp = self.request("tools/call", {"name": name, "arguments": arguments})
        assert "error" not in resp, f"tools/call {name} returned JSON-RPC error: {resp['error']}"
        result = resp["result"]
        assert result.get("isError") is not True, f"tools/call {name} returned isError: {result}"
        texts = [c["text"] for c in result["content"] if c["type"] == "text"]
        assert len(texts) == 1, f"tools/call {name}: expected 1 text block, got {result}"
        return json.loads(texts[0])

    def call_tool_images(self, name, arguments):
        """Like call_tool, plus the image content blocks (decoded bytes)."""
        resp = self.request("tools/call", {"name": name, "arguments": arguments})
        assert "error" not in resp, f"tools/call {name} returned JSON-RPC error: {resp['error']}"
        result = resp["result"]
        assert result.get("isError") is not True, f"tools/call {name} returned isError: {result}"
        texts = [c["text"] for c in result["content"] if c["type"] == "text"]
        assert len(texts) == 1, f"tools/call {name}: expected 1 text block, got {result}"
        images = [c for c in result["content"] if c["type"] == "image"]
        assert all(c["mimeType"] == "image/png" for c in images), f"{name}: non-PNG image block"
        return json.loads(texts[0]), [base64.b64decode(c["data"]) for c in images]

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


def png_size(data):
    """(width, height) from a PNG's IHDR chunk."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    return struct.unpack(">II", data[16:24])


def check(name, cond, detail=""):
    if cond:
        print(f"PASS  {name} {detail}")
    else:
        print(f"FAIL  {name} {detail}")
        sys.exit(1)


def cli_hashes(scene, frames, out_dir):
    """Render the same scene through the CLI with --hash; return the
    printed raw-pixel hashes in frame order."""
    r = subprocess.run(
        [BIN, "render", scene, "--frames", str(frames), "--out", out_dir, "--hash"],
        cwd=ROOT, capture_output=True, text=True, timeout=600,
    )
    assert r.returncode == 0, f"CLI render failed: {r.stderr[-500:]}"
    hashes = []
    for line in r.stdout.splitlines():
        # Hash lines print "<out_dir>/frame_NNNNNN.png  <sha256>" — the
        # line starts with the out-dir path, not "frame_" (the M1 check
        # script strips the prefix with sed first; here we just match the
        # .png token).
        parts = line.split()
        if len(parts) == 2 and parts[0].endswith(".png") and "/frame_" in parts[0]:
            hashes.append(parts[1])
    assert len(hashes) == frames, f"CLI printed {len(hashes)} hashes, want {frames}: {r.stdout[-500:]}"
    return hashes


def ffprobe_video(mp4):
    """(nb_read_frames, duration) of an MP4's video stream, via ffprobe."""
    r = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-count_frames",
         "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0", mp4],
        cwd=ROOT, capture_output=True, text=True, timeout=120,
    )
    assert r.returncode == 0, f"ffprobe frames failed on {mp4}: {r.stderr[-300:]}"
    frames = int(r.stdout.strip())
    r = subprocess.run(
        ["ffprobe", "-v", "error", "-show_entries", "format=duration",
         "-of", "csv=p=0", mp4],
        cwd=ROOT, capture_output=True, text=True, timeout=120,
    )
    assert r.returncode == 0, f"ffprobe duration failed on {mp4}: {r.stderr[-300:]}"
    return frames, float(r.stdout.strip())


def ffprobe_has_audio(mp4):
    r = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "a:0",
         "-show_entries", "stream=codec_name", "-of", "csv=p=0", mp4],
        cwd=ROOT, capture_output=True, text=True, timeout=120,
    )
    return r.returncode == 0 and r.stdout.strip() != ""


def main():
    client = McpClient()
    try:
        # (a) initialize + tools/list
        init = client.request("initialize", {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "mcp-smoke", "version": "0.1"},
        })
        check("initialize returns serverInfo",
              init["result"]["serverInfo"]["name"] == "director",
              f"-> {init['result']['serverInfo']}")
        client.notify("notifications/initialized")
        tools = client.request("tools/list")["result"]["tools"]
        names = sorted(t["name"] for t in tools)
        check("tools/list returns the seventeen tools",
              names == ["bake_scene", "check_determinism", "describe_mechanism",
                        "describe_scene", "finish_video", "get_frames",
                        "get_render_manifest", "get_scene_schema",
                        "list_mechanisms", "list_scenes", "list_styles",
                        "probe_scene", "render_demo", "render_scene",
                        "save_scene", "validate_scene",
                        "validate_shader_patch"],
              f"-> {names}")

        # (+) list_styles / list_scenes
        styles = client.call_tool("list_styles", {})
        check("list_styles", set(styles.get("styles", [])) >= {"pbr", "toon", "flat", "wire"}, f"-> {styles}")
        scenes = client.call_tool("list_scenes", {})
        scene_names = [s["name"] for s in scenes["scenes"]]
        check("list_scenes contains orbit",
              "orbit" in scene_names and
              any(s["path"].endswith("scenes/orbit.toml") for s in scenes["scenes"]),
              f"-> {scene_names}")
        orbit_entry = next(s for s in scenes["scenes"] if s["name"] == "orbit")
        check("list_scenes orbit metadata",
              orbit_entry.get("style") == "pbr"
              and orbit_entry.get("entities") == 2
              and orbit_entry.get("has_timeline") is True,
              f"-> {orbit_entry}")

        # (+) render_demo (toon, 2 frames) — cheap extra coverage
        demo = client.call_tool("render_demo", {"style": "toon", "frames": 2})
        check("render_demo toon 2 frames",
              demo["frames"] == 2 and len(demo["hashes"]) == 2
              and demo["hashes"][0] != demo["hashes"][1],
              f"-> out={demo['out_dir']} hashes={demo['hashes']}")
        for f in demo["files"]:
            check(f"render_demo file exists {os.path.basename(f)}",
                  os.path.isfile(os.path.join(ROOT, f)))

        # (b) render_scene on scenes/orbit.toml, 6 frames, default out dir
        orbit = client.call_tool("render_scene",
                                 {"scene_path": "scenes/orbit.toml", "frames": 6})
        check("render_scene orbit returns 6 hashes",
              orbit["frames"] == 6 and len(orbit["hashes"]) == 6,
              f"-> out={orbit['out_dir']}")
        check("render_scene orbit default out dir",
              orbit["out_dir"] == "renders/mcp-orbit", f"-> {orbit['out_dir']}")
        for f in orbit["files"]:
            check(f"render_scene orbit file exists {os.path.basename(f)}",
                  os.path.isfile(os.path.join(ROOT, f)))
        # Like-for-like hash check: CLI --hash on the same scene/frames.
        ref = cli_hashes("scenes/orbit.toml", 6, "renders/mcp-smoke-cli-ref")
        check("render_scene orbit hashes == CLI --hash",
              orbit["hashes"] == ref,
              f"-> mcp f0={orbit['hashes'][0][:12]} cli f0={ref[0][:12]}")

        # (h) finish_video on the orbit render (6 frames), video-only.
        fin = client.call_tool("finish_video",
                               {"renders_dir": orbit["out_dir"],
                                "out": "renders/mcp-smoke-orbit.mp4"})
        check("finish_video orbit returns 6 frames / 0.25 s",
              fin["frames"] == 6 and abs(fin["duration"] - 0.25) < 1e-9
              and fin["out"] == "renders/mcp-smoke-orbit.mp4"
              and fin["audio_bed"] is False,
              f"-> {fin}")
        check("finish_video orbit MP4 exists",
              os.path.isfile(os.path.join(ROOT, fin["out"])))
        got_frames, got_dur = ffprobe_video(os.path.join(ROOT, fin["out"]))
        check("finish_video orbit MP4 verified by ffprobe",
              got_frames == 6 and abs(got_dur - 0.25) < 0.05,
              f"-> frames={got_frames} duration={got_dur}")
        fin_audio = client.call_tool("finish_video",
                                     {"renders_dir": orbit["out_dir"],
                                      "out": "renders/mcp-smoke-orbit-audio.mp4",
                                      "audio_bed": True})
        check("finish_video audio_bed returns 6 frames",
              fin_audio["frames"] == 6 and fin_audio["audio_bed"] is True,
              f"-> {fin_audio}")
        got_frames, got_dur = ffprobe_video(os.path.join(ROOT, fin_audio["out"]))
        check("finish_video audio_bed MP4 verified by ffprobe",
              got_frames == 6 and abs(got_dur - 0.25) < 0.05,
              f"-> frames={got_frames} duration={got_dur}")
        check("finish_video audio_bed MP4 has an audio stream",
              ffprobe_has_audio(os.path.join(ROOT, fin_audio["out"])))

        # (c) check_determinism on scenes/orbit.toml
        det = client.call_tool("check_determinism",
                               {"scene_path": "scenes/orbit.toml", "frames": 6})
        check("check_determinism orbit passes",
              det["deterministic"] is True and det["frames"] == 6
              and det["first_mismatch_frame"] is None,
              f"-> {det['deterministic']}")
        check("check_determinism hashes agree with render_scene",
              det["hashes"] == orbit["hashes"])

        # (d) render_scene with inline TOML (different scene from orbit)
        inline = client.call_tool("render_scene",
                                  {"scene_toml": INLINE_SCENE})
        check("render_scene inline TOML works",
              inline["frames"] == 6 and len(inline["hashes"]) == 6
              and inline["scene"] == "mcp-inline",
              f"-> out={inline['out_dir']}")
        for f in inline["files"]:
            check(f"render_scene inline file exists {os.path.basename(f)}",
                  os.path.isfile(os.path.join(ROOT, f)))
        check("inline scene frame 0 differs from orbit frame 0",
              inline["hashes"][0] != orbit["hashes"][0],
              f"-> inline f0={inline['hashes'][0][:12]} orbit f0={orbit['hashes'][0][:12]}")

        # (e) error case: unknown style "neon" -> JSON-RPC error, no crash
        resp = client.request("tools/call", {
            "name": "render_scene",
            "arguments": {"scene_toml": INLINE_BAD_STYLE},
        })
        check("render_scene unknown style returns JSON-RPC error",
              "error" in resp and resp["error"]["code"] == -32602
              and "neon" in resp["error"]["message"],
              f"-> {resp.get('error')}")
        # Server still alive after the error: one more cheap call.
        styles2 = client.call_tool("list_styles", {})
        check("server alive after error", set(styles2.get("styles", [])) >= {"pbr", "toon", "flat", "wire"})

        # (i) save_scene round-trip: save the inline scene, list it,
        # render it, finish it. The test file is removed in finally.
        saved = client.call_tool("save_scene",
                                 {"name": "mcp-smoke-saved",
                                  "scene_toml": INLINE_SCENE})
        check("save_scene writes the inline scene",
              saved["name"] == "mcp-smoke-saved"
              and saved["path"] == "scenes/mcp-smoke-saved.toml"
              and saved["overwritten"] is False
              and saved["style"] == "pbr" and saved["entities"] == 2
              and saved["has_timeline"] is False,
              f"-> {saved}")
        check("save_scene file exists on disk",
              os.path.isfile(os.path.join(ROOT, "scenes/mcp-smoke-saved.toml")))
        scenes2 = client.call_tool("list_scenes", {})
        saved_entry = next((s for s in scenes2["scenes"]
                            if s["name"] == "mcp-smoke-saved"), None)
        check("list_scenes shows the saved scene with metadata",
              saved_entry is not None
              and saved_entry.get("style") == "pbr"
              and saved_entry.get("entities") == 2
              and saved_entry.get("has_timeline") is False,
              f"-> {saved_entry}")
        saved_render = client.call_tool("render_scene",
                                        {"scene_path": "scenes/mcp-smoke-saved.toml"})
        check("render_scene saved scene works",
              saved_render["frames"] == 6 and len(saved_render["hashes"]) == 6,
              f"-> out={saved_render['out_dir']}")
        check("saved scene renders identically to the inline scene",
              saved_render["hashes"] == inline["hashes"],
              f"-> saved f0={saved_render['hashes'][0][:12]} inline f0={inline['hashes'][0][:12]}")
        saved_fin = client.call_tool("finish_video",
                                     {"renders_dir": saved_render["out_dir"],
                                      "out": "renders/mcp-smoke-saved.mp4"})
        check("finish_video saved-scene render returns 6 frames / 0.25 s",
              saved_fin["frames"] == 6 and abs(saved_fin["duration"] - 0.25) < 1e-9,
              f"-> {saved_fin}")
        got_frames, got_dur = ffprobe_video(os.path.join(ROOT, saved_fin["out"]))
        check("finish_video saved-scene MP4 verified by ffprobe",
              got_frames == 6 and abs(got_dur - 0.25) < 0.05,
              f"-> frames={got_frames} duration={got_dur}")
        # Second save without overwrite=true: error, file untouched.
        before_bytes = open(os.path.join(ROOT, "scenes/mcp-smoke-saved.toml"), "rb").read()
        resp = client.request("tools/call", {
            "name": "save_scene",
            "arguments": {"name": "mcp-smoke-saved", "scene_toml": INLINE_SCENE},
        })
        check("save_scene without overwrite refuses an existing file",
              "error" in resp and resp["error"]["code"] == -32602
              and "already exists" in resp["error"]["message"],
              f"-> {resp.get('error')}")
        check("refused save leaves the file untouched",
              open(os.path.join(ROOT, "scenes/mcp-smoke-saved.toml"), "rb").read() == before_bytes)
        # Overwrite with overwrite=true works.
        saved2 = client.call_tool("save_scene",
                                  {"name": "mcp-smoke-saved",
                                   "scene_toml": INLINE_SCENE, "overwrite": True})
        check("save_scene overwrite=true replaces the file",
              saved2["overwritten"] is True, f"-> {saved2}")
        # Bad TOML: error, nothing written.
        resp = client.request("tools/call", {
            "name": "save_scene",
            "arguments": {"name": "mcp-smoke-bad", "scene_toml": INLINE_BAD_STYLE},
        })
        check("save_scene bad TOML returns JSON-RPC error",
              "error" in resp and resp["error"]["code"] == -32602
              and "neon" in resp["error"]["message"],
              f"-> {resp.get('error')}")
        check("save_scene bad TOML writes nothing",
              not os.path.exists(os.path.join(ROOT, "scenes/mcp-smoke-bad.toml")))
        # Unsafe name: error, nothing written.
        resp = client.request("tools/call", {
            "name": "save_scene",
            "arguments": {"name": "../escape", "scene_toml": INLINE_SCENE},
        })
        check("save_scene unsafe name returns JSON-RPC error",
              "error" in resp and resp["error"]["code"] == -32602,
              f"-> {resp.get('error')}")

        # (f) describe_scene: structured summary, no rendering.
        before = set(os.listdir(os.path.join(ROOT, "renders")))
        desc = client.call_tool("describe_scene", {"scene_path": "scenes/orbit.toml"})
        check("describe_scene orbit summary",
              desc["name"] == "orbit" and desc["style"] == "pbr"
              and desc["duration_frames"] == 48
              and desc["width"] == 640 and desc["height"] == 360
              # Loop 10 added the heightmaps/particles counts to the
              # summary; the expectation here was stale (it still
              # listed only the four loop-7 keys). The HEAD binary
              # returns all six — verified against the main-repo
              # binary before touching this line.
              and desc["counts"] == {"entities": 2, "lights": 1, "tracks": 6, "cuts": 1, "heightmaps": 0, "particles": 0, "emitters": 0}
              and desc["environment"] is None,
              f"-> counts={desc['counts']}")
        check("describe_scene orbit entities",
              [(e["name"], e["shape"]) for e in desc["entities"]]
              == [("cube", "cube"), ("ground", "disc")]
              and desc["entities"][0]["color"] == [124, 144, 255]
              and desc["entities"][0]["position"] == [0.0, 0.5, 0.0],
              f"-> {desc['entities']}")
        check("describe_scene orbit tracks+cut",
              [t["name"] for t in desc["tracks"]] == [
                  "cube_translation", "cam_a", "cam_a_target",
                  "cam_b", "cam_b_target", "key_light_intensity"]
              and desc["cuts"] == [{"frame": 24, "camera": "cam_b"}]
              and desc["tracks"][0]["kind"] == "translation"
              and desc["tracks"][0]["keyframes"][0] == {
                  "frame": 0, "value": [-2.5, 0.5, 0.0], "easing": "smoothstep"},
              f"-> cuts={desc['cuts']}")
        desc_forest = client.call_tool("describe_scene", {"scene_path": "scenes/forest.toml"})
        check("describe_scene forest environment",
              desc_forest["environment"] is not None
              and desc_forest["environment"]["sky"] == [135, 206, 235],
              f"-> env sky={desc_forest['environment']['sky'] if desc_forest['environment'] else None}")
        # WP-E: models list clips, node / bone names, morph targets,
        # the directed clips and the node attachments. Needs the
        # sample models (scripts/fetch-models.sh); skipped without them.
        if os.path.isfile(os.path.join(ROOT, "assets", "models", "Fox.glb")) and \
                os.path.isfile(os.path.join(ROOT, "assets", "models", "MorphStressTest.glb")):
            d_fox = client.call_tool("describe_scene", {"scene_path": "scenes/anim-fox-attach.toml"})
            fox = [m for m in d_fox.get("models", []) if m["name"] == "fox"]
            check("describe_scene models: clips, nodes, attachments",
                  len(fox) == 1
                  and [c["name"] for c in fox[0]["clips"]] == ["Survey", "Walk", "Run"]
                  and any(n["name"] == "b_Head_05" and n["joint"] for n in fox[0]["nodes"])
                  and {"node": "b_Head_05", "child": {"entity": "marker"}} in fox[0]["attached"]
                  and [a["clip"] for a in fox[0]["animations"]] == ["Walk"],
                  f"-> {[(m['name'], len(m['nodes'])) for m in d_fox.get('models', [])]}")
            d_m = client.call_tool("describe_scene", {"scene_path": "scenes/gltf/gltf-morph-tracks.toml"})
            mt = d_m.get("models", [{}])[0].get("morph_targets", [])
            check("describe_scene models: morph targets",
                  len(mt) == 1 and mt[0]["node"] == "Main"
                  and mt[0]["names"] == [f"Key {i}" for i in range(1, 9)],
                  f"-> {mt}")
            # WP-E x WP-C: a scene with a baked probe and rigged models
            # lists both (describe never bakes: no render output).
            d_pr = client.call_tool("describe_scene", {"scene_path": "scenes/gltf/gltf-rig-probe-reflector.toml"})
            check("describe_scene lists probes and models together",
                  [(p["name"], p["source"], (p["bake"] or {}).get("frame")) for p in d_pr.get("probes", [])]
                  == [("room", "bake", 4)]
                  and [m["name"] for m in d_pr.get("models", [])] == ["fox", "bars"]
                  and {"node": "b_Head_05", "child": {"entity": "marker"}}
                  in d_pr["models"][0]["attached"],
                  f"-> probes={d_pr.get('probes')} models={[m['name'] for m in d_pr.get('models', [])]}")
        else:
            print("SKIP  describe_scene models (sample models not fetched)")
        after = set(os.listdir(os.path.join(ROOT, "renders")))
        check("describe_scene creates no render output",
              before == after, f"-> new dirs: {sorted(after - before)}")

        # (g) validate_scene: good scene OK; bad scenes error with the
        # CLI-identical message (compared against the CLI's own stderr).
        valid = client.call_tool("validate_scene", {"scene_path": "scenes/orbit.toml"})
        check("validate_scene orbit valid",
              valid["valid"] is True and valid["name"] == "orbit"
              and valid["tracks"] == 6 and valid["cuts"] == 1,
              f"-> {valid}")
        for bad_file, needle in [("tests/fixtures/bad-kind.toml", "castle"),
                                 ("tests/fixtures/bad-preset.toml", "dusk")]:
            cli = subprocess.run(
                [BIN, "render", bad_file, "--frames", "1", "--out", "renders/i5-badcli"],
                cwd=ROOT, capture_output=True, text=True, timeout=120,
            )
            check(f"CLI rejects {bad_file}",
                  cli.returncode == 1 and needle in cli.stderr,
                  f"-> rc={cli.returncode} stderr={cli.stderr.strip()[:160]}")
            resp = client.request("tools/call", {
                "name": "validate_scene",
                "arguments": {"scene_path": bad_file},
            })
            check(f"validate_scene {bad_file} returns JSON-RPC error",
                  "error" in resp and resp["error"]["code"] == -32602,
                  f"-> {resp.get('error')}")
            check(f"validate_scene {bad_file} message == CLI message",
                  resp["error"]["message"] == cli.stderr.strip(),
                  f"-> mcp={resp['error']['message'][:160]!r} cli={cli.stderr.strip()[:160]!r}")
        # validate_scene with inline bad TOML also errors, no crash.
        resp = client.request("tools/call", {
            "name": "validate_scene",
            "arguments": {"scene_toml": INLINE_BAD_STYLE},
        })
        check("validate_scene inline bad style returns JSON-RPC error",
              "error" in resp and resp["error"]["code"] == -32602
              and "neon" in resp["error"]["message"],
              f"-> {resp.get('error')}")
        after2 = set(os.listdir(os.path.join(ROOT, "renders")))
        check("validate_scene creates no render output",
              before == after2, f"-> new dirs: {sorted(after2 - before)}")

        # (j) list_mechanisms / describe_mechanism (loop 7): the tools
        # read mechanisms.toml, never a hard-coded duplicate — so the
        # count and the contents must match the file on disk.
        with open(os.path.join(ROOT, "mechanisms.toml"), "rb") as f:
            registry = tomllib.load(f)
        reg_names = [m["name"] for m in registry["mechanisms"]]
        mech_list = client.call_tool("list_mechanisms", {})
        check("list_mechanisms returns the registry's entries",
              mech_list["registry_version"] == 1
              and mech_list["count"] == len(reg_names)
              and [m["name"] for m in mech_list["mechanisms"]] == reg_names,
              f"-> count={mech_list['count']} file={len(reg_names)}")
        check("list_mechanisms entries carry kind/status/summary",
              all(set(("name", "kind", "status", "summary")) <= set(m)
                  for m in mech_list["mechanisms"]))
        check("list_mechanisms includes reserved slots",
              any(m["status"] == "reserved"
                  for m in mech_list["mechanisms"]),
              f"-> {[m['name'] for m in mech_list['mechanisms'] if m['status'] == 'reserved']}")
        styles_only = client.call_tool("list_mechanisms", {"kind": "style"})
        check("list_mechanisms kind=style filters",
              styles_only["count"] >= 4
              and all(m["kind"] == "style"
                      for m in styles_only["mechanisms"])
              and {"style.pbr", "style.toon", "style.flat", "style.wire"}
              <= {m["name"] for m in styles_only["mechanisms"]},
              f"-> {[m['name'] for m in styles_only['mechanisms']]}")
        reserved_only = client.call_tool("list_mechanisms", {"status": "reserved"})
        check("list_mechanisms status=reserved filters",
              reserved_only["count"] >= 1
              and all(m["status"] == "reserved"
                      for m in reserved_only["mechanisms"]))
        toon = client.call_tool("describe_mechanism", {"name": "style.toon"})
        check("describe_mechanism style.toon",
              toon["mechanism"]["name"] == "style.toon"
              and toon["mechanism"]["kind"] == "style"
              and toon["mechanism"]["example_scene"] == "scenes/orbit.toml",
              f"-> {toon['mechanism']['name']}")
        spec = client.call_tool("describe_mechanism",
                                {"name": "style-params.toon"})
        spec_params = {p["name"]: p for p in spec["mechanism"]["parameters"]}
        check("describe_mechanism style-params.toon knobs",
              {"toon_shadow_boundary", "toon_mid_boundary",
               "toon_spec_threshold", "toon_rim_strength",
               "toon_rim_power", "toon_emissive_strength"} <= set(spec_params)
              and spec_params["toon_spec_threshold"]["default"] == 0.92
              and spec_params["toon_spec_threshold"]["toml_key"]
              == "style-params.toon_spec_threshold",
              f"-> {sorted(spec_params)}")
        resp = client.request("tools/call", {
            "name": "describe_mechanism",
            "arguments": {"name": "no.such.mechanism"},
        })
        check("describe_mechanism unknown name returns JSON-RPC error",
              "error" in resp and resp["error"]["code"] == -32602
              and "no.such.mechanism" in resp["error"]["message"]
              and "style.toon" in resp["error"]["message"],
              f"-> {resp.get('error')}")

        # (k) get_render_manifest (loop 11, Team T): the manifest of
        # the orbit render above verifies MATCH on this host, and a
        # directory with no manifest is a -32602 error, not a crash.
        manifest = client.call_tool("get_render_manifest",
                                    {"renders_dir": "renders/mcp-orbit"})
        check("get_render_manifest orbit MATCH",
              manifest["verification"]["status"] == "MATCH"
              # The manifest records the canonical absolute path
              # since loop 12 (src/manifest.rs build_manifest).
              and manifest["manifest"]["inputs"]["scene_file"]
              .endswith("/scenes/orbit.toml")
              and manifest["manifest"]["environment"]["host_cpu"]
              != "unknown",
              f"-> {manifest['verification']['status']}")
        resp = client.request("tools/call", {
            "name": "get_render_manifest",
            "arguments": {"renders_dir": "renders/does-not-exist"},
        })
        check("get_render_manifest missing dir returns JSON-RPC error",
              "error" in resp and resp["error"]["code"] == -32602,
              f"-> {resp.get('error')}")

        # (l) get_scene_schema: the scene grammar as JSON Schema, the
        # same bytes the CLI prints; never renders.
        resp = client.request("tools/call", {"name": "get_scene_schema", "arguments": {}})
        texts = [c["text"] for c in resp["result"]["content"] if c["type"] == "text"]
        schema = json.loads(texts[0])
        cli_schema = subprocess.run([BIN, "schema"], cwd=ROOT, capture_output=True,
                                    text=True, check=True).stdout
        check("get_scene_schema returns the scene schema",
              len(texts) == 1
              and schema["$schema"] == "https://json-schema.org/draft/2020-12/schema"
              and "entity" in schema["properties"]
              and schema["properties"]["entity"]["items"]["$ref"] == "#/$defs/EntityDto",
              f"-> {sorted(schema.get('properties', {}))[:8]}")
        check("get_scene_schema equals `director schema`", texts[0] == cli_schema,
              f"-> {len(texts[0])} vs {len(cli_schema)} bytes")
        light = client.call_tool("get_scene_schema", {"table": "light"})
        check("get_scene_schema table=light",
              light["items"]["$ref"] == "#/$defs/LightDto"
              and light["$defs"]["LightDto"]["additionalProperties"] is False,
              f"-> {sorted(light)}")
        resp = client.request("tools/call", {
            "name": "get_scene_schema",
            "arguments": {"table": "no-such-table"},
        })
        check("get_scene_schema unknown table returns JSON-RPC error",
              "error" in resp and resp["error"]["code"] == -32602
              and "no-such-table" in resp["error"]["message"]
              and "motion-blur" in resp["error"]["message"],
              f"-> {resp.get('error')}")
        after3 = set(os.listdir(os.path.join(ROOT, "renders")))
        check("list/describe_mechanism/get_scene_schema create no render output",
              before == after3, f"-> new dirs: {sorted(after3 - before)}")

        # (m) feedback: pixels and numbers over MCP.
        fb_dir = "renders/mcp-smoke-feedback"
        fb, imgs = client.call_tool_images("render_scene", {
            "scene_path": "scenes/orbit.toml", "frames": 3, "out_dir": fb_dir,
            "passes": ["depth", "normal", "object_id"],
            "return_frames": "first,last", "max_edge": 256})
        dims = [png_size(b) for b in imgs]
        check("render_scene return_frames: 2 PNG blocks, long edge 256",
              len(imgs) == 2 and dims == [(256, 144), (256, 144)]
              and [r["frame"] for r in fb["returned_frames"]] == [0, 2]
              and all(hashlib.sha256(b).hexdigest() == r["png_sha256"]
                      for b, r in zip(imgs, fb["returned_frames"])),
              f"-> {dims} {fb.get('returned_frames')}")
        check("render_scene passes: colour hashes == plain render",
              fb["hashes"] == orbit["hashes"][:3]
              and fb["passes"]["kinds"] == ["depth", "normal", "object_id"],
              f"-> {fb['hashes'][0][:12]} vs {orbit['hashes'][0][:12]}")
        pass_files = [f"frame_{i:06d}.{p}.png" for i in range(3)
                      for p in ("depth", "normal", "object_id")]
        check("render_scene passes: pass files + legend exist",
              all(os.path.isfile(os.path.join(ROOT, fb_dir, f)) for f in pass_files)
              and os.path.isfile(os.path.join(ROOT, fb_dir, "object_id_legend.json")))
        manifest = client.call_tool("get_render_manifest", {"renders_dir": fb_dir})
        check("render_scene passes: manifest MATCH",
              manifest["verification"]["status"] == "MATCH",
              f"-> {manifest['verification']['status']}")
        got, gimgs = client.call_tool_images("get_frames", {
            "render_dir": fb_dir, "frames": [0, 2], "max_edge": 256})
        check("get_frames returns the same PNG bytes as return_frames",
              gimgs == imgs, f"-> {[len(b) for b in gimgs]} vs {[len(b) for b in imgs]}")
        sheet, simgs = client.call_tool_images("get_frames", {
            "render_dir": fb_dir, "contact_sheet": True, "pass": "object_id"})
        grid = sheet["contact_sheet"]
        check("get_frames contact sheet (object_id): 2x2 grid",
              len(simgs) == 1 and grid["cols"] == 2 and grid["rows"] == 2
              and grid["cells"] == [[0, 1], [2, None]]
              and png_size(simgs[0]) == (grid["width"], grid["height"])
              and max(grid["width"], grid["height"]) <= 512,
              f"-> {grid}")
        probe = client.call_tool("probe_scene", {
            "scene_path": "scenes/orbit.toml", "frames": "0",
            "out_dir": "renders/mcp-smoke-probe", "visibility": True})
        objs = probe["frames"][0]["objects"]
        cube = next(o for o in objs if o["name"] == "cube")
        check("probe_scene orbit frame 0: cube in frame and visible",
              [o["name"] for o in objs] == ["cube", "ground"]
              and cube["in_frame"] == "full" and cube["visible_pixels"] > 0
              and cube["visible_pixels"] <= cube["coverage_pixels"]
              and probe["frames"][0]["image"]["pixels"] == 640 * 360,
              f"-> {cube.get('in_frame')} {cube.get('visible_pixels')} {cube.get('coverage_pixels')}")
        # Parented entities and generated shapes: for every object the
        # object-id pass shows unoccluded (occluded_fraction < 0.01),
        # the geometric screen box (global transforms, child entities
        # included) matches the object-id box within 1 px.
        # WP7 cameras: an orthographic camera (camera-ortho) and named
        # cameras switched by cuts, one of them orthographic and rolled
        # (camera-multi: frame 4 "wide", 12 "close" 85 mm, 20 "top").
        for scene, frames in (("scenes/hierarchy-parent.toml", "first,last"),
                              ("scenes/geometry-generators.toml", "first,last"),
                              ("scenes/camera-ortho.toml", "first,last"),
                              ("scenes/camera-multi.toml", "4,12,20")):
            pr = client.call_tool("probe_scene", {
                "scene_path": scene, "frames": frames,
                "out_dir": "renders/mcp-smoke-probe-" + os.path.basename(scene)[:-5],
                "visibility": True})
            worst, checked = 0.0, 0
            for fr in pr["frames"]:
                for o in fr["objects"]:
                    if o["occluded_fraction"] is not None and o["occluded_fraction"] < 0.01:
                        worst = max(worst, max(abs(a - b) for a, b in
                                               zip(o["screen_box_clipped"], o["visible_box"])))
                        checked += 1
            check(f"probe_scene {scene}: unoccluded boxes match the object-id pass",
                  checked >= 2 and worst <= 1.0,
                  f"-> {checked} objects, max diff {worst:.2f} px")
            if scene == "scenes/camera-multi.toml":
                cams = [(fr["camera"]["name"], fr["camera"]["projection"],
                         fr["camera"]["focal_length_mm"], fr["camera"]["ortho_height"])
                        for fr in pr["frames"]]
                check("probe_scene camera-multi: the active camera per cut",
                      cams == [("wide", "perspective", None, None),
                               ("close", "perspective", 85.0, None),
                               ("top", "orthographic", None, 8.0)],
                      f"-> {cams}")
            if scene == "scenes/camera-ortho.toml":
                c0, c1 = pr["frames"][0]["camera"], pr["frames"][-1]["camera"]
                check("probe_scene camera-ortho: orthographic, ortho_height animated",
                      c0["projection"] == "orthographic" and c0["fov_y_deg"] is None
                      and c0["ortho_height"] == 7.0 and c1["ortho_height"] == 5.5,
                      f"-> {c0['ortho_height']} {c1['ortho_height']}")
        # WP-A2: frame formats over MCP. format = "exr" writes .exr
        # colour frames (+ f32 depth / normal EXR passes), twice
        # identical; return_frames shows the EXR preview as PNG; a
        # png16 override hashes 16-bit samples; the manifest verifies.
        exr_dir = "renders/mcp-smoke-exr"
        ex, eimgs = client.call_tool_images("render_scene", {
            "scene_path": "scenes/output-format-png16.toml", "frames": 2,
            "out_dir": exr_dir, "format": "exr", "passes": ["depth", "normal"],
            "return_frames": "first", "max_edge": 160})
        ex2 = client.call_tool("render_scene", {
            "scene_path": "scenes/output-format-png16.toml", "frames": 2,
            "out_dir": exr_dir + "-b", "format": "exr"})
        check("render_scene format exr: .exr frames + EXR passes, twice identical",
              all(f.endswith(".exr") for f in ex["files"])
              and all(os.path.isfile(os.path.join(ROOT, exr_dir, f"frame_{i:06d}.{p}.exr"))
                      for i in range(2) for p in ("depth", "normal"))
              and ex["hashes"] == ex2["hashes"] and len(eimgs) == 1
              and png_size(eimgs[0]) == (160, 90),
              f"-> {ex.get('files')} {ex['hashes'][0][:12]} vs {ex2['hashes'][0][:12]}")
        manifest = client.call_tool("get_render_manifest", {"renders_dir": exr_dir})
        check("render_scene format exr: manifest MATCH",
              manifest["verification"]["status"] == "MATCH",
              f"-> {manifest['verification']['status']}")
        p16 = client.call_tool("render_scene", {
            "scene_path": "scenes/output-format-exr.toml", "frames": 1,
            "out_dir": "renders/mcp-smoke-png16", "format": "png16"})
        check("render_scene format png16 overrides the scene's exr",
              p16["files"][0].endswith("frame_000000.png")
              and p16["hashes"] == cli_hashes("scenes/output-format-png16.toml", 1,
                                              "renders/mcp-smoke-png16-cli"),
              f"-> {p16.get('files')}")
        # WP-C2: bake_scene bakes the room's reflection probe (or loads
        # it); a second call is a cache hit with the same texels, and a
        # render of the scene records the same bake in its manifest.
        b1 = client.call_tool("bake_scene", {"scene_path": "scenes/room-bounce-probe.toml"})
        b2 = client.call_tool("bake_scene", {"scene_path": "scenes/room-bounce-probe.toml"})
        check("bake_scene room-bounce-probe: second call is a cache hit, same texels",
              b2["cache_hit"] and b1["key"] == b2["key"]
              and [p["texels_sha256"] for p in b1["probes"]]
              == [p["texels_sha256"] for p in b2["probes"]]
              and b1["probes"][0]["name"] == "room" and b1["frame"] == 0,
              f"-> {b1.get('key', '')[:12]} hit={b2.get('cache_hit')}")
        client.call_tool("render_scene", {
            "scene_path": "scenes/room-bounce-probe.toml", "frames": 1,
            "out_dir": "renders/mcp-smoke-bake"})
        bm = client.call_tool("get_render_manifest", {"renders_dir": "renders/mcp-smoke-bake"})
        rec = bm["manifest"]["inputs"].get("bake") if "manifest" in bm else None
        check("render_scene of a baked scene: manifest inputs.bake = the bake",
              rec is not None and rec["key"] == b1["key"]
              and rec["probes"] == b1["probes"],
              f"-> {rec and rec.get('key', '')[:12]}")
        # WP-C: an irradiance volume next to an environment light is
        # legal but warned about (Bevy drops env diffuse view-wide).
        vw = client.call_tool("validate_scene", {"scene_path": "scenes/probe-volume-partial.toml"})
        dw = client.call_tool("describe_scene", {"scene_path": "scenes/probe-volume-partial.toml"})
        vo = client.call_tool("validate_scene", {"scene_path": "scenes/probe-volume-partial-off.toml"})
        check("validate/describe_scene warn about a volume next to an environment light",
              vw["valid"] and len(vw.get("warnings", [])) == 1
              and "NO diffuse light" in vw["warnings"][0]
              and dw.get("warnings") == vw["warnings"]
              and [p["name"] for p in dw["probes"]] == ["left"]
              and "warnings" not in vo,
              f"-> {vw.get('warnings')}")
        for tool, bad, needle in (
            ("render_scene", {"scene_path": "scenes/aa-fxaa.toml", "frames": 1,
                              "out_dir": fb_dir, "format": "exr"}, "after tonemapping"),
            ("render_scene", {"scene_path": "scenes/orbit.toml", "frames": 1,
                              "out_dir": fb_dir, "format": "tiff"}, "png8, png16, exr"),
            ("render_scene", {"scene_path": "scenes/orbit.toml", "frames": 1,
                              "out_dir": fb_dir, "passes": ["motion"]}, "motion"),
            ("render_scene", {"scene_path": "scenes/orbit.toml", "frames": 1,
                              "out_dir": fb_dir, "max_edge": 256}, "return_frames"),
            ("get_frames", {"render_dir": fb_dir, "max_edge": 4096}, "max_edge"),
            ("probe_scene", {"scene_path": "scenes/orbit.toml", "frames": "999"}, "999"),
            ("bake_scene", {"scene_path": "scenes/orbit.toml"}, "nothing to bake"),
        ):
            resp = client.request("tools/call", {"name": tool, "arguments": bad})
            check(f"{tool} bad arguments return -32602 ({needle})",
                  "error" in resp and resp["error"]["code"] == -32602
                  and needle in resp["error"]["message"],
                  f"-> {resp.get('error')}")
    finally:
        client.close()
        # The save_scene round-trip's test file must not pollute scenes/.
        for test_file in ("scenes/mcp-smoke-saved.toml", "scenes/mcp-smoke-bad.toml"):
            try:
                os.remove(os.path.join(ROOT, test_file))
            except FileNotFoundError:
                pass
    print("MCP SMOKE OK: all checks passed")


if __name__ == "__main__":
    main()
