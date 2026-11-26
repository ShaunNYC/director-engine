#!/usr/bin/env python3
"""Drift check for the scene JSON Schema (`director schema`).

The schema is derived from the serde structs that parse scene files, so
this script checks it against the scenes the repo ships:

  1. `director schema` twice: byte-identical output, valid JSON.
  2. Every scenes/**/*.toml (every subdirectory of scenes/, found
     generically), parsed with tomllib,
     validates against the schema. A file that another scene pulls in
     through [[include]] is a fragment, not a scene: it validates
     against the fragment schema the document names under
     `x-director.fragment` (`#/$defs/FragmentDto`, the struct the
     engine parses an included file with). Its including scene
     validates as written (the [[include]] table only holds `path`).
  3. Negative checks: a misspelled key in a table (every table rejects
     unknown keys, including the top level, [[entity]], [[track]] and
     its keyframes, [[cut]], [outline] and [post]), a misspelled
     table name, and a misspelled enumerated value must FAIL schema
     validation, and `director render` must reject the same text too
     (exit 1, message naming the key or value).

Validation uses the `jsonschema` package (Draft 2020-12):
  pip install jsonschema

usage: DIRECTOR_BIN=target/release/director python3 scripts/check-scene-schema.py
Exit 0 iff every check passes.
"""
import glob
import json
import os
import subprocess
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.abspath(os.environ.get(
    "DIRECTOR_BIN", os.path.join(ROOT, "target", "release", "director")))

try:
    import jsonschema
except ImportError:
    print("error: the jsonschema package is required (pip install jsonschema)",
          file=sys.stderr)
    sys.exit(1)

FAILURES = []


def ok(name, detail=""):
    print(f"PASS  {name} {detail}".rstrip())


def fail(name, detail=""):
    FAILURES.append(name)
    print(f"FAIL  {name} {detail}".rstrip())


def schema_text(*args):
    p = subprocess.run([BIN, "schema", *args], cwd=ROOT, capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"error: director schema {' '.join(args)} exited {p.returncode}: {p.stderr}")
    return p.stdout


def first_error(validator, instance):
    errs = sorted(validator.iter_errors(instance), key=lambda e: list(e.absolute_path))
    if not errs:
        return None
    e = errs[0]
    where = "/".join(str(p) for p in e.absolute_path) or "(root)"
    return f"{where}: {e.message[:200]}"


def include_targets(paths):
    """Files pulled in by [[include]], resolved like the engine does:
    relative to the including file's directory (nested includes too)."""
    targets, todo = set(), list(paths)
    while todo:
        p = todo.pop()
        try:
            with open(p, "rb") as f:
                doc = tomllib.load(f)
        except (OSError, tomllib.TOMLDecodeError):
            continue
        for inc in doc.get("include", []):
            t = os.path.normpath(os.path.join(os.path.dirname(p), inc.get("path", "")))
            if t not in targets:
                targets.add(t)
                todo.append(t)
    return targets


def main():
    if not os.path.isfile(BIN):
        print(f"error: binary not found: {BIN} (set DIRECTOR_BIN)", file=sys.stderr)
        return 1

    # 1. Deterministic, parseable output.
    a, b = schema_text(), schema_text()
    if a != b:
        fail("schema deterministic", "-> two runs differ")
    else:
        ok("schema deterministic", f"-> {len(a.encode())} bytes, identical twice")
    schema = json.loads(a)
    jsonschema.Draft202012Validator.check_schema(schema)
    ok("schema is a valid draft 2020-12 schema")
    root_v = jsonschema.Draft202012Validator(schema)
    frag_ref = schema["x-director"]["fragment"]
    frag_v = jsonschema.Draft202012Validator(
        {"$schema": schema["$schema"], "$ref": frag_ref, "$defs": schema["$defs"]})

    # 2. Every shipped scene validates.
    # WP-G: every subdirectory, not a hand-kept list.
    scenes = sorted(glob.glob(os.path.join(ROOT, "scenes", "**", "*.toml"),
                              recursive=True))
    fragments = include_targets(scenes)
    n_scene = n_frag = 0
    for path in scenes:
        rel = os.path.relpath(path, ROOT)
        with open(path, "rb") as f:
            doc = tomllib.load(f)
        is_frag = os.path.normpath(path) in fragments
        err = first_error(frag_v if is_frag else root_v, doc)
        if err:
            fail(f"validate {rel}", f"-> {'fragment ' if is_frag else ''}{err}")
        elif is_frag:
            n_frag += 1
        else:
            n_scene += 1
    if n_scene + n_frag == len(scenes):
        ok("shipped scenes validate",
           f"-> {n_scene} scenes against the root schema, {n_frag} include "
           f"fragment(s) against {frag_ref}")

    # 3. Negative checks (and one control), cross-checked with the engine.
    cases = [
        # (name, scene, table header, inserted line, schema must reject?, engine needle)
        ("light outer_angel", "scenes/volumetric-spot.toml", "[[light]]",
         "outer_angel = 30.0", True, "outer_angel"),
        ("environment fog_densty", "scenes/fog-glow.toml", "[environment]",
         "fog_densty = 0.1", True, "fog_densty"),
        ("ao radus", "scenes/ao-orbit.toml", "[ao]",
         "radus = 1.0", True, "radus"),
        ("motion-blur shuter_angle", "scenes/motion-blur.toml", "[motion-blur]",
         "shuter_angle = 0.5", True, "shuter_angle"),
        ("entity.material roughnes", "scenes/material-rough-metal.toml", "[entity.material]",
         "roughnes = 0.5", True, "roughnes"),
        ("post tonemapping value", "scenes/post-tonemap.toml", "[post]",
         None, True, "aces"),
        ("post blom", "scenes/post-bloom.toml", "[post]",
         "blom = true", True, "blom"),
        # header None: the line is appended at the end of the file.
        ("top-level table motionblur", "scenes/motion-blur.toml", None,
         "[motionblur]\nshutter_angle = 0.5", True, "motionblur"),
        ("top-level duraton", "scenes/orbit.toml", "height = 360",
         "duraton = 48", True, "duraton"),
        ("entity rotaton", "scenes/orbit.toml", "[[entity]]",
         "rotaton = [0.0, 45.0, 0.0]", True, "rotaton"),
        ("entity.particle table", "scenes/particles-fire.toml", "[[entity]]",
         "particle = { effect = \"fire\" }", True, "particle"),
        ("track taget", "scenes/aa-fxaa.toml", "[[track]]",
         "taget = \"cube\"", True, "taget"),
        ("track.keyframes valeu", "scenes/aa-fxaa.toml", "[[track.keyframes]]",
         "valeu = [0.0, 0.0, 0.0]", True, "valeu"),
        ("cut frmae", "scenes/aa-fxaa.toml", "[[cut]]",
         "frmae = 2", True, "frmae"),
        ("outline widht", "scenes/outline.toml", "[outline]",
         "widht = 1.1", True, "widht"),
        # A truncated gamepad axis name: the schema's enum and the
        # loader's exact match both reject it.
        ("input move_x_axis gamepad:Left", "scenes/input-gamepad-timeline.toml", "[input]",
         None, True, "gamepad:Left"),
        ("output transparent_backgroud", "scenes/output-transparent.toml", "[output]",
         "transparent_backgroud = true", True, "transparent_backgroud"),
        ("output.video codek", "scenes/output-video.toml", "[output.video]",
         "codek = \"h264\"", True, "codek"),
        ("output.video audio_bitrate type", "scenes/output-video.toml", "[output.video]",
         "audio_bitrate = \"192k\"", True, "audio_bitrate"),
        ("top-level fps float", "scenes/orbit.toml", "height = 360",
         "fps = 29.97", True, "[30000, 1001]"),
    ]
    for name, scene, header, line, must_reject, needle in cases:
        path = os.path.join(ROOT, scene)
        text = open(path).read()
        lines = text.splitlines()
        if header is None:
            at = len(lines) - 1
            lines.append("")
        else:
            try:
                at = next(i for i, l in enumerate(lines) if l.strip() == header)
            except StopIteration:
                fail(f"negative {name}", f"-> {scene} has no {header} table")
                continue
        if line is None and header == "[input]":
            # Truncated gamepad axis: rewrite the table's move_x_axis.
            j = next(i for i in range(at + 1, len(lines))
                     if lines[i].split("=")[0].strip() == "move_x_axis")
            lines[j] = 'move_x_axis = "gamepad:Left"'
        elif line is None:
            # Misspelled enumerated value: rewrite the table's tonemapping.
            j = next(i for i in range(at + 1, len(lines))
                     if lines[i].split("=")[0].strip() == "tonemapping")
            lines[j] = 'tonemapping = "aces"'
        else:
            lines[at + 1:at + 1] = line.split("\n")
        mutated = "\n".join(lines) + "\n"
        doc = tomllib.loads(mutated)
        err = first_error(root_v, doc)
        if must_reject and err is None:
            fail(f"negative {name}", "-> schema accepted the misspelling")
            continue
        if not must_reject and err is not None:
            fail(f"negative {name}", f"-> schema rejected a key the engine ignores: {err}")
            continue
        # Engine cross-check: the same text must be a hard error (or,
        # for the control, must render). The file sits next to the
        # original so relative paths still resolve.
        tmp = os.path.join(os.path.dirname(path), f".schema-check-{os.getpid()}.toml")
        try:
            with open(tmp, "w") as f:
                f.write(mutated)
            p = subprocess.run([BIN, "render", tmp, "--frames", "1", "--out",
                                os.path.join(ROOT, "renders", "check-scene-schema")],
                               cwd=ROOT, capture_output=True, text=True, timeout=300)
        finally:
            os.remove(tmp)
        out = p.stderr + p.stdout
        if p.returncode != 1 or needle not in out:
            fail(f"negative {name}", f"-> engine rc={p.returncode}, wanted 1 naming {needle!r}: {out.strip()[-200:]}")
        else:
            ok(f"negative {name}", f"-> schema rejects ({err[:90]}); engine rejects too")

    # --table: one table's subschema validates that table; unknown name errors.
    entity = json.loads(schema_text("--table", "entity"))
    ent_v = jsonschema.Draft202012Validator(entity)
    with open(os.path.join(ROOT, "scenes", "grammar-entity.toml"), "rb") as f:
        ents = tomllib.load(f)["entity"]
    err = first_error(ent_v, ents)
    if err:
        fail("--table entity", f"-> {err}")
    else:
        ok("--table entity", f"-> validates the {len(ents)} [[entity]] tables of grammar-entity.toml")
    p = subprocess.run([BIN, "schema", "--table", "entitty"], cwd=ROOT,
                       capture_output=True, text=True)
    if p.returncode != 1 or "valid tables:" not in p.stderr or "entity" not in p.stderr:
        fail("--table unknown", f"-> rc={p.returncode} {p.stderr.strip()[:200]}")
    else:
        ok("--table unknown", "-> exit 1, lists the valid table names")

    print(f"\nCHECK-SCENE-SCHEMA: {'OK' if not FAILURES else 'FAILED: ' + ', '.join(FAILURES)}")
    return 0 if not FAILURES else 1


if __name__ == "__main__":
    sys.exit(main())
