# Agent Authoring Guide

Director's first user is an AI agent. This guide is the loop: write a
scene, validate it, preview it, compare it, finish it into video. Every
step has a CLI form and an MCP form; they share one renderer and one
scene loader, so a scene that validates in one validates in the other,
and a frame rendered by one hashes identically to the same frame
rendered by the other (raw-pixel SHA-256 — see "Trust the hashes").

## The loop

```
write TOML  →  validate  →  preview  →  diff  →  finish
   (save_scene or a file)   (validate_scene)   (--preview)   (director diff)   (finish / finish_video)
```

1. **Write TOML.** A scene is a TOML file: `name`, `style`,
   `duration_frames`, `width`/`height`, `[[light]]`, `[[entity]]`,
   `[[track]]`, `[[cut]]`, optional `[environment]`. Full format:
   `src/scene_file/mod.rs` header comments; the worked example below is a
   complete scene. Save it with MCP `save_scene` (name + TOML text) or
   write `scenes/<name>.toml` yourself.

   The grammar is also machine-readable: `director schema` (MCP
   `get_scene_schema`) prints a JSON Schema (draft 2020-12) of the
   whole scene file, derived from the structs that parse it, and
   `director schema --table light` prints one top-level table. Check
   your TOML against it (parse it to JSON, validate with any JSON
   Schema validator) before rendering: it catches a misspelled key in
   any table, a misspelled table name, a wrong type, a missing required
   key and an unknown enumerated value (style, shape, kind, easing,
   tonemapping, ...). Every table rejects unknown keys, in the schema
   (additionalProperties: false) and in the loader alike. A
   fixed-size array (`position = [x, y, z]`, colours, `cells`, ...)
   with too many or too few values is a hard error naming the line,
   in every table and in included fragments (until package I the
   loader silently dropped extra values). The schema
   does not carry value ranges or cross-field rules;
   `validate_scene` remains the authority.
2. **Validate.** MCP `validate_scene` parses with the CLI's own loader
   and returns `valid: true` plus counts — or a `-32602` error carrying
   the exact message the CLI prints for that file. It never renders.
   On the CLI there is no separate validate command: rendering *is*
   validation (a bad scene exits 1 with the message). Validate before
   any long render; a 720-frame render of a scene with a typo in frame
   700's keyframe fails fast at parse time, not at frame 700.
3. **Preview.** `director render scenes/x.toml --frames 48 --preview`
   renders every 4th frame (0, 4, 8, …) — a 48-frame scene in ~9 s.
   Preview frames are byte-identical to the same-named frames of a
   full render (saved files keep their original frame numbers), so a
   preview *is* the full render, sampled. `--stride N` picks any step;
   explicit `--stride` wins over `--preview`. This includes film grain
   (keyed on the saved frame number) and motion blur: the blur reads
   the previous rendered frame, so a motion-blur preview or shard also
   renders frame N-1 before each saved frame N (never saved), and
   costs up to twice the frames. A `[physics]` scene's preview or
   shard renders every frame from 0 (the solver state is its step
   history), so it costs as much as the full render up to its last
   frame. Gate: `tests/preview_identity.rs`.
4. **Diff.** `director diff renders/a renders/b [--out sheet.png]`
   prints a per-frame table (mean abs pixel diff + % differing pixels)
   and writes a contact sheet (A left, B right; without `--out` it
   goes to `renders/b/diff-contact-sheet.png`, inside B, never the
   current directory). Exit 0 iff every
   frame in A has a same-named, same-size match in B; differing pixels
   alone do not fail. Use it to check that an edit did what you meant
   (and nothing else): diff the new render against the old one.
   **Look at it.** A hash says *whether* a frame changed, not what it
   shows. Look at the frames themselves. On MCP, `render_scene` with
   `return_frames: "first,last"` returns those frames as PNG image
   content, downscaled to `max_edge` (default 512). `get_frames` reads
   any existing render directory the same way, and with
   `contact_sheet: true` returns one sheet of up to 100 frames, its
   grid as JSON (`cells` = frame number per tile). On the CLI,
   `director sheet renders/x --frames every:4 --out sheet.png` writes
   the sheet and prints its grid.
   **Measure it.** `director probe scenes/x.toml --frames 0,24
   --visibility` (MCP `probe_scene`) answers "is the subject in frame,
   how big, how far, is it hidden behind something, is the frame too
   dark" with numbers. Per object you get the screen box,
   `in_frame`, frame fraction, distance and occluded fraction, plus a
   luma histogram of the frame. Use it instead of guessing from a
   thumbnail. `--passes depth,normal,object_id` on `render` (MCP
   `passes`) writes the per-pixel depth, normal and object-id images
   these numbers come from. The colour frames are byte-identical with
   or without any of this.
5. **Finish.** `director finish renders/x renders/x.mp4 [fps]` encodes
   the PNGs (default H.264/yuv420p MP4) and verifies with ffprobe (frame
   count == PNG count, duration == frames/fps within 0.05 s). fps and
   encode settings come from `manifest.json` (the scene's `fps`, default
   24, and `[output.video]` — see "Output, frame rate, long renders");
   MCP `finish_video` is the same step. `--audio-bed` mixes in the lavfi
   bed (brown noise + C-major pad) as AAC, or mux a file with `--audio`.

## MCP tools (16)

| Tool | What it does | Renders? |
| --- | --- | --- |
| `list_mechanisms` | The mechanism registry (`mechanisms.toml`): every thing the engine can do, by name/kind/status; filter by kind or status | No |
| `describe_mechanism` | One mechanism in full: parameters with ranges/defaults, effects, example scene + pinned hash | No |
| `list_styles` | Style packs by name (`pbr`, `toon`, `flat`, `wire`) | No |
| `list_scenes` | Scenes under `scenes/` and its subdirectories (nested names are paths: `acceptance/s1-nave-wide`) with style, entity count, `has_timeline`; `[[include]]` fragments are marked `fragment: true` | No |
| `save_scene` | Validate TOML with the CLI loader, then write `scenes/<name>.toml`; refuses to overwrite unless `overwrite=true` | No |
| `validate_scene` | Parse-only validation; bad scene → `-32602` with the CLI's message | No |
| `describe_scene` | Structured summary: entities, lights, tracks, cuts, environment | No |
| `get_scene_schema` | The scene TOML grammar as JSON Schema (draft 2020-12), same bytes as `director schema`; optional `table` (e.g. `entity`, `light`, `motion-blur`) for one top-level table, an unknown table → `-32602` listing the valid names | No |
| `validate_shader_patch` | Validate a shader patch (hook + WGSL snippet + declared uniforms) without rendering; bad patch → `-32602` naming the problem. Same validator the scene loader uses, so a patch that validates here renders. Parameters: `hook` (`toon.fragment_color` \| `flat.fragment_color` \| `post.color`), `code` (WGSL snippet), `uniforms` (name → f32, max 8), `style` (scene style for the hook/style check — default: the hook's own style for material hooks, `"pbr"` for `post.color`; pass it when the patch will render under a different style than the hook's own, e.g. a `post.color` patch on a toon scene) | No |
| `get_render_manifest` | Get + verify a render directory's `manifest.json` (scene, include, image and asset hashes) against this host; returns MATCH / ENV-MISMATCH / MISMATCH. Never renders | No |
| `render_scene` | Scene file or inline TOML → frames (PNG; `format` png16 / exr overrides `[output] format`) + raw-sample hashes; `frame_range` / `stride` (the CLI's flags) and `resume` fill one directory over several calls. Optional `passes` (`depth`, `normal`, `object_id` images + legend, listed in the manifest and kept consistent across calls), `depth_range` ([near, far] m), `return_frames` (frames this call covers, as PNG image content; at most 16) and `max_edge` (default 512, 16..=2048) | Yes |
| `get_frames` | Frames of an existing render dir as PNG image content (long edge ≤ `max_edge`), or `contact_sheet: true` for one sheet of ≤ 100 frames + its grid JSON; `pass` picks a pass image | No |
| `probe_scene` | Numbers per frame: camera, lights, per-object bounds / screen box / `in_frame` / frame fraction / distance / hidden, image stats (luma histogram, mean, median, clipped black / white); `visibility` adds visible pixels, visible box, occluded fraction. At most 64 frames | Yes (selected frames) |
| `bake_scene` | Bakes the scene's `[[probe]] source = "bake"` light probes into the on-disk cache without rendering frames; returns the cache key, hit / miss, seconds and per-probe texel hashes (the manifest's `inputs.bake`). Renders bake on demand anyway | Yes (capture views only) |
| `render_demo` | Built-in demo scene in a named style | Yes |
| `check_determinism` | Render twice, compare every frame hash | Yes (×2) |
| `finish_video` | Encode a PNG dir into a verified video: fps + `[output.video]` from the manifest, per-call overrides (`fps`, `codec`, `crf`, `preset`, `pix_fmt`, `profile`, `container`, `audio`, `audio_bitrate`, `no_audio`, `audio_bed`); a directory with gaps → error listing the missing frames | No (ffmpeg) |

Renders are serialized (one Bevy app at a time) and capped at 600
rendered frames per call (longer scenes: several `frame_range` calls
into one `out_dir`). Hashes = the values `director render --hash` prints.

Start from the registry, not from memory: `list_mechanisms` is the
complete list of things the engine can do (if it is not in the
registry, the engine cannot do it), and `describe_mechanism` gives
one mechanism in full — parameters with valid ranges and defaults,
effects, example scene, pinned hash. The registry file
(`mechanisms.toml`) is the authority; `docs/mechanisms.md` is the
reader's guide to it, with worked compositions. A mechanism with
`status = "reserved"` does not exist yet — it is a named slot for
future work, not a claim.

## Worked example

A red cube slides left → right over 24 frames; the camera cuts from
a front view to a high back view at frame 12. Save it as
`scenes/guide-example.toml` (via `save_scene`, name
`"guide-example"`), then run the loop:

```toml
name = "guide-example"
style = "pbr"
duration_frames = 24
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
position = [-2.0, 0.5, 0.0]
color = [255, 80, 40]

[[entity]]
name = "ground"
shape = "disc"
size = [4.0]
position = [0.0, 0.0, 0.0]
color = [255, 255, 255]

[[track]]
name = "cube_slide"
kind = "translation"
target = "cube"
[[track.keyframes]]
frame = 0
value = [-2.0, 0.5, 0.0]
easing = "smoothstep"
[[track.keyframes]]
frame = 23
value = [2.0, 0.5, 0.0]

[[track]]
name = "cam_a"
kind = "camera_position"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 2.0, 7.0]
[[track.keyframes]]
frame = 23
value = [0.0, 2.0, 7.0]

[[track]]
name = "cam_a_target"
kind = "camera_look_at"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]
[[track.keyframes]]
frame = 23
value = [0.0, 0.5, 0.0]

[[track]]
name = "cam_b"
kind = "camera_position"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 5.0, -6.0]
[[track.keyframes]]
frame = 23
value = [0.0, 5.0, -6.0]

[[track]]
name = "cam_b_target"
kind = "camera_look_at"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]
[[track.keyframes]]
frame = 23
value = [0.0, 0.5, 0.0]

[[cut]]
frame = 12
camera = "cam_b"
```

```bash
# 1. Validate (MCP validate_scene, or just render — a bad scene exits 1).
# 2. Preview: 6 frames (0, 4, 8, 12, 16, 20) in a few seconds.
./target/release/director render scenes/guide-example.toml --frames 24 --preview --out renders/guide-preview --hash
# 3. Full render once the preview reads right.
./target/release/director render scenes/guide-example.toml --frames 24 --out renders/guide --hash
# 4. Diff preview vs full render: the 6 shared frames must read 0.0000 / 0.00%.
./target/release/director diff renders/guide-preview renders/guide --out renders/guide-diff.png
#    6 frames compared (6 identical), max mean_abs_diff 0.0000, exit 0.
#    (diff compares A's frames against B — the full render's extra frames
#     don't fail the run.)
# 5. Finish: 24 frames @ 24 fps = 1.000 s MP4.
./target/release/director finish renders/guide renders/guide.mp4
#    finish: OK — 24 frames @ 1.000s -> renders/guide.mp4
```

Check the cut landed where you asked: frame 11 and frame 12 of the
full render must differ sharply (front camera vs back camera) while
frames 0–11 change only by the cube's slide. `director diff` of the
render against itself is the zero baseline (every row `0.0000 0.00%`).

## Game mode (`director run`)

`director run` is the fixed-timestep game mode (as opposed to
`director render`, the offline renderer). It runs the scene's game
systems — `[input]`, `[character]`, `[[behaviour]]`, `[[zone]]`,
`[gameplay]`, `[hud]` — one fixed 1/60 s tick at a time, driven by
the `FrameTick` clock. The tick contract (tick 0 is the setup tick,
trace line tick N shows the state after max(0, N−1) solver steps,
no phantom tick past the last covered tick) is section 17 of
`docs/mechanisms.md`.

- **Headless** (`director run --headless`): the deterministic mode.
  No window; the same fixed-step App driven without wall-clock
  input, emitting frames plus `input-log.json`, `state-trace.json`,
  and `manifest.json` (plus `trace.jsonl` / `events.json` for
  `[gameplay]` scenes). Headless runs are pinned like renders.
- **Windowed** (`director run`, no `--headless`): a winit window
  with live keyboard/mouse/gamepad input. `--frames N` exits after
  N fixed ticks and writes the run outputs (but never
  `manifest.json`). **Windowed runs are never pinned**: their frames
  depend on wall-clock pacing.
- **`--frames N`**: run exactly N fixed ticks, then exit. The run
  covers ticks `0..=N-1` exactly.
- **`--replay <log>`**: replace the scene's own `[input]` events
  with a recorded `input-log.json`; replaying a log must reproduce
  the run exactly.
- **`--max-steps N`** (windowed only, default 5): the
  spiral-of-death cap — a `Time::<Virtual>` max delta of N/60 s.
  A slow frame drops RENDERED frames, never simulation ticks.

Run outputs by mode (the authority; full field schemas are in the
"Run output files" subsection of section 17 of
`docs/mechanisms.md`):

| file | render | headless run | windowed (after loop 14) |
|---|---|---|---|
| frames | yes | yes | shown, never saved |
| manifest.json | yes | yes | NO |
| input-log.json | NO | yes | yes (only when `--frames` given) |
| state-trace.json | NO | yes | yes (only when `--frames` given) |
| trace.jsonl | yes, iff `[gameplay]` | yes, iff `[gameplay]` | yes, iff `[gameplay]` AND `--frames` given |
| events.json | yes, iff `[gameplay]` | yes, iff `[gameplay]` | yes, iff `[gameplay]` AND `--frames` given |
| physics trace | yes, iff `--trace` + `[physics]` | yes, iff `--trace` + `[physics]` | yes, iff `--trace` + `[physics]` |
| audio-triggers.json | yes, iff `[audio]` | yes, iff `[audio]` | NO (windowed plays audio; the log is the headless record) |

Sections §§17–21 of `docs/mechanisms.md` cover game mode:

17 Fixed-timestep game loop, deterministic input, behaviours, level loading (loop 12, Team 1)
18 Physics — collision + rigid-body dynamics (loop 12, Team 2)
19 Animation: skeletal playback, blending, IK (loop 12, team 3)
20 Audio (`[audio]`, loop 12, Team 4)
21 Gameplay logic, HUD, and game state (loop 12, Team 5)

## Scene format, quickly

- **Entities:** `shape = "cube" | "sphere" | "disc" | "plane"`
  (needs `size` + `color`), or kit `kind = "terrain" | "tree" |
  "house" | "character"` (assemblies from the 4 primitives; `count` +
  `placement = "grid" | "line" | "scatter"` + `seed` instances them
  deterministically). Entity rows also take the `[[light]]` row
  layouts (WP-H1): `"line"` + `step = [x, y, z]`, `"grid"` +
  `columns` + `grid_spacing = [x, z]`, `"ring"` + `ring_radius` (+
  `ring_start_deg`, `ring_align = true` to face each instance
  outward), `"scatter"` + `scatter_size = [x, y, z]` (3D box, no
  forced yaw or scale; opt in with `scale_variation` 0..1 and
  `yaw_variation` 0..=180 deg). An entity row and a light row with
  the same `position`, `count`, layout and `seed` land on the same
  points. Mixing `spacing` / `area` with these keys is a hard error.
  Example: `scenes/placement-rows.toml` (control `-off`, physics
  `placement-physics.toml`). An `[entity.light]` table (WP-H2) puts
  one point or spot light on a shape or model entity, at a local
  `offset`, on every instance of a `count` row: `kind`, `intensity`
  (lm), optional `color`, `range`, `radius`, spot `direction` (local
  axis, required) / `outer_angle` / `inner_angle`, `shadows = true`
  (default off). It is a child of the entity, so it follows tracks,
  physics and joints (`parent = "<model>/<node>"`) in the same frame.
  Refused on kits, particles (use `[entity.emitter] light_count`) and
  style wire. Example: `scenes/entity-lights.toml`. Optional `scale` / `rotation` (Euler degrees) on
  any entity. Integers parse wherever a float is expected
  (`intensity = 600` == `600.0`). Size semantics: sphere
  `size = [r]` is the RADIUS (diameter 2r); disc `size = [r]` is the
  radius; cube `size = [x, y, z]` is FULL extents; plane `size = [w]`
  or `[w, d]`; collider ball `size = [radius]`, capsule
  `[radius, length]`, cylinder `[radius, height]` (see §7.2.1 and
  §18 of `docs/mechanisms.md`).
- **glTF models:** `model = "models/Fox.glb"` (+ optional
  `animation = "<clip>"`) instead of `shape`/`kind`. Models are not in
  git: run `./scripts/fetch-models.sh` first (pinned, hash-checked), and
  `python3 scripts/check-models.py` to re-run every model check. See
  `docs/models.md`. glTF material extensions: only those Bevy 0.20.1's
  loader really turns into StandardMaterial fields load —
  `KHR_materials_anisotropy`, `KHR_materials_clearcoat`,
  `KHR_materials_emissive_strength`, `KHR_materials_ior`,
  `KHR_materials_specular`, `KHR_materials_transmission`,
  `KHR_materials_volume`, textures included (the engine enables the
  four `pbr_*` texture features). Any other entry in
  `extensionsUsed` is a hard error naming it. In toon / flat only
  `KHR_materials_emissive_strength` is allowed (the re-materialing
  keeps base colour and emission only). `[entity.material]` on a model
  takes `base_color` (sRGB), `roughness`, `metalness` (WP-I1: they
  REPLACE the file's factors, which Bevy multiplies by the textures;
  `base_color_texture = "drop"` / `metallic_roughness_texture = "drop"`
  remove the texture for a flat value), `clearcoat`,
  `clearcoat_perceptual_roughness`, `anisotropy_strength`,
  `anisotropy_rotation`, `emissive_exposure_weight`, `reflectance`,
  `specular_tint`, `unlit`, `fog_enabled`. Table keys hit EVERY
  material; `[entity.material.per_material."<glTF name>"]` or
  `."#<index>"` targets one (`describe_scene` lists each model's
  materials; an unknown name is a hard error listing them). toon /
  flat take `base_color`, `base_color_texture` and `per_material`
  only; other keys are hard errors (the file owns them). Examples:
  `scenes/gltf/gltf-material-override.toml`,
  `scenes/gltf/gltf-model-factors.toml`,
  `scenes/gltf/gltf-model-per-material.toml`.
- **Game systems** (game mode — see "Game mode (`director run`)"
  above): one line per table, with its section in
  `docs/mechanisms.md`:
  - `[input]` — §17 (declared axes, events, mouse-look, gamepad)
  - `[character]` — §21 (kinematic character controller)
  - `[[behaviour]]` — §17 (conditions + actions)
  - `[[zone]]` — §17 (trigger zones for behaviours)
  - `[gameplay]` — §21 (health/damage, triggers, state machines, events)
  - `[hud]` — §21 (text, bars, buttons)
- **Characters (WP-E, `docs/mechanisms.md` §19.1–19.4).** Look up a
  model's clips, node / bone names and morph targets with the MCP
  `describe_scene` tool (`models` key) before writing names; unknown
  names are hard errors that list the valid ones. Several
  `[[animation]]` entries on one model are a **normalized** weighted
  mix (only the ratio of the weights matters). Cross-fade:
  `stop_frame` + `fade_out` on the outgoing clip, `start_frame` +
  `fade_in` on the incoming one; `time_offset` (seconds) shifts a
  clip's clock; `bones` / `exclude_bones` mask a clip to node
  subtrees; `clip = "#0"` picks an unnamed clip. Param tracks:
  `entity.<m>.clip.<clip>.weight|speed|time`,
  `entity.<m>.morph.<target>` (name, `<node>/<target>` or index; value
  in [-1, 1]), `entity.<m>.bone.<node>.rotation|translation|scale`
  (rotation is Euler XYZ degrees); `bone_mode` / `morph_mode =
  "override" | "add"` on the model entity. Careful: in `override`
  (the default) a bone `rotation` replaces the joint's rotation — with
  no clip playing that is the rest pose, so on a model with rotated
  rest joints a small value folds the joint; use `bone_mode = "add"`
  for an offset. A mode written in an `[[include]]` fragment may go
  unused by a scene that does not animate that model; in the root
  file an unused mode is a hard error. Attach a shape or model to a
  bone with `parent = "<model>/<node>"` (local units are the node's,
  so Fox at scale 0.01 means centimetres). All of it is a pure function
  of the frame index (shards equal full renders) and works in pbr, toon
  and flat. Examples: `scenes/anim-fox-crossfade.toml`,
  `anim-fox-mask.toml`, `anim-fox-clip-tracks.toml`,
  `anim-fox-bone-track.toml`, `anim-fox-attach.toml`,
  `scenes/gltf/gltf-morph-tracks.toml`.
- **Secondary motion (spring bones):** `[[spring]] model = "fox"
  chain = "b_Tail01_012"` (a root node: the chain follows single
  children to the leaf; or a list of nodes) makes the chain lag, swing
  and settle behind the animated pose (the VRM 1.0 spring bone model:
  `stiffness` [0, 32] default 1, `damping` [0.01, 1] default 0.4,
  `gravity` [0, 32] + `gravity_dir`, `wind` + `wind_turbulence` /
  `wind_frequency` / `wind_seed`, sphere / capsule `colliders` on
  nodes with a joint hit `radius`). World space: moving the model
  swings it. Sub-stepped at 1/240 s, so 24, 30 and 60 fps move alike;
  a pure function of the frame index (shards, `--stride` and
  `--preview` re-simulate the skipped frames first). The last node is
  the tip and is not rotated; anything attached to a chain node follows
  it. A rotation bone track on a simulated joint, a branching root,
  nested chains, and `[physics]` / `[gameplay]` / `[[behaviour]]` /
  `[character]` in the scene are hard errors. Pick the chain from
  `describe_scene`'s node list. Examples: `scenes/gltf/spring-fox-step.toml`,
  `spring-fox-walk.toml`, `spring-rod-collider.toml`
  (docs/mechanisms.md §19.5).
- **Tracks:** `kind = "translation" | "rotation_euler" | "scalar" |
  "camera_position" | "camera_look_at"`. Camera tracks pair by name
  (`cam_a` + `cam_a_target`); `[[cut]]` names a `camera_position`
  track and the cut lands on exactly that saved frame. Scalar tracks
  target `"key_light"` (light intensity) or `"camera"` (fov).
  Keyframe values are `[x, y, z]` for Vec3 kinds, a single number for
  scalar; `easing = "linear" | "smoothstep"` (default linear), or any
  easing listed under "Animating any parameter" below. A Vec3 track
  may set `interpolation = "catmull_rom"` (default `"linear"`). A
  fourth family, `kind = "param"`, animates other knobs by address
  (same section).
- **Environment:** one line `[environment] preset = "day" | "sunset" |
  "night" | "foggy"` changes sky, sun position/intensity, fog, ambient
  light, and adds a visible sun disc. Two honest limits: the toon
  shader does not sample scene fog (fog visibly hazes PBR only), and
  the toon sun disc reads as a shaded grey disc, not a glowing sun
  (a style.rs fix is pending — see README known issues).
- **Post-processing:** `[post]` sets `tonemapping` (default
  `"linear"`; all ten Bevy modes: `none`, `linear`, `reinhard`,
  `reinhard-luminance`, `aces-fitted`, `agx`,
  `somewhat-boring-display-transform`, `tony-mc-mapface`,
  `blender-filmic`, `khronos-pbr-neutral`) and bloom
  (`bloom = true`, default off) with knobs `bloom_intensity`,
  `bloom_low_frequency_boost`,
  `bloom_low_frequency_boost_curvature`, `bloom_high_pass_frequency`,
  `bloom_threshold`, `bloom_threshold_softness`,
  `bloom_composite = "energy-conserving" | "additive"`, and
  `bloom_scale = [x, y]` (each > 0; `[4, 1]` stretches the glow
  sideways, an anamorphic look). Unset knobs
  take Bevy's `Bloom::NATURAL` defaults. Any `bloom_*` knob without
  `bloom = true` is a hard error, as is an unknown mode, composite,
  or out-of-range value. Post applies at the framebuffer level, so it
  moves PBR, toon and flat alike: bloom always runs on the HDR main
  texture, and a non-linear tonemapper implies the HDR path too, so
  the fullscreen tonemapping node applies the curve once, uniformly,
  to every style. (Bevy 0.20 detail: on an LDR camera the fullscreen
  node is skipped and tonemapping happens in-shader per material —
  PBR only — which is why the engine takes the HDR path instead of
  leaving flat unmoved.) `linear` / `none`
  stay on the LDR pipeline. Examples: `scenes/post-tonemap.toml`,
  `scenes/post-bloom.toml`. Loop 9 adds four more `[post]` knobs:
  `vignette_strength` (0..=1, Bevy's native vignette — the strength
  IS the switch, absent or 0.0 = off; its shape: `vignette_radius`
  (default 0.75), `vignette_smoothness` (5.0), `vignette_roundness`
  (1.0 = circle, > 1 wider), each > 0 and each needing the strength), `chromatic_aberration_strength`
  (0..=1, Bevy's native chromatic aberration — same switch rule),
  `film_grain_strength` (0..=1, custom deterministic grain pass, last
  in the chain) with optional fixed `film_grain_seed`, and
  `auto_exposure = true` (custom per-frame metering, no history) with
  `auto_exposure_target` (0, 1], default 0.18) and
  `auto_exposure_speed` (0..=1, default 1.0 — the fraction of the
  metered correction applied per frame, NOT a temporal rate; Bevy's
  native auto-exposure is wall-clock-driven and cannot be
  deterministic here). Any `auto_exposure_*` knob without
  `auto_exposure = true` is a hard error, as is an out-of-range
  strength/target/speed. Auto-exposure implies HDR like bloom.
  Examples: `scenes/post-vignette.toml`,
  `scenes/post-chromatic-aberration.toml`, `scenes/post-film-grain.toml`,
  `scenes/post-auto-exposure.toml`.
- **Simulated particle emitters:** `[[entity]] kind = "particles"` +
  an `[entity.emitter]` table (instead of the `[entity.particles]`
  presets) is the generic, knob-driven emitter: `rate` (particles/s,
  optional `rate_frames = [start, end)`), `[[entity.emitter.burst]]`
  (`count` at `frame`, or on a gameplay event `on_event` [+
  `event_target`]), `max_particles`, `prewarm_frames`, `substeps`,
  emitter `shape = "point" | "box" | "sphere" | "cone"` + `shape_size`,
  `direction` + `spread` (cone half-angle, degrees) + `speed = [min,
  max]`, `gravity`, `drag`, `lifetime = [min, max]` (s), curves over
  life as `[[t, ...], ...]` keyframe lists (`size_over_life`,
  `color_over_life` `[t, r, g, b]`, `alpha_over_life`), `emissive`
  (radiance multiplier, unlit), `lit` (PBR-shaded, pbr only), `blend =
  "opaque" | "alpha" | "additive"`, `sprite = "square" | "disc" |
  "soft"`, `follow = "<shape entity>"` (the emitter rides that
  entity's translation track). `render = "billboard" | "ribbon"`;
  ribbons take `ribbon_source = "particles"` (a trail per particle)
  or `"emitter"` (one strip along the followed path), `ribbon_segments`,
  `ribbon_history` (frames), `ribbon_min_distance`, `ribbon_width` /
  `ribbon_fade` (curves over length, head = 0), `ribbon_facing =
  "camera" | "axis"` + `ribbon_axis`. Collision: `collide_ground` +
  `ground_height`, `[[entity.emitter.collider]] shape = "plane" |
  "box" | "sphere"` (box takes `rotation = [x, y, z]` Euler degrees,
  XYZ order; omitted = axis-aligned), `collide_with = ["<static
  entity>", ...]` (cube -> box, sphere -> sphere; an explicit
  `[entity.collider]` wins; disc/plane without one, heightmaps, models,
  emitters, character kits, track-driven and dynamic-body targets
  are hard errors), `bounce`, `friction`, `kill_on_hit`.
  `[[entity.emitter.sub_emitter]] on = "collision" | "death"`,
  `emitter = "<other emitter>"`, `count`, `inherit_velocity`. Entity
  `size = [s]` is the billboard width / ribbon width scale, `color`
  the constant colour, `seed` the stream. State at frame N is a pure
  function of N (the world is re-stepped from frame 0 when needed),
  so shards and strides match full renders. Every knob is a hard
  error when out of range, contradictory, or inert. Examples:
  `scenes/particles-burst-bounce.toml`,
  `scenes/particles-ribbon-follow.toml` (+ `-off` controls);
  `scenes/particles-collide-entities.toml` (+ `-off` control), full
  grammar in `docs/mechanisms.md` ("Simulated particle emitters").
- **Many point lights:** a point `[[light]]` takes `color = [r, g,
  b]` (also on directional lights), `range` (m, Bevy default 20 — the
  cluster cut-off; keep it short when there are hundreds) and `radius`
  (m, light size). `count` + `placement` expands one row into many
  lights centred on `position`: `"line"` + `step = [x, y, z]`,
  `"grid"` + `columns` + `grid_spacing = [x, z]`, `"ring"` +
  `ring_radius` (+ `ring_start_deg`), `"scatter"` + `scatter_size =
  [x, y, z]`. `intensity_variation` (0..=1) and `hue_variation`
  (0..=180 deg, needs a saturated `color`) jitter each instance from
  `seed`; a spot ring takes `ring_align = true` (each cone axis
  turned outward about +Y; write `direction` as seen from the +X
  instance). Shadows: every point light still casts one by default;
  more than 16 needs `[lighting] max_shadowed_point_lights = N` — the
  N with the highest `shadow_priority` (ties: earlier declared) keep
  their cubemap, the rest are unshadowed (a stderr line says how many
  were dropped). `[lighting]` also takes `point_shadow_map_size`
  (power of two 64..=4096, default 1024), `clustering = "cpu" |
  "gpu"` (+ `gpu_index_list_capacity`, `gpu_z_slice_list_capacity`),
  and the camera cluster grid: `cluster_mode = "fixed_z"`
  (`cluster_total`, `cluster_z_slices`) | `"xyz"`
  (`cluster_dimensions`) | `"single"` | `"none"`, with
  `cluster_first_slice_depth`, `cluster_far_z`,
  `cluster_dynamic_resizing`. A static ambient fill needs no preset:
  `[lighting] ambient_color = [r, g, b]` (default white) and
  `ambient_brightness` (cd/m², >= 0; default 80 without a preset, the
  preset's own value with one) replace the flat ambient term; absent =
  unchanged. With `ambient_brightness` set, an
  `environment.ambient_brightness` track is a hard error (one driver
  per value); `ambient_color` alone gives that track a light to drive
  without a preset. The per-light keys work in pbr, toon and
  flat (light loop, see the end of this guide); wire refuses them. Unknown
  `[[light]]` keys are hard errors. With an `[environment]` preset the
  first light is the sun: no `color` and no `count` on it. "First"
  is in merged order: the root file's `[[light]]` tables, then each
  `[[include]]`'s (nested includes before their fragment); the error
  names the light. Example:
  `scenes/many-lights.toml` (237 lights, + `-off`); full grammar in
  `docs/mechanisms.md` ("Many point lights").
- **Volumetric point lights + fog noise:** `volumetric = true` also
  works on a point light (and on a spot light — see below) (needs an enabled
  `[volumetrics]` table, no `shadows` key; `[volumetrics] enabled =
  false` switches every light's marker and reflector `volumetrics`
  off, e.g. for a shared fragment in a scene without fog): its own shadow cubemap carves shafts in every
  direction. Bevy gives point lights no per-light fog intensity and no
  anisotropy (`scattering_asymmetry` without a volumetric directional
  light is a hard error). `[volumetrics.density_noise]` makes the fog
  patchy: `seed`, `resolution` (8..=128), `frequency`, `octaves`,
  `persistence`, `contrast`, `amount`, and `scroll = [u, v, w]` (box
  widths per second; the offset is a pure function of the frame).
  Example: `scenes/volumetric-point-slats.toml` (+ `-off`); grammar in
  `docs/mechanisms.md` ("Volumetric point lights and density noise").

- **Texture maps:** `[entity.material.maps.<slot>]` with
  `path = "..."` (relative to the scene file) feeds one material slot
  from an image file: `base_color`, `normal`, `height` (derives a bump
  normal), `roughness`, `metallic`, `emissive`, `occlusion`,
  `clearcoat`, `clearcoat_roughness`, `clearcoat_normal`. Per map:
  `uv_scale` / `uv_offset` / `uv_rotation` (one placement per
  material — all maps must agree), `wrap = "repeat" | "clamp" |
  "mirror"`, `filter = "linear" | "nearest"`, `strength` (per slot),
  `color_space = "srgb" | "linear"`, `channel` (scalar slots), `flip_y`
  (normal). A missing file fails validation. pbr takes every slot;
  toon/flat take `base_color` only. Example:
  `scenes/texture-maps.toml`; reference: "Texture maps" in
  `docs/mechanisms.md`.
- **StandardMaterial scalars (WP-B2, pbr only):** `[entity.material]`
  also takes Bevy's own field names: `clearcoat` (0..=1, default 0 =
  no layer) + `clearcoat_perceptual_roughness` (0..=1, default 0.5),
  `anisotropy_strength` (0..=1, default 0) + `anisotropy_rotation`
  (RADIANS, -2π..=2π, default 0), `emissive = [r, g, b]` (LINEAR RGB,
  each 0..=100000, default black) + `emissive_exposure_weight` (0..=1,
  default 0), `reflectance` (0..=1, default 0.5) and `specular_tint =
  [r, g, b]` (sRGB 0..=255, default white), `double_sided`,
  `cull_mode = "back" | "front" | "none"` (default back), `unlit`,
  `fog_enabled` (default true). Inert or contradictory keys are hard
  errors naming the rule: a clear-coat or anisotropy partner key
  without its strength > 0, `emissive_exposure_weight` without
  emission, `double_sided = true` with back-face culling,
  `reflectance` / `specular_tint` on `metalness = 1`, `emissive` with
  an emissive map, `unlit = true` with any shading key. toon / flat
  refuse every one of them. Clear-coat maps: `maps.clearcoat` (R),
  `maps.clearcoat_roughness` (G), `maps.clearcoat_normal` (tangent
  space normal) — an unset `clearcoat` then means 1.0. Rect lights
  shade clear coat but ignore anisotropy (a Bevy limit). Examples (each
  with `-off`): `scenes/material-clearcoat.toml`,
  `scenes/material-clearcoat-map.toml`,
  `scenes/material-anisotropy.toml`, `scenes/material-specular.toml`,
  `scenes/material-emissive.toml`, `scenes/material-flags.toml`;
  reference: "StandardMaterial scalars" in `docs/mechanisms.md`.
- **Procedural patterns:** `[entity.material.pattern]` (`kind =
  "grid" | "offset_rows" | "checker" | "stripes" | "hex" | "voronoi"`,
  `cells`, `row_offset`, `gap_width`, `gap_depth`, `gap_color`,
  `cell_color`, `bevel`, `roundness`, `*_variation` + `seed`,
  `rotation`, `jitter`, `resolution`) is baked into `color` / `height`
  / `roughness` / `mask` images that a map reads with
  `pattern = "<output>"` instead of `path`. Example:
  `scenes/pattern-cells.toml`; reference: "Procedural patterns" in
  `docs/mechanisms.md`.
- **Relief from height:** with a height map on the material,
  `[entity.material.parallax]` (`method = "occlusion" | "relief"`,
  `layers`, `relief_steps`; pbr only; depth = the height map's
  `strength`) or `[entity.material.displacement]` (`subdivisions`,
  `scale` in metres, `midlevel`; real geometry, shape entities, every
  style). Examples: `scenes/relief-height.toml`, `scenes/relief-cube.toml`; reference:
  "Height-driven relief" in `docs/mechanisms.md`.
- **Spot lights and light cookies:** `kind = "spot"` (`position`,
  `direction` = cone axis, `intensity`, `range`, `inner_angle` /
  `outer_angle` in degrees; pbr / toon / flat; `range` also on point lights).
  `[light.cookie]` on any light kind (pbr / toon / flat) projects a greyscale
  mask from `path` or `[light.cookie.pattern]` (`output`, `channel`,
  `color_space`, `color`, `scale`, `offset`, `rotation`, `wrap`, `contrast`,
  `invert`, `strength`, `resolution`, `occludes`; directional also `size`,
  `tiled`, `center`; `occludes = true` also cuts the volumetric shaft (needs `volumetric = true` on the same light). `color = true` bakes the cookie in RGB (pattern source needs `output = "color"`); a cookie on a volumetric light also patterns its shaft in the fog. Example: `scenes/light-cookie.toml`; reference:
  "Spot lights and light cookies" in `docs/mechanisms.md`. Occlusion example: `scenes/light-cookie-occlusion.toml` (+ `-off`).
  A spot row also takes the many-lights keys `color`, `radius`,
  `count` + `placement` and the seeded variations (every instance
  shares the cone axis); `shadow_priority` is point-only and a hard
  error on a spot, and `volumetric = true` also works on a spot (needs an enabled `[volumetrics]` table; its own shadow map carves the cone). Example: `scenes/volumetric-spot.toml` (+ `-off`).
- **Long fog rays look blotchy?** Shadowed shafts seen across a long fog box (a large interior, a spot 20 m away) alias into jagged holes when a march step is wider than the shadow detail. Add `[volumetrics] jitter = 1.0` (a static per-pixel dither of the march start, deterministic) and, if the fine dither shows, raise `step_count` (96 with jitter is close to 256 without). Shadow map size does not help. Example: `scenes/volumetric-spot-far-jitter.toml` vs `volumetric-spot-far.toml`; see `docs/mechanisms.md` §9.8.
- **Styles:** `pbr` (default), `toon` (cel + outline), `flat`
  (faceted, no outlines), `wire` (wireframe). A scene file's `style`
  wins over `--style`; an unknown style exits 1 listing the valid ones.

## Output, frame rate, long renders

**`fps`** (top level, default 24) is the scene's frame rate: an
integer (`fps = 30`) or an exact pair (`fps = [30000, 1001]` for
29.97, `[24000, 1001]` for 23.976, `[60000, 1001]` for 59.94; a
decimal like `29.97` is a hard error naming the pair). Timeline
keyframes stay frame numbers, so `fps` does not retime them; it
converts frames to seconds for the knobs written in seconds —
simulated emitters (`rate` per second, `lifetime`, `speed`,
`gravity`, `drag`: the simulation step is 1/fps), loop-10 particle
motion, fog-noise `scroll`, glTF clip time — and it is the rate
`finish` plays at. It is recorded in `manifest.json` (`render.fps`).
Rates that do NOT follow `fps` (fixed 1/60 s, unchanged on purpose):
`[physics]` steps (one 1/60 s step per frame), `[water]` wave time
(`frame / 60`), and `director run` (60 Hz fixed tick; there a frame
is a tick). Motion blur is frame-relative (shutter = fraction of one
frame's motion), so it needs no rate.

**`[output]`** (all keys optional; absent = opaque 8-bit PNG frames,
legacy H.264 finish):

```toml
fps = [30000, 1001]

[output]
transparent_background = true   # alpha 0 background, straight alpha PNG
format = "png8"                 # png8 (default) | png16 | exr (see below)
# stable_instance_order = true  # CPU-built instance order: same bytes every run (see below)

[output.video]                  # what `director finish` encodes
codec = "prores"                # h264 (default) | h265 | vp9 | prores
pix_fmt = "yuva444p10le"        # per codec; alpha: vp9 yuva420p, prores yuva444p10le
profile = "4444"                # prores: proxy | lt | standard | hq | 4444 | 4444xq
# crf = 18                      # h264/h265 0-51, vp9 0-63 (vp9 default 31)
# preset = "slow"               # h264/h265 only
# container = "mov"             # default: the output file's extension
audio = "music.wav"             # relative to the scene file; hashed into manifest.json
# audio_bitrate = 192           # kbit/s, 32-512
```

- `transparent_background`: the clear colour is (0, 0, 0, 0) and the
  frame saver converts the GPU's premultiplied result to straight
  alpha in linear light (fully covered pixels are byte-identical to
  the opaque render; compositing a frame over the scene's own sky
  colour reproduces the opaque render within 1/255). The
  `[environment]` preset still lights the scene, its sky colour is
  not painted, the sun disc is geometry and stays visible. Hard
  errors (each measured): `[sky]`; `[post] vignette` /
  `chromatic_aberration` and `[dof]` (they write alpha 1 everywhere);
  `[post] bloom`, `film_grain`, `[volumetrics]`, `[shader-patch]`
  hook `post.color`, emitters with `blend = "additive"` (light with
  no coverage); `[aa] fxaa` (anti-aliases colour, not alpha);
  `[water]` and materials with `transmission` (they refract the
  empty background); `[post] lens_distortion` (effect-stack pass,
  alpha 1); `[aa] sharpening_strength` (sharpens colour, not alpha);
  a `[color-grading]` section `lift` != 0 or `contrast` != 1 (they
  map black to colour). `[post] auto_exposure` works but meters the
  transparent background too. An encode that cannot carry alpha
  (h264, h265, yuv420p …) is a hard error at finish.
- `format` (CLI `--format`, MCP `render_scene format`, both override
  the scene key):
  - `"png8"` (default): `frame_NNNNNN.png`, 8-bit sRGB RGBA, exactly
    the frames the engine always wrote.
  - `"png16"`: `frame_NNNNNN.png`, 16-bit sRGB RGBA. Same pipeline as
    png8 (same tonemapper, same dither); only the render target is
    `Rgba16Float` instead of `Rgba8UnormSrgb`, and the CPU applies the
    exact sRGB curve: `v16 = round(srgb(linear) * 65535)`. So
    `round(v16 / 257)` is the png8 value or one code away (two codes
    on a few alpha-blended or partially transparent pixels; measured
    table in `docs/mechanisms.md`, Output). Use it for grading or
    10-bit video.
  - `"exr"`: `frame_NNNNNN.exr`, half-float RGBA OpenEXR,
    scene-linear: the HDR frame BEFORE tonemapping (the camera's
    tonemapper and dither are switched off), unclamped, so lights and
    bright surfaces read above 1.0. Alpha is premultiplied (the EXR
    convention). Bloom, vignette, chromatic aberration, DOF,
    volumetrics, auto-exposure, lens distortion and the camera
    exposure are in it (they run before tonemapping); `[post]
    film_grain` / `halftone`, `[aa] fxaa` / `smaa` /
    `sharpening_strength` and a `post.color` shader patch run after
    tonemapping and are hard errors with exr. So is
    `[color-grading]`: Bevy grades inside the tonemapping pass, which
    exr switches off. `director finish` refuses EXR frames
    (scene-linear light is not a video signal).
  - With `--passes`: png16 writes the normal pass as 16-bit RGB PNG;
    exr writes `frame_NNNNNN.depth.exr` (one f32 channel `Z`, linear
    view-space depth in metres, background +inf; `--depth-range` is a
    hard error) and `frame_NNNNNN.normal.exr` (f32 R, G, B, the unit
    normal itself). `object_id` stays the RGB8 PNG in every format
    (ids are integers; the PNG holds them exactly).
  - `bit_depth = 8 | 16` is the older spelling (with `format` absent
    or `"png"`); a `bit_depth` that contradicts `format` is a hard
    error.
  - `get_frames`, `return_frames`, contact sheets and probe statistics
    show png16 as `round(v / 257)` and EXR as a preview (clamped to
    [0, 1], sRGB-encoded, no tonemapping). Hashes stay raw-sample
    SHA-256 of the file's own samples (png16: big-endian u16; exr:
    half-float bits).
- `stable_instance_order` (default false): build the per-instance
  draw data on the CPU in a fixed order (Bevy's `NoIndirectDrawing`
  on every 3D camera, reflector cameras included) instead of with GPU
  atomics. On lavapipe the GPU path can order the instances of one
  multi-draw differently from run to run (a few pixels, one code
  value, in a minority of runs; docs/determinism.md §3b). With the key
  every run of the scene gives the same bytes. It changes the scene's
  bytes once (a different, fixed instance order) and is slower on
  scenes with many instances, so it is off unless exact repeat bytes
  matter.
- finish and png16: the encode keeps the depth when the pix_fmt is
  10-bit (h265 `yuv420p10le` …, prores); a pix_fmt that would default
  to 8 bits is a hard error (name it explicitly to accept 8 bits).
- finish options precedence: CLI flag / MCP argument > `[output.video]`
  in the manifest > default; a `codec` override that differs from the
  scene's drops the scene's crf / preset / pix_fmt / profile /
  container (audio carries over). `fps` given to finish that contradicts
  the manifest wins with a one-line warning. A supplied audio file is
  padded with silence when shorter than the video and trimmed when
  longer; it is mutually exclusive with `--audio-bed`, and a file that
  changed since the render (hash) is refused (`--audio` / `--no-audio`
  choose explicitly). The local ffmpeg must have the encoder
  (`ffmpeg -encoders`); a missing one is a clear error.

**Long renders over MCP.** `render_scene` renders at most 600 frames
per call. Fill one `out_dir` with several calls: `frame_range =
[0, 599]`, then `[600, 1199]`, … (frames are a pure function of the
frame index, so the result is byte-identical to one full render,
motion blur included; a `[physics]` scene's shard first simulates
frames 0..start without saving them, so each later call costs the
frames before it). Each call merges its frames
into the directory's `manifest.json` when the existing manifest is the
same render (same engine build, host, scene inputs, length,
resolution, style, seed, fps, output); `render.shards` then lists the
calls, and `verify-manifest` / `get_render_manifest` check the merged
directory. A manifest from a different render is replaced (stderr
note). `resume = true` renders only the requested frames the
directory does not already hold (listed in its manifest and present as
PNG). The response's `directory` field says what is still missing;
`finish_video` on an incomplete directory lists the missing frames.

**Cost by resolution** (measured 2026-11-21, release binary, lavapipe
mesa 25.2.8 on a 4-core Intel Xeon @ 2.30GHz VM; load average 0.6-2.6
during the runs, nothing else rendering; one run each, so treat as
rough). Whole-process wall time for 1 and 5 captured frames (both
include the 10 pre-roll frames and startup); "s / frame" is
(t5 - t1) / 4; peak RSS from wait4 (GNU `time -v`'s number):

| Scene | Size | 1 frame | 5 frames | s / frame | Peak RSS |
| --- | --- | --- | --- | --- | --- |
| orbit | 640x360 | 0.78 s | 0.84 s | 0.02 | 356 MiB |
| orbit | 1920x1080 | 1.20 s | 1.50 s | 0.08 | 478 MiB |
| orbit | 3840x2160 | 2.92 s | 3.98 s | 0.27 | 892 MiB |
| demo-lighthouse-cove | 640x360 | 2.23 s | 2.71 s | 0.12 | 446 MiB |
| demo-lighthouse-cove | 1920x1080 | 4.55 s | 6.07 s | 0.38 | 645 MiB |
| demo-lighthouse-cove | 3840x2160 | 12.19 s | 16.22 s | 1.01 | 1294 MiB |

4K works (`--width 3840 --height 2160`, or `width` / `height` in the
scene). A 600-frame MCP call of the lighthouse scene at 4K is about
10 minutes on this host.

## Trust the hashes

Frame content is a pure function of frame index — the same scene
renders byte-identical frames on every run. Verify it instead of
assuming it:

- `scripts/check-determinism.sh 24` — render the demo twice, compare.
- MCP `check_determinism` — same, for any scene.
- `director render … --hash` prints the raw-pixel SHA-256 per frame;
  MCP renders return the same hashes. If a re-render disagrees, the
  scene (or the driver) changed — say so, don't smooth it over.

One known crack: a rare ±1 LSB lavapipe flicker in a few pixels of one
frame (film shot 1 frame 67 once in 720 frames; acceptance shot 1
frame 12 in 3 of 28 runs). Cause (strong evidence): Bevy's GPU mesh
preprocessing orders the instances of a batch by atomics, which
lavapipe's threads schedule differently run to run; one lavapipe
thread (`LP_NUM_THREADS=1`) does not show it. Details and run counts:
`docs/determinism.md` §3b. Exact-hash checking is brittle against
that; if one frame differs by a pixel, `director diff` tells you how
much (mean abs diff near 0 = flicker, not a real change).

## Environment: when renders fail

- `director doctor` — 4 checks (toolchain, lavapipe ICD, build,
  1-frame render) with the exact fix command per failure.
  `director doctor --fix` runs the fix (setup.sh for toolchain/driver,
  cargo build --release for the build) and re-checks; the exit code is from the
  second run.
- If the VM was reset, lavapipe may be gone: renders fail with `Unable
  to find a GPU!`, but `render`/`mcp` preflight catches it first with
  the install command, and `./scripts/setup.sh` restores everything
  (Rust 1.99.1, mesa-vulkan-drivers 25.2.8, build, pinned-hash smoke
  render). Absolute frame hashes are lavapipe-dependent — compare
  hashes only on the same driver.
- A render that saves no frame within 60 s exits with code 2 and a
  diagnostic instead of hanging (watchdog). The known flaky
  `--pre-roll 0` hang is clamped (`max(pre_roll, 1)`): you always get
  exactly `--frames` saved frames, correctly aligned.
- Never build under `/tmp` (512 MB tmpfs — it fills and the link
  fails). Never invent a repo URL: README's clone line is a
  `<repo-url>` placeholder until the repo exists.

## What not to do

- Don't submit, publish, or edit anything outside the engine on the
  user's behalf — Director's scope is the engine itself.
- Don't "fix" a hash mismatch by re-rendering until it matches; report
  the mismatch with the frame numbers.
- `finish` needs every frame 0..N-1 (N = the scene length recorded in
  `manifest.json`): a `--preview` / `--stride` directory (0, 4, 8, …)
  or a partly rendered one is refused with the missing frame numbers.
  Finish the full render, not the preview.
- `save_scene` never overwrites without `overwrite=true` — that is
  the guard against clobbering a hand-tuned scene. Read it back with
  `describe_scene` after saving.

## Web preview: what fails fast

The browser preview (`./scripts/setup-web.sh`, then serve the repo
root and open `http://localhost:8000/web/`) has no filesystem, so
four scene features fail at parse time with a clear error instead
of rendering:

- File-backed images: a `[entity.material.maps.<slot>] path` or
  `[light.cookie] path` cannot be read in a browser. Use a
  `pattern` source for that map/cookie instead, or render the
  scene natively (`director render`).
- `[[include]]`: inline the fragment into the scene text.
- `.glb` models: remove the model, or render natively. The web
  demo is procedural-only.
- `[audio.clip]` files: remove the `[audio]` table, or render
  natively. Audio is not supported in the browser preview at all.

Two WebGL2 limits are silent by default and worth knowing: a cookie
light renders without its pattern (the light still works, and an
`occludes = true` cookie still cuts its volumetric shaft), and only
the first 204 point/spot lights light the scene — the web preview
warns in the browser console when a pbr scene exceeds that. Both
limits disappear on WebGPU (the console warning still fires there —
it cannot know the backend). The shipped page exposes
`director_start` on `window` for console checks. The native render
is unaffected by any of this.

## Coloured cookies and cookies in fog

- `[light.cookie] color = true` bakes the cookie in RGB (pattern
  source needs `output = "color"`; `channel` alongside `color`
  is a hard error). The projection is coloured on surfaces and,
  on a volumetric light, the shaft is coloured too. Default
  `false`: greyscale, byte-identical to before. PBR only.
- A cookie on a volumetric light now patterns its shaft in the
  fog (no TOML knob — the fork switches it on; see
  `vendor/bevy_pbr/FORK.md`). Examples:
  `scenes/light-cookie-fog.toml`, `scenes/light-cookie-color.toml`,
  `scenes/light-cookie-color-fog.toml`,
  `scenes/light-cookie-point.toml` (each with a `-off` control).
  On WebGL2 the fog cookie is inert (unpatterned shaft), as
  surfaces are today.

## Animating any parameter (`kind = "param"`)

A `param` track drives one knob by its address, in the spirit of
Godot property paths. Keyframes, `easing` and `name` work as for every
other track:

```toml
[[light]]
name = "warm"            # optional; needed to address the light
kind = "point"
position = [-3.0, 3.0, 2.0]
intensity = 30000.0
color = [255, 220, 180]

[[track]]
name = "warm_color"
kind = "param"
target = "light.warm.color"
[[track.keyframes]]
frame = 0
value = [255, 220, 180]  # sRGB 0..=255, blended in linear RGB
easing = "sine_in_out"
[[track.keyframes]]
frame = 35
value = [255, 60, 20]

[[track]]
kind = "param"
target = "dof.focal_distance"   # a focus pull
[[track.keyframes]]
frame = 0
value = 1.58
easing = { cubic_bezier = [0.25, 0.1, 0.25, 1.0] }
[[track.keyframes]]
frame = 35
value = 5.71
```

- **Addresses:**
  - `entity.<name>.scale | visible | color`
  - `entity.<name>.material.roughness | metalness | ior | thickness`
  - `entity.<name>.material.clearcoat | clearcoat_perceptual_roughness |
    anisotropy_strength | anisotropy_rotation | emissive |
    emissive_exposure_weight | reflectance | specular_tint` (WP-B2;
    each needs its static switch: a clearcoat track needs a static
    clear-coat layer, an anisotropy track a static
    `anisotropy_strength > 0`, and `clearcoat` / `anisotropy_strength`
    must stay in (0, 1] on every frame — a track never switches the
    layer on or off, because the layer is a pipeline key). Shapes only,
    except (WP-I1) `entity.<model>.color`, `.material.roughness` and
    `.material.metalness`, which write that factor on every material
    of a glTF model (pbr; not together with a static value of the
    same factor).
  - `light.<name>.intensity | color | position | direction | range |
    radius | inner_angle | outer_angle`. Use `light.<name>#<i>.…` for
    one instance of a `count` row.
  - `camera.fov`
  - `post.*`, `dof.*`, `ao.*`, `motion-blur.*`, `environment.*` and
    `volumetrics.*` keys.

  `director schema --animatable` prints the full list with value types.
  It also lists every knob that is NOT animatable, with the reason.
  The same table is under `x-director.animatable` in `director schema`.
- **Values:** a number, `[x, y, z]`, a colour as `[r, g, b]` sRGB
  0..=255, or `true` / `false`. `scale` also takes one number, which
  means uniform scale.
- **How values move between keys:**
  - colours blend in linear RGB;
  - bools step: a value holds until the next key, and only `linear` or
    `step` easing is allowed;
  - a Vec3 param track may use `interpolation = "catmull_rom"`.
- **Easings:**
  - The named easings are `linear`, `smoothstep` and `step`, plus
    Bevy's curves in snake_case: `quadratic_in`, `cubic_in_out`,
    `sine_out`, `circular_in`, `exponential_in_out`, `elastic_out`,
    `back_in_out`, `bounce_out`, and so on. The schema enum lists them
    all.
  - There are three table forms:
    - `{ cubic_bezier = [x1, y1, x2, y2] }`, with x1 and x2 in [0, 1];
    - `{ steps = N, jump = "start" | "end" | "none" | "both" }`;
    - `{ elastic = omega }`.
- **Hard errors:** each message names what is valid.
  - An unknown or non-animatable address.
  - A second track on the same knob.
  - A param track that fights a legacy track. These are `light.*.intensity`
    with a `scalar` `key_light` track, and `camera.fov` with a `scalar`
    `camera` track.
  - A knob whose feature is off. For example, `post.bloom_*` needs
    `bloom = true`, and `post.vignette_strength` needs a static
    strength > 0. A param track never switches a feature on.
  - A physics body, a particle or a character part.
  - Colour, material, or light position / colour in a non-pbr style.
  - A value outside the static knob's range at ANY rendered frame. This
    includes values that a `back_*` / `elastic_*` easing or a
    Catmull-Rom curve overshoots to between keys.
  - `post.bloom_threshold` crossing 0.
  - A spot whose `inner_angle` exceeds its `outer_angle` on any frame.
- **Examples:** each has a `-off` control.
  - `scenes/param-lights.toml` animates named light colour and
    intensity, entity scale, and visibility.
  - `scenes/param-post-dof.toml` animates a focus pull, bloom,
    vignette and material values.
  - `scenes/param-camera-path.toml` animates a Catmull-Rom camera path
    with mixed easings, a fov zoom, and a moving light.
  - `scenes/param-material-standard.toml` animates clear coat,
    anisotropy rotation, emission, reflectance and specular tint.

## More shapes, generated meshes, and groups

- **Round shapes:** `shape = "cylinder"` (`size = [radius, height]`),
  `"cone"` (`[radius, height]`, or `[bottom, height, top]` for a
  frustum), `"capsule"` (`[radius, length]`), `"torus"`
  (`[major_radius, minor_radius]`). Axis Y, centred. Finer or coarser
  with `[entity.geometry] segments` (around, 3..=256) and `rings`.
- **Generated meshes:** no `size`; everything is in
  `[entity.geometry]`.
  - `shape = "extrude"`: `points = [[x, y], ...]` (a simple polygon),
    `depth`, optional `bevel` / `bevel_segments`. The outline is in XY
    and the depth runs along Z; rotate the entity to lay it down.
  - `shape = "lathe"`: `points = [[radius, y], ...]` revolved about Y,
    optional `segments`, `angle` (degrees). Start and end the profile
    at radius 0 for a closed solid.
  - `shape = "tube"`: `path = [[x, y, z], ...]`, `radius`, optional
    `curve = "polyline"`, `closed = true`, `segments`, `path_segments`.
  - `shape = "mesh"`: `positions`, `indices` (counter-clockwise
    triangles), optional `normals`, `uvs`.
- **Materials work on all of them** (textures, normal maps,
  displacement, toon / flat / wire).
- **Groups:** `parent = "hub"` on a shape entity makes its position,
  rotation, scale and tracks relative to `hub`; animate `hub` to move
  the whole group. The parent must be a single shape entity (name one
  instance, `"post#0"`, of an instanced one).
- **Hard errors to expect:** a key the shape does not take, a
  self-crossing outline, a tube radius bigger than the path's bend,
  an index out of range, `size` on a generated mesh, `outline = true`
  on an open mesh, an unknown / self / looping parent, physics on a
  parent or child, and a child used as a zone entity, trigger target,
  input or character player, IK joint or target, audio source, or
  particle `follow` / `collide_with` target.
- **Examples:** `scenes/geometry-shapes.toml`,
  `scenes/geometry-generators.toml`, `scenes/hierarchy-parent.toml`
  (control: `hierarchy-parent-off.toml`).

## Cameras: projection, lens, roll, several cameras; track noise

- **Nothing changes without `[[camera]]`.** Scenes that place the
  camera only with tracks and cuts render exactly as before.
- **One camera table:** `[[camera]]` with optional
  `projection = "orthographic"` + `ortho_height` (world units seen
  vertically), `near` / `far`, `roll` (degrees about the view axis,
  after the look-at; positive turns the image clockwise), and either
  `fov` (radians) or the lens form `focal_length` (mm) +
  `sensor_height` (mm, default 24). Static `position` / `look_at`, or
  the usual `camera_position` / `camera_look_at` tracks.
- **Animate** with param tracks: `camera.fov`, `camera.focal_length`,
  `camera.roll`, `camera.ortho_height`, and the exposure knobs below.
  `projection`, `near`, `far` and `sensor_height` are fixed.
- **Exposure:** see "Grading, exposure, lens distortion, sharpening".
- **Several cameras:** give every `[[camera]]` a `name`. A
  `[[cut]] camera = "<name>"` switches to it. The first camera is
  active before the first cut. Tracks for a camera use
  `target = "camera.<name>"`, and param addresses use
  `camera.<name>.roll` and so on.
- **Noise on any track:** add `noise_amplitude` (a number, or
  `[x, y, z]` on vector tracks), plus optional `noise_frequency` (Hz,
  default 1), `noise_seed` (default 0) and `noise_octaves` (1..=8,
  default 1). One keyframe plus noise gives a pose or value that
  drifts around a constant. The same seed always gives the same
  frames, including in shards and resumed renders.
- **Hard errors to expect:**
  - `fov` with `focal_length`, or `sensor_height` without
    `focal_length`.
  - `[dof] sensor_height` when a camera uses a lens. The lens's
    sensor is used for DoF.
  - Under orthographic: `[dof]`, `[ao]`, `[ssr]` or decals (toon /
    flat are fine since WP9).
  - Mixing named and unnamed cameras.
  - A cut naming an unknown camera.
  - `target = "camera"` with named cameras.
  - A static `position` and a position track on the same camera.
  - Noise keys without `noise_amplitude`.
- **Examples:**
  - `scenes/camera-ortho.toml` (control: `camera-ortho-off.toml`)
  - `scenes/camera-lens-roll.toml`
  - `scenes/camera-multi.toml`
  - `scenes/track-noise.toml` (control: `track-noise-off.toml`)
- **Feedback tools follow the camera:** `probe_scene` and the passes
  use the active camera per cut, with its projection, lens and roll.
  A probe frame's `camera` object names it.

## Grading, exposure, lens distortion, sharpening

All four are Bevy 0.20.1 components with Bevy's field names and
units. Without their keys nothing is inserted and a scene renders
byte-identically to before.

- **Colour grading:** a `[color-grading]` table is Bevy's
  `ColorGrading`. Global keys: `exposure` (stops), `temperature` and
  `tint` (CIE xy white-point shifts: + warmer, + magenta), `hue`
  (radians, normalised mod 2 pi), `post_saturation` (after the
  tonemapper; 0 = grey), `midtones_range = [low, high]` (default
  [0.2, 0.7]). Sub-tables `[color-grading.shadows]`, `.midtones`,
  `.highlights` take `saturation`, `contrast`, `gamma`, `gain`
  (defaults 1) and `lift` (default 0). Every tonemapper grades;
  `tonemapping = "none"` with the table is a hard error (Bevy skips
  the pass that grades). The table implies the HDR path, so pbr,
  toon, flat and wire are graded alike. Example:
  `scenes/color-grading.toml`.
- **Camera exposure:** on a `[[camera]]`, either `ev100` (Bevy
  `Exposure`, default 9.7; higher = darker) or the physical form
  `aperture_f_stops`, `shutter_speed_s`, `sensitivity_iso` (Bevy
  `PhysicalCameraParameters`, defaults f/1, 1/125 s, ISO 100; ev100 =
  log2(N^2 x 100 / (t x S))). Both forms on one camera is a hard
  error. With `[dof]`, a physical camera's aperture is the DoF
  aperture, so `[dof] aperture_f_stops` is then a hard error. The
  shutter does not drive `[motion-blur]`. Exposure scales light, not
  the sky colour. Toon and flat only see it through their scene light
  loop, which it switches on; `wire` refuses it. Example:
  `scenes/camera-exposure.toml`.
- **Lens distortion:** `[post] lens_distortion_intensity` (> 0 barrel,
  < 0 pincushion; the switch) plus `lens_distortion_scale` (zoom to
  crop the stretched edges, default 1), `lens_distortion_multiplier`
  ([x, y], default [1, 1]), `lens_distortion_center` (UV, default
  [0.5, 0.5]), `lens_distortion_edge_curvature` (default 0). Runs
  before tonemapping (in exr frames too). Example:
  `scenes/post-lens-distortion.toml`.
- **Sharpening:** `[aa] sharpening_strength` in (0, 1] (Bevy's
  contrast adaptive sharpening, after FXAA) and `sharpening_denoise`.
  Example: `scenes/aa-sharpening.toml`.
- **Animate:** `color-grading.<key>` and
  `color-grading.<section>.<key>`, `camera.ev100`,
  `camera.aperture_f_stops`, `camera.shutter_speed_s`,
  `camera.sensitivity_iso`, `post.lens_distortion_intensity` /
  `_scale` / `_edge_curvature`, `aa.sharpening_strength`. Grading,
  lens and sharpening tracks need their static table or switch key;
  a camera exposure track needs no static key (without `[[camera]]`
  it adds an implicit default camera, like `camera.roll`). Example:
  `scenes/param-grading.toml`.
- **Hard errors to expect:**
  - A grading track that turns the hue, the white balance or the
    sections on or off mid-shot (each is a separate Bevy pipeline).
    Start at a value just off the default (hue 0.01) instead.
  - `aa.sharpening_strength` reaching 0 on any frame.
  - A white point that is not a colour (temperature / tint too far).
  - `[color-grading]` with exr; `[aa] sharpening_strength` with exr.
  - Any sub-knob without its switch.

Split toning: `[color-grading.channels]` takes RGB `lift` (shadows,
[-0.5, 0.5]), `gamma` (midtones, [0.1, 10]) and `gain` (highlights,
[0, 4]) applied per channel after the tonemapper, e.g. `lift = [0.0,
0.015, 0.06]` + `gain = [1.08, 1.0, 0.86]` for cool shadows and warm
highlights, or a grey `lift = [0.03, 0.03, 0.03]` to raise crushed
blacks. Needs the `[color-grading]` table; identity values are refused
(docs/mechanisms.md, "Per-channel lift / gamma / gain").
## Lighting in toon and flat (light loop)

- **Default:** toon and flat shade from one key-light direction (first
  directional light, else the first point light seen from the origin).
  Light colour and intensity do not count there.
- **Light loop:** the scene's lights are shaded like pbr: every point,
  spot and directional light, each with its own shadow and cookie.
  Toon puts the summed light into its three cel bands, and the bands
  take the light's colour. Flat adds it to its ambient floor on the
  facets. It switches on by itself when the scene has a
  `kind = "spot"` light, a `[light.cookie]`, a per-light key (`color`,
  `range`, `radius`, `count` + placement, variations,
  `shadow_priority`) or a param track on a light's colour / position /
  direction / range / radius / cone. To use it with plain lights, set
  `[style-params] lights = "scene"`. `lights = "key"` together with one
  of those features is a hard error.
- **Intensities mean what they mean in pbr.** Light the scene in pbr
  until it reads well, then switch the style. A toon surface is in the
  lit band where the light pbr would put on a white surface reaches
  `toon_mid_boundary` (0.6, linear, before tonemapping).
- **Orthographic cameras** work in toon and flat.
- **Wire** accepts spot lights and cookies, but its faces are unlit,
  as with point lights. Per-light keys and light-property tracks are
  still hard errors on wire.
- **Examples:** `scenes/style-toon-spot.toml`,
  `scenes/style-flat-spot.toml` (twin: `style-spot-pbr.toml`),
  `scenes/style-toon-cookie.toml` (twin `-pbr`, control `-off`),
  `scenes/style-toon-many-lights.toml` (twin `-pbr`),
  `scenes/style-toon-ortho.toml` (twin: `camera-ortho.toml`). Full
  reference: "Style parity" at the end of `docs/mechanisms.md`.

## Lights and sky: rect lights, soft and contact shadows, skybox, atmosphere

All of these are off by default; Bevy does the rendering. Full
reference: "Lights and sky" at the end of `docs/mechanisms.md`.

- **Rect (area) light:** `[[light]] kind = "rect"` with `position`,
  `direction` (the way the lit face points), `width` / `height`
  (metres, default 1.0) and `intensity` (lumens); `color` and `range`
  as on point lights. pbr only. No shadows: Bevy has no rect-light
  shadow maps, so `shadows`, `volumetric`, cookies and the soft or
  contact keys are hard errors on it. Example:
  `scenes/rect-light.toml` (control `-off`).
- **Soft shadows (PCSS):** `soft_shadows = true` on a point or spot
  light with `radius > 0` (the radius sizes the penumbra), or
  `soft_shadow_size = <size>` on a directional light with
  `shadows = true`. The spot and point penumbra widens with distance
  from the caster; the directional one is weak at scene scale (see the
  reference). Works in pbr and flat, and in toon only when toon uses
  its key light (one directional light, nothing that turns on the
  light loop). Under the toon light loop it is a hard error, because
  the cel bands erase the penumbra. Example:
  `scenes/soft-shadows.toml` (control `-off`, toon
  `soft-shadows-toon.toml`, point light `soft-shadows-point.toml`).
  Point and spot soft shadows are always refused in toon, because the
  `radius` they need turns the light loop on.
- **`[shadows]`:** `filter = "gaussian"` (Bevy's default) or
  `"hardware_2x2"` (harder edges); `"temporal"` is refused (it needs
  TAA). `contact = true` with `contact_steps` (1..=128, default 16),
  `contact_thickness` (default 0.1 m) and `contact_length` (default
  0.3 m) adds Bevy's screen-space contact shadows, short shadows where
  objects meet surfaces, for every light with `contact_shadows = true`.
  Each side needs the other. pbr only. They look dithered, because
  Bevy's jitter is meant for TAA. Example:
  `scenes/contact-shadows.toml` and `scenes/shadow-filter.toml`.
- **`[skybox]`:** `path` (relative to the scene) to a 2:1 equirect
  image (`layout = "equirect"`, the default; its centre looks down
  -Z) or six stacked faces (`layout = "stack"`, +X -X +Y -Y +Z -Z).
  The other keys are `brightness` (cd/m², default 1000), `rotation`
  (Euler degrees) and `color_space`. `environment_light = true` (pbr)
  also lights and reflects the scene with the same image. It works in
  pbr, toon and flat. Example: `scenes/skybox.toml` (control `-off`;
  toon `skybox-toon.toml`).
- **`[atmosphere]`:** Bevy's physical sky, lit by the scene's
  directional lights (at least one is required). Optional keys:
  `ground_albedo`, `density`, `rendering = "lut" | "raymarched"`,
  `sky_samples`, and the planet radii. `sun_disk_angle` (degrees) and
  `sun_disk_intensity` on the directional light shape the visible sun.
  Animate the sun with `light.<name>.direction`.
  `environment_light = true` (pbr) lights the scene from the sky. It
  must stay static, because Bevy's sky lighting lags one frame:
  directional-light tracks, `ground_albedo` tracks, camera-position
  tracks and cuts are hard errors next to it. Look-at, fov, exposure,
  entity and point-light tracks are fine. The space behind the
  atmosphere is black. Example:
  `scenes/atmosphere.toml` (control `-off`; static environment light
  in `atmosphere-env.toml`).
- **Exposure:** unlike the plain clear colour, a skybox and an
  atmosphere sky follow the camera exposure (`ev100` or the physical
  form), as do rect lights and both environment lights. Grading, lens
  distortion and `format = "exr"` work over them.
- **One sky per scene:** `[environment]` + `[skybox]` / `[atmosphere]`,
  `[sky]` + either, or `[skybox]` + `[atmosphere]` is a hard error.
  Transparent output refuses `[skybox]` and `[atmosphere]`.
- **Tracks:** `light.<name>.width` / `height` / `soft_shadow_size` /
  `sun_disk_angle` / `sun_disk_intensity`,
  `shadows.contact_thickness` / `contact_length`,
  `skybox.brightness` / `rotation` / `environment_intensity`,
  `atmosphere.ground_albedo`.

## Planar reflection: `[entity.reflector]`

Off by default. Full reference: "Planar reflection" at the end of
`docs/mechanisms.md`.

- **Use:** add `[entity.reflector]` to a `shape = "plane"` or `"disc"`
  entity (`count = 1`). A mirrored camera renders the scene below the
  plane each frame, and the surface's own shading gets that image
  mixed on top. pbr only, perspective cameras only, at most 4 per
  scene, and not together with `[reflections] ssr = true`.
- **Knobs:** `strength` (0..=1, default 1), `blur` (0..=0.1 of the
  frame height, default 0), `tint` (sRGB, default white), `fresnel`
  (0..=1, default 0; 1 = no reflection head-on), `distortion` (0..=1,
  needs a normal map), `resolution_scale` (0.125..=1, default 0.5),
  `exclude = ["name", ...]` (shape entities hidden from this
  reflection only), `blur_stretch` (1..=16, default 1: the blur
  kernel's length along the surface normal's screen direction over its
  width, so highlights smear into streaks), `blur_from_roughness`
  (blur x the surface's roughness, roughness maps included),
  `volumetrics = true` (the `[volumetrics]` fog and shafts appear in the
  reflection). The three are not animatable; `blur_stretch` /
  `blur_from_roughness` need `blur > 0`.
- **Tracks:** `entity.<name>.reflector.strength` / `blur` / `tint` /
  `fresnel` / `distortion`.
- **Refused:** toon / flat, non-flat shapes, `transmission`,
  displacement, `distortion` without a normal map, orthographic
  cameras, SSR.
- **Example:** `scenes/reflector.toml` (control `-off`),
  `scenes/reflector-blur.toml`, `scenes/reflector-streaks.toml`,
  `scenes/reflector-roughness-blur.toml`, `scenes/reflector-fog.toml`.
- **Light:** the reflection gets the main camera's environment light
  and the same `[[probe]]` light probes as the direct view
  (`scenes/probe-reflector.toml`).

## Transparency: alpha modes and order-independent transparency

Off by default. Full reference: "Transparency: alpha modes,
order-independent transparency and transmission settings" at the end
of `docs/mechanisms.md`.

- **See-through surfaces:** `[entity.material] alpha_mode` (`blend`,
  `premultiplied`, `add`, `multiply`, `mask`, `alpha_to_coverage`,
  `opaque`) plus `alpha` (0..=1). `mask` cuts at `alpha_cutoff`
  (default 0.5). A non-opaque mode also uses the base_color map's own
  alpha (cut-out cards). `depth_bias` nudges the sort and the depth
  test. pbr only; none of these animate.
- **Overlapping transparent things look wrong?** Bevy sorts whole
  meshes by their centres, so crossing panes, a ball inside a glass
  box or particles cut by a pane blend in the wrong order. Add
  `[transparency] order_independent = true`: fragments are sorted per
  pixel. It turns MSAA off; `oit_layers` (default 8),
  `oit_fragments_per_pixel` (default 4, the buffer size: raise it for
  many stacked layers) and `oit_alpha_threshold` tune it.
- **Glass behind glass:** `[transparency] transmission_steps = 2` (and
  `transmission_quality`) for materials with `transmission > 0`.
- **Refused:** OIT on toon / flat / wire, with `[aa] msaa = 4`, with
  `alpha_mode = "multiply"`, with soft particles, or with nothing
  transparent; `alpha_to_coverage` with MSAA off; `alpha` with an
  opaque mode; `alpha_cutoff` without `mask`; a non-opaque reflector;
  `add` / `premultiplied` / `multiply` with a transparent background;
  transmission settings without a transmissive material.
- **Examples:** `scenes/oit-panes.toml`, `scenes/oit-sphere-box.toml`,
  `scenes/oit-particles-glass.toml` (each with a `-off` control),
  `scenes/alpha-modes.toml`, `scenes/transmission-steps.toml`.

## Light probes: reflection probes and irradiance volumes (`[[probe]]`)

Bevy's light probes, off by default, pbr only (toon, flat and wire are
a hard error: their shaders never read probes). Full reference:
"Light probes" at the end of `docs/mechanisms.md`.

- **Reflection probe:** `kind = "reflection"`, `position`, `size`
  (box full extents). Fragments inside the box take their reflections
  (and diffuse, unless an irradiance volume covers them) from the
  probe cubemap (an image file, read like `[skybox]`, or a bake),
  projected onto the box (`parallax = "box"`, the default;
  `parallax_size` sets a different projection box). Example
  from a file: `scenes/probe-reflection-file.toml` (control `-off`).
- **Irradiance volume:** `kind = "irradiance"` with `resolution =
  [x, y, z]`: a grid of ambient cubes for diffuse light only. Example
  from a file: `scenes/probe-volume-file.toml`; the image layout is
  documented exactly in the reference.
- **Bake:** `source = "bake"` renders the content from the scene at
  `bake_frame` (default 0) before the frames: `bake_size` (capture
  face edge), `bounces` (1..=4). Results are cached under
  `cache/bake/` (or `$DIRECTOR_CACHE_DIR/bake`), keyed by a hash of
  every input and the engine binary, and recorded in the manifest
  (`inputs.bake`). `director bake <scene>` (MCP `bake_scene`) bakes
  without rendering. In the capture, `[entity.reflector]` surfaces
  render as their base material (no mirror image). Objects that move after `bake_frame` keep the
  baked light. Refused next to `[physics]`, `[gameplay]`, `[hud]`,
  `[input]`, `[character]`, `[[behaviour]]`. Examples:
  `scenes/room-bounce-volume.toml` (sunlight bouncing in a closed
  room; prefer volumes for diffuse bounce), `scenes/room-bounce-probe.toml`,
  `scenes/room-chrome.toml` (a chrome sphere reflecting the room);
  control `room-bounce-off.toml` / `room-chrome-off.toml`.
- **Trap:** while any irradiance volume is in view, Bevy gives no
  diffuse light from environment maps (`[skybox]` / `[atmosphere]`
  `environment_light`, `[gi]`) or reflection probes to ANY fragment of
  that view, also far outside the volume (measured: a sphere outside
  kept 19 % of its brightness). `describe_scene` / `validate_scene`
  return a `warnings` entry and `director render` prints one. Cover
  everything in view with volumes, or do not mix them.
- **`[reflections.probe]`** (older, sky-colour cubemap only) still
  works and composes with `[[probe]]` (`scenes/probe-with-legacy.toml`);
  use `[[probe]]` for new scenes.
- **Limits:** at most 8 of each kind per scene (Bevy uses the 8
  nearest per view and drops the rest silently, so more is an error).
  `intensity` is animatable: `probe.<name>.intensity`.

## Particles: follow transforms

- **Follow rotation / scale:** in `[entity.emitter]`, next to `follow
  = "<entity>"`, `follow_rotation = true` turns the emission offset,
  shape and `direction` with the followed entity's world rotation;
  `follow_scale = true` scales offset and shape with its world scale.
  Both default to false (position only).
- **Trail or attached:** `follow_space = "world"` (default) leaves
  emitted particles where they were thrown (a trail);
  `follow_space = "local"` keeps them in the followed entity's frame
  so they move with it. `local` cannot combine with collisions or
  sub-emitters.
- **Children:** the followed entity may be a child (`parent = ...`);
  its world transform is composed from the parent chain and its
  tracks, so shards and full renders agree.
- **Example:** `scenes/particles-follow-rotation.toml` (control:
  `particles-follow-rotation-off.toml`).

## Particles: soft edges

- **Soft particles:** `soft_distance = 0.5` in `[entity.emitter]`
  fades each particle's alpha over the last 0.5 m before it meets
  opaque geometry behind it, so large billboards blend into the ground
  instead of showing a hard cut line. Needs `blend = "alpha"` or
  `"additive"` (opaque is a hard error). Default 0 = off; the depth
  prepass it reads is only switched on when an emitter uses it.
- **Example:** `scenes/particles-soft.toml` (control:
  `particles-soft-off.toml`).

## Particles: textures and flipbooks

- **Particle image:** `texture = "<path>"` in `[entity.emitter]` uses
  an image file (relative to the scene file) instead of `sprite`.
- **Sprite sheet:** `flipbook = [columns, rows]` steps each billboard
  through the sheet's cells (left to right, top to bottom).
  `flipbook_mode = "loop"` (default) or `"once"` with `flipbook_fps`
  (cells per second; the scene `fps` converts it), or `"lifetime"`
  (the whole sheet once over each particle's life, no fps). The image
  size must divide into whole-pixel cells; `flipbook` without
  `texture` is a hard error.
- **Example:** `scenes/particles-flipbook.toml` (control:
  `particles-flipbook-off.toml`).
