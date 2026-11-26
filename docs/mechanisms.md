# Mechanisms — the machine-readable companion to `mechanisms.toml`

1. How to read the registry
2. The agent loop (registry first)
3. How to compose a style
4. Worked examples
5. Trust the hashes
6. What the registry does not cover (known limits)
7. Scene grammar — the complete reference
8. Ambient occlusion (`[ao]`, loop 9)
9. Volumetric fog / light shafts (`[volumetrics]`, loop 9)
10. Materials and procedural textures (loop 9, Engineer C)
11. Loop 9 post cheap wins (vignette, chromatic aberration, film grain, auto-exposure)
12. Procedural sky (`[sky]`, loop 10)
13. CPU particle system (`kind = "particles"`, loop 10)
14. Heightmap terrain (`kind = "heightmap"`, loop 10)
15. Trust mechanisms (loop 11, Team T)
16. Web build (WASM, loop 11)
17. Fixed-timestep game loop, deterministic input, behaviours, level loading (loop 12, Team 1)
18. Physics — collision + rigid-body dynamics (loop 12, Team 2)
19. Animation: skeletal playback, blending, IK (loop 12, team 3)
20. Audio (`[audio]`, loop 12, Team 4)
21. Gameplay logic, HUD, and game state (loop 12, Team 5)

Director's user is an AI agent, not a human. This document is the
reader's guide to the engine's mechanism registry
(`mechanisms.toml` at the repo root): what each mechanism is, how to
read the registry, and how to compose mechanisms into a style without
asking a human anything. The registry is the authority; this document
explains it. If the two ever disagree, the registry wins — and
`scripts/check-mechanisms.py` fails until they agree again.

Start with the registry, not with this document: every mechanism
below is one `[[mechanisms]]` entry there, with the same name.

## 1. How to read the registry

`mechanisms.toml` is plain TOML (parse it with any TOML parser —
Python's `tomllib`, Rust's `toml` crate, whatever you have). One
entry per mechanism:

```toml
[[mechanisms]]
name = "style.toon"          # dotted id; stable across releases
kind = "style"               # style | style-params | light | fog |
                             # environment | timeline | kit | gltf |
                             # determinism | mcp-tool | scene | reserved |
                             # material | decal | culling | water |
                             # trust | web | animation
                             # (scene = the scene-file grammar, §7)
status = "stable"            # stable = implemented and pinned;
                             # reserved = a slot, not a claim (skip it)
summary = "One sentence: what this mechanism does."
inputs = ["scene style = \"toon\""]   # what you write to use it
styles = ["toon"]            # which styles it applies to
scenes = ["orbit"]           # scenes that exercise it
example_scene = "scenes/orbit.toml"
example_style = "toon"       # the style the example renders in
example_frames = 1           # frames rendered for the pin
example_frame = 0            # which frame the pin is for
example_hash = "4c1a…"        # frame-N raw-pixel SHA-256 (see §5)
parameters = [ … ]           # knobs: name, toml_key, type, range, default, effect
effects = ["…"]              # what changes in the picture
mcp_tools = ["render_scene"] # MCP tools that exercise it
verify = "pinned-hash"       # pinned-hash | render-twice | renders |
                             # tool-exists | skip
```

Rules for reading it:

- **A mechanism with `status = "reserved"` does not exist yet.**
  It is a named slot for future work (loop-7 slots for engineers A
  and B, and named candidates such as MCP image bytes). Do not use it,
  do not render it, do not promise it. `check-mechanisms.py` skips
  reserved entries.
- **`example_hash` is a raw-pixel SHA-256**, the same value
  `director render … --hash` prints for that frame: SHA-256 over the
  frame's raw RGBA pixels, not over the PNG file. A PNG-file hash is a
  different number for the same picture. Always compare hash values,
  never whole log lines (log lines embed per-run out-dir paths).
- **`example_style` may differ from the scene file's own `style`.**
  A scene file wins over `--style` — that is a trap, not a bug: to
  render `scenes/orbit.toml` (which says `style = "pbr"`) in toon,
  copy the file and change the `style` line in the copy; never trust a
  `--style toon` render of a `pbr` scene file. The check script does
  the temp-copy swap for you; do the same in your own workflow, and
  always check the rendered hash against the expected style before
  trusting it.
- **`parameters[].toml_key` is the exact TOML path** of the knob, e.g.
  `style-params.toon_spec_threshold`. `min` / `max` / `default` are
  the valid range and the value you get when the knob is absent.
  A knob absent from the scene is always its default — never an
  error, never a surprise.
- **`verify` tells you how the check script proves the entry.**
  `pinned-hash` re-renders the example and compares one frame's hash;
  `render-twice` renders twice and demands identical hashes;
  `renders` only demands a clean render; `tool-exists` demands the
  tool be present in `tools/list`.

## 2. The agent loop (registry first)

You need nothing but the registry, this document, and MCP. In order:

1. **`list_mechanisms`** — the whole catalog. Filter by `kind`
   (`"style"`, `"light"`, …) or `status` (`"stable"` to exclude
   reserved slots). This is the complete list of things the engine
   can do; if it is not in the registry, the engine cannot do it.
2. **`describe_mechanism` with a `name`** — the full entry for one
   mechanism: parameters, effects, example scene, pinned hash. An
   unknown name is a `-32602` error listing the known names.
3. **Write a scene** (TOML) using only mechanisms you looked up.
   The full file format — every section, field, type, default, range,
   and worked example — is §7 below. `save_scene` validates it with
   the CLI's own loader before writing; a bad scene is a `-32602`
   error with the CLI's message.
2. **Validate** (`validate_scene`) — parse-only, never renders.
3. **Preview** (`render_scene`, few frames) and compare against the
   pinned hash of the closest example. A hash that matches a pinned
   example means your scene is exactly the example; a hash that
   differs means your scene differs — find the difference, do not
   re-render until it matches.
4. **Determinism** (`check_determinism`) — render twice, compare
   every frame hash. A style is not done until this passes.
5. **Finish** (`finish_video`) — mux the PNGs into a verified MP4.

The same loop works from the CLI (`director render`, `director
diff`, `director finish`, `scripts/check-determinism.sh`). CLI and
MCP share one renderer and one scene loader, so hashes agree
bit-for-bit between them.

## 3. How to compose a style

A style is a stack, bottom to top. Each layer is one or more
mechanisms; each layer is optional except the base.

```
base style            style.pbr | style.toon | style.flat | style.wire
  + scalar knobs      style-params.toon | style-params.flat   [style-params]
  + place             environment.preset                      [environment]
  + lights            light.point | light.directional         [[light]]
  + shadows           light.shadows (directional only)
  + fog               fog.distance | fog.inscattering
  + motion            timeline.tracks | timeline.cuts         [[track]] [[cut]]
  + models / kit      gltf.* | kit.procedural | kit.instancing
```

### 3.1 Base style (required)

`style = "pbr" | "toon" | "flat" | "wire"` in the scene file. The
four looks:

- **pbr** — Bevy `StandardMaterial`, dark slate background
  `(24, 24, 32)`. The reference: every other style is judged against
  it, and the orbit PBR frame-0 raw hash is the engine's oldest pin.
- **toon** — 3-band cel + hard specular band + fresnel rim +
  inverted-hull outline shell (cube/sphere only), warm paper
  background `(250, 244, 230)`. Bands are derived per entity from its
  color (mid = 0.8×, shadow = 0.5× in sRGB).
- **flat** — derivative-based faceted normals (one flat color per
  triangle), Lambert diffuse + ambient floor, no outlines on any
  shape, pale cool-grey background `(222, 230, 238)`.
- **wire** — dark unlit faces + bright triangle edges, near-black
  background `(10, 12, 18)`. The TOML color becomes the line color.

### 3.2 Scalar knobs (`[style-params]`, optional)

The `[style-params]` table exposes the scalar knobs of the toon and
flat shaders. It is optional: a scene without it renders exactly as
before — every knob absent is its default, and the defaults ARE the
old hard-coded values, so all existing pins hold bit-for-bit. A scene
with the table set to its defaults renders byte-identical to the same
scene without the table (this is pinned: `style-params.toon` and
`style-params.flat` in the registry, proved by
`scenes/spec-toon-defaults.toml` and `scenes/spec-flat-defaults.toml`).

```toml
[style-params]
toon_shadow_boundary = 0.05
toon_mid_boundary = 0.6
toon_spec_threshold = 0.92
toon_rim_strength = 0.5
toon_rim_power = 3.0
toon_emissive_strength = 0.0
flat_ambient_floor = 0.35
flat_diffuse_scale = 1.0
```

Knob reference (all ranges are hard errors — a bad value exits 1
naming the knob and the rule; an unknown key in `[style-params]`
exits 1 naming the key):

| Knob | Default | Range | Effect |
| --- | --- | --- | --- |
| `toon_shadow_boundary` | 0.05 | [0, 1], must be < `toon_mid_boundary` | NdotL below this → shadow band |
| `toon_mid_boundary` | 0.6 | [0, 1], must be > `toon_shadow_boundary` | NdotL below this → mid band, else lit |
| `toon_spec_threshold` | 0.92 | [0, 1] | NdotH above this → hard specular band; higher = smaller glint |
| `toon_rim_strength` | 0.5 | [0, 1] | Fresnel rim strength on every toon material in the scene (cube, ground disc, entities, glTF meshes) |
| `toon_rim_power` | 3.0 | (0, 64] | Fresnel falloff of the rim |
| `toon_emissive_strength` | 0.0 | [0, 1] | 0 = cel-shaded; 1 = unlit base color, no bands/specular/rim |
| `flat_ambient_floor` | 0.35 | [0, 1] | Darkest a face ever gets (back faces stay readable, never black) |
| `flat_diffuse_scale` | 1.0 | [0, 2] | Multiplier on the Lambert term |

Two exceptions, both deliberate:

- **The sun disc keeps `emissive = 1.0`** whatever
  `toon_emissive_strength` says: the disc must glow like PBR's unlit
  disc. Set the knob to 1.0 and your entities glow; the sun was
  already glowing.
- **The knobs are inert in `pbr` and `wire`.** A `[style-params]`
  table in a PBR scene parses and validates, and changes nothing.
  It is not an error — but it is also not a style.

One hard-coded value is NOT a knob: the demo ground's rim (0.15 in
`ToonStyle::ground_material`) belongs to the no-TOML demo path only —
the scene path builds every entity, ground discs included, from
`material_for_color` at rim 0.5, so the knob's default (0.5) is the
value in every scene file. An earlier draft had a second
`toon_ground_rim_strength` knob; the probe renders proved it could
never fire in a scene file, so it was removed.

The knobs apply to glTF re-materialed meshes too
(`gltf.rematerialize`): a toon BoomBox obeys the same
`toon_spec_threshold` as a toon cube. They do not apply to the demo
scene (`director render --style toon` with no scene file) — the demo
has no TOML, so there is nowhere to put the table; it always renders
at the defaults.

### 3.3 Place (`[environment]`, optional)

One line changes the place in every style: sky (clear color), sun
position/intensity/color, fog, ambient light, and a visible sun disc.

```toml
[environment]
preset = "day" | "sunset" | "night" | "foggy"
```

| Preset | Sky | Sun | Fog density | Ambient |
| --- | --- | --- | --- | --- |
| `day` | (135, 206, 235) | high, behind | 0 | 80 |
| `sunset` | (255, 150, 80) | low, warm | 0.008 | 90 |
| `night` | (12, 16, 38) | dim, cool | 0.008 | 14 |
| `foggy` | (198, 205, 210) | soft, high | 0.06 | 140 |

With no `[environment]` the style pack's own clear color and lights
apply. With a preset, toon/flat also sample the scene ambient light
(`environment.ambient`, gated per material — the gate is 1.0 exactly
when a preset is present, 0.0 otherwise, so no-preset renders are
bit-identical).

- **Fog density override** (`fog.density-override`, loop 8):
  `[environment] fog_density = 0.02` replaces ONLY the preset's fog
  density — sky, sun and ambient stay the preset's. Finite and
  `>= 0` (hard error naming the rule); `0.0` switches the fog off
  entirely (no `DistanceFog` component is inserted). Omitted = the
  preset density. See §3.5.

- **Preset sun** (loop 8 — the rule, for every light combination;
  proved by `scenes/sun-*.toml`, one scene per cell). The preset's sun IS the key light, but it
  only ever touches the FIRST light, and only when that light is a
  point light:

  | Scene lights | What the preset does |
  | --- | --- |
  | No lights | Synthesises a point sun at the preset sun position, intensity `1200 × sun_intensity_scale`, in the preset sun color. (`sun-none` hash-equals `sun-none-authored`, a point light written out at exactly those values.) |
  | First light is a point light | MOVES it to the preset sun position and multiplies its intensity by `sun_intensity_scale`. The authored position is discarded, not blended. (`sun-point` hash-equals `sun-point-at-sun`, the same light already at the sun position — the move is a no-op there.) |
  | First light is directional | Leaves it alone: no position to override, illuminance kept as authored. |
  | Directional first + point second | Directional untouched; the point keeps its authored position and intensity — only the first light is ever moved. |
  | Point first + directional second | The point is moved to the sun position; the directional keeps its authored travel direction and illuminance. |
  | No preset, any lights | Lights stay exactly as authored; no disc, no sky/ambient change. |
  | No preset, no lights | No lights at all: the scene renders dimly under Bevy's default ambient, not black. |

  Two things apply in every preset case: the sun DISC always spawns
  at the preset sun position (even when the first light is
  directional, so disc angle and key-light direction can disagree —
  the disc shows the preset sun, the light is the author's), and the
  FIRST light — whichever kind — takes the preset's sun color at
  spawn time; later lights stay white. The toon/flat key direction
  resolves on the POST-override light list (first directional, else
  first point, else fixed `(4, 8, 4)`), so with a preset + point
  light the key direction points toward the sun position. The
  move-the-first-point-light rule is surprising on first reading
  (an authored light silently changes position), but it is
  deterministic, in one place (`convert`, "Environment sun
  override"), and the repo's fog scenes already author their point
  light AT the sun position so the move is a no-op — so loop 8
  documents it rather than changing it. Changing it would silently
  re-light every shipped preset scene.

### 3.4 Lights (`[[light]]`, optional)

```toml
[[light]]
kind = "point"        # point | directional | spot (spot: see "Spot lights and light cookies"; toon / flat: "Style parity")
position = [4.0, 8.0, 4.0]   # point only
direction = [0.2, -0.25, 0.94]  # directional only: travel direction
intensity = 600.0     # point: candela-ish; directional: lux
shadows = true        # directional only, default false
```

- **Key direction.** Toon/flat shading follows the scene's key
  light, resolved once: first directional light wins (shading points
  toward it, opposite its travel direction); else first point light
  (direction from the scene origin toward its position); else the
  fixed `(4, 8, 4)` direction. A point light at the origin resolves
  to nothing and the fixed direction stands.
- **Cross-field mistakes are hard errors**, not silent ignores: a
  `direction` on a point light, a `position` on a directional light,
  and `shadows` on a point light (either value — point lights always
  cast shadows here) all exit 1 naming the field and the rule.
- **Shadows** are opt-in on directional lights only
  (`light.shadows`): Bevy cascaded shadow maps (2048, 4 cascades,
  all Bevy defaults). Toon/flat attenuate their diffuse term — and
  the fog inscattering — from Bevy's own shadow fetch, so a shadow
  darkens in all three styles at once. The toon outline shell (6%
  larger) legitimately casts a ~6 px wider shadow at the far tip;
  that is the visible silhouette's shadow, not a bug.

### 3.5 Fog (`[environment]` + `DistanceFog`)

Fog comes from the environment preset's density (exponential
falloff, same as PBR — toon and flat sample the same `DistanceFog`
uniform). Two mechanisms:

- **Distance fog** (`fog.distance`): distant ground fades into the
  sky color. `foggy` (0.06) is the heaviest preset.
- **Density override** (`fog.density-override`, loop 8):
  `[environment] fog_density` replaces the preset density only —
  same scene, same preset, thinner or thicker fog. `0.0` is off.
  `scenes/fog-density-override.toml` is `meadow.toml` with the
  density cut 0.06 → 0.02;
  `scenes/fog-density-zero.toml` is the same scene with the fog off.
  Deterministic across runs (render-twice in the registry).
- **Inscattering** (`fog.inscattering`): `[environment]
  fog_directional_light_color = [r, g, b]` arms Bevy's
  directional-light inscattering term in the fog — the fog glows
  where the view direction aligns with a directional light. It needs
  a directional light in the scene to do anything visible; setting
  the color alone changes no hash (the term is armed but scatters
  zero). Toon/flat replicate the term verbatim, including its shadow
  attenuation.

### 3.6 Motion (`[[track]]`, `[[cut]]`)

```toml
[[track]]
kind = "translation" | "rotation_euler" | "scalar" |
       "camera_position" | "camera_look_at"
target = "cube"          # entity name; "camera" for camera tracks;
                         # "key_light" (or "camera" for fov) for scalar
[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]  # [x, y, z] for Vec3 kinds, a number for scalar
easing = "smoothstep"    # linear | smoothstep (default linear),
                         # per-segment, on the starting keyframe
[[cut]]
frame = 24
camera = "cam_b"         # name of a camera_position track
```

Camera tracks pair by NAME, not by `target`: with more than one
`camera_look_at` track in the timeline, the one that aims a camera
must be named exactly `"<position-track-name>_target"`
(`cam_a` + `cam_a_target`), and BOTH tracks take
`target = "camera"` — the loader hard-errors on any other target
for a camera track, so `target = "cam_a"` (the reading "pair by
name" invites) is rejected, not silently repaired. A lone
`camera_look_at` track (the only one in the timeline) aims the
active camera under any name — including an omitted `name`: the
loader auto-names an unnamed track `"<target>_<kind>"`, so an
unnamed pair becomes `camera_camera_position` +
`camera_camera_look_at` and still aims, for a single camera; name
both camera tracks explicitly in multi-camera scenes. A
`camera_look_at` track that pairs with no reachable camera track
and is not the lone one is a load-time hard error, not a silent
no-op. Position, look-at and fov apply independently: a look-at
aims the camera from wherever it is, and the scalar fov track
(`kind = "scalar"`, `target = "camera"`) is in radians (Bevy's
`PerspectiveProjection.fov`; the default is π/4, about 0.785) and
re-aims the lens whether or not any position/look-at track exists —
but a value outside (0, π) radians is a hard error (a value like 90
almost certainly means degrees). Dead tracks are hard errors at
load time: a `camera_position` track no cut ever selects, a second
`scalar` track on the same target, a `key_light` scalar track in a
scene with no light, a second `translation` / `rotation_euler`
track of the same kind on the same target. A cut names a
`camera_position` track, and the cut frame itself is already on the
new camera (in orbit, frame 24 is the first `cam_b` frame). A cut
or keyframe no rendered frame can reach is a hard error, not dead
authoring. Tracks are the only motion in the engine: frame content
is a pure function of frame index, which is what makes every render
deterministic.

```toml
[[track]]
name = "cam_a"            # name the position track explicitly
kind = "camera_position"
target = "camera"         # always "camera" — never "cam_a"
[[track.keyframes]]
frame = 0
value = [-6.0, 3.0, 6.0]

[[track]]
name = "cam_a_target"     # "<position-track-name>_target" (required
                         # with >1 look-at track; a lone look-at aims
                         # under any name)
kind = "camera_look_at"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]
```

### 3.7 Models and kit

- **Procedural kit** (`kit.procedural`): one `[[entity]]` with
  `kind = "terrain" | "tree" | "house" | "character"` builds an
  assembly from the four primitives — no external files. `terrain`
  is a plane plus five seeded low hills; a tree is trunk + two
  foliage spheres; a house is walls + gable roof + door + window +
  chimney; a character is legs + body + arms + head + hat.
- **Kit `color` recolor rule** (loop 8 — exact, per kind; proved by
  `scenes/kit-color-*.toml`): `color` REPLACES the primary part's
  base color outright, it is not multiplied with the default.
  Secondary parts take a shaded copy of it; every other part keeps
  a fixed color and ignores `color` entirely. Omitted `color` =
  the kind default, and writing the default out explicitly renders
  bit-identically to omitting it
  (`kit-color-house-explicit-default` hash-equals
  `kit-color-house-default`).

  | Kind | `color` replaces | Shaded copies of `color` | Fixed (ignore `color`) |
  | --- | --- | --- | --- |
  | `terrain` | ground | hills, ×0.75 | — |
  | `tree` | foliage | top sphere, ×0.9 | trunk [101, 67, 50] |
  | `house` | walls | — | roof [165, 60, 45], door [80, 50, 30], window [180, 220, 255], chimney [150, 150, 150] |
  | `character` | body | arms, ×0.85 | legs [40, 40, 50], head [232, 190, 150], hat [60, 50, 45] |

  Defaults when `color` is absent: terrain [90, 160, 80], tree
  [74, 158, 84], house [235, 220, 190], character [70, 110, 200].
  ("Shade" multiplies in sRGB and rounds; the fixed parts are the
  same in every style — there is no per-entity material field, so
  `color` is the only recolor input. No bug was found here: every
  path that should read `color` does.)
- **Kit `scale`** (loop 8 — fixed, was broken): `scale` on a kit
  entity scales the WHOLE assembly — part sizes AND part offsets
  (`origin + R_yaw * (S * offset)`, the `T*R*S` composition of a
  single-entity Transform). Before loop 8 only the sizes scaled, so
  any scale ≠ 1 broke the assembly apart (house scale 2: roof
  slabs sunk into the walls and the door/window were buried; scale
  0.5: the roof floated above the shrunken walls). Proved by
  `scenes/house-scale-*.toml` (before/after frame-0 renders). Scale 1 is the identity, so all shipped kit
  scenes render bit-identically.
- **Instancing** (`kit.instancing`): `count` + `placement =
  "grid" | "line" | "scatter"` + `seed`. Scatter uses an
  integer-only SplitMix RNG: the same seed always rebuilds the same
  scene, and adding instances never moves earlier ones.
- **glTF** (`gltf.load-gate`, `gltf.rematerialize`,
  `gltf.animation`): `model = "models/X.glb"` (single-file binary
  glTF only, OPAQUE materials only, only the material extensions of
  the WP-B2 allow-list (see "StandardMaterial scalars") — all hard
  errors at parse time). Loads issue in Startup before tick 0; roots
  spawn only when every handle reports loaded with dependencies, and
  the frame clock stays frozen meanwhile, so no frame can capture a
  half-loaded scene. In toon/flat the loader's `StandardMaterial` is
  swapped after load for a toon/flat material built from it ("sample
  then quantize": bands derived from the base color, the shader
  multiplies them by the sampled base-color texel, the emissive texel
  is added after shading). `animation = "Walk"` plays a named clip;
  the animation clock is `FrameTick` only (`(N / 24) mod duration`),
  so a walk is deterministic. `wire` on glTF is a hard error (no
  line-color policy decided). In toon, glTF meshes also get outline
  shells (see `outline.shell`); flat never gets shells.

### 3.8 Outlines (`[outline]`, toon only)

- **The shell** (`outline.shell`): every closed mesh in toon gets
  an inverted-hull shell — a black-unlit, front-culled
  `StandardMaterial`, scaled 1.06x by default, as a child of the
  mesh. One width/color per scene; any entity can opt out.
- **Knobs:** `[outline] width` (scale factor, must be finite and
  `> 1.0`, no upper bound), `color` (sRGB `[r, g, b]`, default
  black), `enabled` (master switch, default true); per-entity
  `outline = true / false` (omitted = the shape default:
  cube/sphere yes, disc/plane no; glTF models yes). A `[outline]`
  table on a non-toon scene is a hard error; `outline = true` on a
  disc/plane is a hard error.
- **Shadows:** every shell is `NotShadowCaster`, so toon shadows
  match PBR exactly (shadow-dir toon re-pinned after the change;
  the old 6 px shell tip is gone — IoU 0.906 at threshold 0.015,
  0.971 in factor space, vs flat's 0.956/0.985).
- **glTF shells:** toon re-materialing spawns one shell per mesh;
  skinned shells inflate in bind space (a scaled mesh copy),
  because the skinned vertex shader discards the shell's
  `Transform`. `outline = false` on a model restores the pre-shell
  render bit-for-bit (`gltf-fox-nooutline.toml` proves it).

### 3.9 Post-processing (`[post]`)

- **Tonemapping** (`post.tonemapping`): `[post] tonemapping`
  selects one of Bevy 0.20's ten tonemappers; default `"linear"`
  (the pre-loop-7 pipeline — a scene without `[post]` renders
  bit-identically to before). A non-linear mode implies HDR on the
  camera, so the curve applies once, uniformly, to every style via
  the fullscreen node. Without that policy ACES moved PBR 55.93%
  of pixels, toon 1.73% (outline shells only), flat 0 — LDR
  tonemapping in Bevy 0.20 is per-material in-shader, and the
  toon/flat shaders never call `tone_mapping()`. AgX /
  TonyMcMapface / BlenderFilmic need the `tonemapping_luts`
  feature (else a magenta placeholder LUT).
- **Bloom** (`post.bloom`): `[post] bloom = true` plus seven
  knobs (intensity, low-frequency boost/curvature, high-pass
  frequency, threshold/softness, composite). Thresholds run in HDR
  space; the bloom pass runs downstream of all materials, so it
  applies identically to PBR, toon, and flat. Any `bloom_*` knob
  without `bloom = true` is a hard error. Shipped scene:
  additive 0.15, threshold 0.6 — a soft halo on the sun disc,
  readable ground. Additive 0.4 blew the foggy foreground out to
  white; energy-conserving 0.4 darkened the whole frame ~37 levels;
  composite choice changes the failure mode, not just the strength.
- **Halftone** (`post.halftone`): `[post] halftone_strength`
  (0..=1, the switch — absent or 0.0 = off) plus `halftone_dot_size`
  (integer px per dot cell, >= 1, default 4), `halftone_angle`
  (degrees, any finite value, normalized mod 180, default 45.0),
  `halftone_color` (rgb, default black). Fused into the film-grain
  pass (fallback (C): halftone-then-grain in one fragment, grain
  stays LAST): the frame's luminance is re-rendered as a grid of
  dots whose size varies with darkness (dark -> big dots, white ->
  no dots). Any `halftone_*` sub-knob without `halftone_strength`
  is a hard error naming the rule. Shipped scene:
  `scenes/post-halftone.toml` (toon meadow, strength 0.8, dot 4 px,
  45 degrees, black dots).

## 4. Worked examples

### 4.1 A harder toon: shrink the glint, harden the bands

Start from orbit in toon (pinned: `style.toon`). You want a harsher
cel look — smaller specular glint, wider shadow band:

```toml
# copy of scenes/orbit.toml, style = "toon", plus:
[style-params]
toon_spec_threshold = 0.97   # was 0.92: smaller glint
toon_shadow_boundary = 0.15  # was 0.05: more of each face in shadow
toon_mid_boundary = 0.55     # was 0.6: narrower mid band
```

Render 1 frame and compare with the `style.toon` pin: the hash MUST
differ (you changed the picture), and `check_determinism` on the new
scene MUST pass (you changed it deterministically). If the hash did
not change, you rendered the wrong style — check that the scene file
really says `style = "toon"` (the file wins over `--style`).

### 4.2 A flat dusk: lift the floor, warm the place

Start from meadow in flat. You want a dusk look — faces never go
black, the low sun warms everything, the treeline hazes:

```toml
# copy of scenes/meadow.toml, style = "flat", plus:
[style-params]
flat_ambient_floor = 0.55   # was 0.35: back faces stay readable at dusk
flat_diffuse_scale = 0.9    # was 1.0: softer Lambert, less contrast

[environment]
preset = "sunset"           # was "foggy": low warm sun, sky (255, 150, 80)
```

The preset change moves the sun (and therefore the flat key
direction — first point light is the preset sun), the sky, the fog
density (0.06 → 0.008, so the treeline sharpens), and the ambient
(140 → 90, so the ambient lift drops). If the treeline does not
haze at all, check the preset name — an unknown preset is a hard
error, but a wrong-but-valid preset (`day` instead of `sunset`) is
silent and looks wrong.

### 4.3 An anime look from scratch (the acceptance shape)

No mechanism names, no file paths — just the look: "a bright
cartoon afternoon, hard bands of light and shadow, a glowing sun,
crisp black outlines, the ground flat and pale." The composition is
yours to derive from the registry: pick the cel base style, set its
band boundaries narrow and its rim strong, add the day place for the
high sun and the glowing disc. The rim knob is scene-wide: the
ground takes the same rim strength as everything else — there is no
separate ground-rim knob (see §3.2), so a strong rim is a strong
ground rim too, and "keep the ground rim faint" cannot be done in a
scene file. The only faint ground rim (0.15) is the no-TOML demo
path's hard-coded value and never appears in a scene file. What
keeps the ground reading flat at a strong rim is a pale ground
colour: the rim adds light, and a near-white ground saturates toward
white (a white disc is pixel-identical at rim 0.0 and 0.8, while a
mid-grey disc moves 150 to 182 at rim 0.8). Then prove
it the same way as §4.1: hash differs from the base pin,
determinism passes, and a second agent reading only this document
and the registry reaches the same scene.

## 5. Trust the hashes

- `director render … --hash` prints the raw-pixel SHA-256 per frame.
  MCP renders return the same hashes. If a re-render disagrees, the
  scene (or the driver) changed — say so, do not smooth it over.
- `scripts/check-determinism.sh 24` renders the demo twice and
  compares. MCP `check_determinism` does the same for any scene.
- `scripts/check-mechanisms.py` re-renders every pinned example in
  the registry and fails on any drift. Run it after any engine
  change; it is the registry's proof, not its decoration.
- Absolute hashes are lavapipe-dependent: compare hashes only on the
  same driver. A rare ±1 LSB lavapipe flicker in a few pixels of one
  frame is known (cause and run counts: `docs/determinism.md` §3b,
  Bevy's atomic instance order under lavapipe threads); if one frame
  differs by a pixel,
  `director diff` tells you how much (mean abs diff near 0 =
  flicker, not a real change).
- **Host-bound hashes are proven, not assumed** (loop 10): the same
  binary renders orbit `4c1a8334…` on AMD EPYC 9D25 and `bf7d15b5…`
  on Intel Xeon Platinum 8321HC. Two mechanisms make that safe
  instead of silent (loop 11, §15): `director verify` compares by
  SSIM + mean abs diff with a documented threshold, so the same
  scene on AMD vs Intel PASSES; every render writes `manifest.json`
  binding scene + asset hashes, engine commit, driver and host CPU,
  and `director verify-manifest` / `scripts/check-mechanisms.py`
  check the environment BEFORE comparing hashes, reporting an
  environment mismatch as ENV-MISMATCH (exit 2), never as a pixel
  FAIL. Exact-hash pins stay the lavapipe story; perceptual
  verification is the cross-host / web story.
- Never build under `/tmp` (512 MB tmpfs). Never re-render the
  shipped film (`renders/film/director-30s.mp4`) to "fix" a hash.

## 6. What the registry does not cover (known limits)

- **glTF re-materialing uses the fixed key direction.** The
  scene-key-light wiring covers the shape paths; the glTF path still
  shades from fixed `(4, 8, 4)`. A toon Fox under a sunset preset
  will not follow the preset sun. Recorded, not fixed.
- **Fog inscattering without a directional light is inert.** The
  color arms the term; with no directional light in the view it
  scatters zero and changes no hash. Pair it with a directional
  light (see `scenes/fog-glow-dir.toml`).
- **Toon "FM" letters read light-grey-on-blue, not dark-on-blue.**
  The glyphs are unlit holes in the emissive texture, so the
  specular gate leaves their specular intact. Legible, by design of
  the gate; dark letters would need a different gate.
- **The demo scene has no `[style-params]`.** Knobs live in scene
  files only.
- **MCP image bytes are opt-in and downscaled.** `render_scene` /
  `get_frames` return PNG image content (long edge <= 512 by default).

## 7. Scene grammar — the complete reference

This section is the whole scene-file format, so a fresh agent can
write a working scene from this document alone. It is written against
the actual loader (`src/scene_file.rs`, `src/timeline.rs`), not from
memory: every rule below was checked against the code or by a probe
render (loop 8). The registry
mirrors it as seven `scene.*` entries (`scene.top-level`,
`scene.entity-shape`, `scene.entity-kit`, `scene.entity-model`,
`scene.camera`, `scene.tracks`, `scene.errors`); if the two disagree,
this section is the source of truth and the registry is the mirror.

A scene file is TOML. The CLI and MCP share one loader, so a scene
that validates in one validates in the other, and a frame rendered by
one hashes identically to the same frame rendered by the other.

Two rules govern the whole format:

- **Hard errors, not silent ignores.** A bad value exits 1 on the CLI
  (or returns MCP `-32602`) with a message naming the bad value and
  listing the valid options. The full list is §7.10.
- **Integers parse as floats.** `intensity = 600`, `size = [1, 1, 1]`,
  `position = [0, 0.5, 0]` all parse exactly like their float forms.
  A non-number where a number is expected is a hard error naming the
  field (the TOML error quotes the offending line).

### 7.1 Top-level keys

```toml
name = "orbit"           # optional, default "" — a label only
style = "pbr"            # REQUIRED: pbr | toon | flat | wire
duration_frames = 48     # REQUIRED, integer >= 1
width = 640              # optional, default 640, >= 1
height = 360             # optional, default 360, >= 1
```

| Key | Type | Required | Default | Rule |
| --- | --- | --- | --- | --- |
| `name` | string | no | `""` | Label only; never affects the picture. Omitting it renders byte-identical to naming it. |
| `style` | string | **yes** | — | `pbr` \| `toon` \| `flat` \| `wire`. Unknown style is a hard error listing the valid styles. |
| `duration_frames` | integer | **yes** | — | Rendered frames are `0..duration_frames-1`. `0` is a hard error. |
| `width` | integer | no | `640` | Render width in pixels; must be `>= 1`. |
| `height` | integer | no | `360` | Render height in pixels; must be `>= 1`. |

The scene file's `style` wins over `--style` — that is a trap, not
a bug (see §1). No `[[light]]` and no `[environment]` is legal: the
scene renders dimly under Bevy's default ambient, not black
(toon/flat fall back to the fixed `(4, 8, 4)` key direction). No
`[[entity]]` at all is legal too: it renders an empty scene. Both
were probe-verified.

Minimal working scene (`scenes/grammar-minimal.toml`, pinned frame 0:
`f17c26d47b72674271e80c30a13662a8360f686485714c600d0145b0cf570758`):

```toml
name = "grammar-minimal"
style = "pbr"
duration_frames = 1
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
color = [124, 144, 255]

[[entity]]
name = "ground"
shape = "disc"
size = [4.0]
position = [0.0, 0.0, 0.0]
color = [255, 255, 255]
```

### 7.2 `[[entity]]` — three forms, exactly one each

Every `[[entity]]` gives exactly one of `shape`, `kind`, or `model`
— giving zero, or two, is a hard error naming the three options.
Fields common to all three forms:

| Field | Type | Required | Default | Rule |
| --- | --- | --- | --- | --- |
| `name` | string | **yes** | — | Must be unique across entities (a duplicate is a hard error). Tracks target this name — or the expanded name, see below. |
| `position` | `[x, y, z]` floats | **yes** | — | World units. Missing it is a TOML missing-field error. |
| `scale` | `[x, y, z]` floats | no | `[1, 1, 1]` | Non-uniform scale. Every component must be `> 0` (hard error otherwise). |
| `rotation` | `[x, y, z]` floats | no | `[0, 0, 0]` | Euler rotation in **degrees**, XYZ order, on top of the shape's base rotation. Note the units: the entity field is degrees, a `rotation_euler` track is radians (§7.9). |
| `outline` | bool | no | shape/model default | Per-entity outline override (toon only). See §3.8. |
| `count` | integer | no | `1` | Instancing; `>= 1` (`0` is a hard error). Must be `1` for models. |
| `placement` | string | no | `"grid"` | `grid` \| `line` \| `scatter`. Unknown placement is a hard error. |
| `seed` | integer | no | `0` | Scatter seed. Same seed rebuilds the same scene. |
| `spacing` | float | no | `2.0` | Grid/line spacing; must be `> 0`. |
| `area` | `[x, z]` floats | no | `[20, 20]` | Scatter rectangle; 1 value = square. Every value must be `> 0`. |

**Instancing and expanded names.** A shape entity with `count = N`
becomes `name#0 … name#(N-1)` (`count = 1` keeps the plain name). A
kit entity becomes `name#<i>_<part>` parts — **always** suffixed,
even at `count = 1` (`ground` terrain is `ground#0_ground`). Tracks
target the expanded names. Placement: grid lays instances in
rows/columns from `ceil(sqrt(count))`; line centres them along X;
scatter draws each instance from its own SplitMix stream seeded from
(`seed`, `i`) — x/z in ±`area`/2, scale 0.85–1.25, yaw 0–360° — so
adding instances never moves earlier ones, and the same seed rebuilds
the same scene across runs and platforms.

#### 7.2.1 Shape entities (`shape`)

```toml
[[entity]]
name = "cube"
shape = "cube"           # cube | sphere | disc | plane
size = [1.0, 1.0, 1.0]   # REQUIRED; arity depends on the shape
position = [0.0, 0.5, 0.0]
color = [124, 144, 255]  # REQUIRED, sRGB [r, g, b], 0-255
```

| Shape | `size` | Geometry |
| --- | --- | --- |
| `cube` | 3 values `[x, y, z]` | Cuboid, centred on `position`. |
| `sphere` | 1 value `[radius]` | Sphere, centred on `position`. |
| `disc` | 1 value `[radius]` | Circle in the XY plane, rotated flat (−90° about X), centred on `position`. |
| `plane` | 1 value `[width]` or 2 `[width, depth]` | Lies in XZ, normal +Y, half-extents `size/2`. 1 value = square. |

Wrong `size` arity is a hard error naming the want (e.g. a disc
with `[4.0, 4.0]` errors: "size needs 1 value [radius]"). Missing
`size` or `color` on a shape is a hard error naming the field. Size
semantics, stated once (loop 14, A2 — authority: the
`src/scene_file.rs` header, lines 637–641): sphere `size = [r]` is
the RADIUS (diameter 2r); disc `size = [r]` is the radius; cube
`size = [x, y, z]` is FULL extents; plane `size = [w]` or `[w, d]`.
Collider sizes follow the same rule: ball `size = [radius]`,
capsule `[radius, length]`, cylinder `[radius, height]` (see §18).
In `wire` the TOML color becomes the line color. A `rotation_euler`
track on a disc **overwrites** the disc's base flat rotation with
the absolute Euler angles — a disc driven by a rotation track does
not stay flat unless the track says so.

`scenes/grammar-entity.toml` (toon, pinned frame 0:
`ffa58eb0d46dc3b4f475ce6d4ed48e157aac1b0b0b3a24967241718ca0c87f9f`)
exercises all four shapes, a non-uniform `scale`, a 45° `rotation`,
and `outline = false` on the cube while the sphere keeps its default
shell.

#### 7.2.2 Kit entities (`kind`)

```toml
[[entity]]
name = "tree"
kind = "tree"            # terrain | tree | house | character
position = [0.0, 0.0, 0.0]
color = [60, 140, 70]    # optional: per-kind default when omitted
size = [1.0]             # optional overall scale (terrain: [w] or [w, d])
```

`size` is optional: terrain defaults to `[20.0, 20.0]` (`[w]` or
`[w, d]`); the other kinds default to `[1.0]` and take exactly 1
value. `color` is optional with a per-kind default — and a per-kind
meaning: terrain `[90, 160, 80]` (ground), tree `[74, 158, 84]`
(foliage), house `[235, 220, 190]` (walls), character `[70, 110,
200]` (shirt).

| Kind | Parts (`name#<i>_<part>`) |
| --- | --- |
| `terrain` | `ground` (plane) + `hill_a`…`hill_e` (five seeded low flattened spheres, 0.75× shade of the ground color, never on the exact centre). |
| `tree` | `trunk` (cube, `[101, 67, 50]`) + `foliage` (sphere, the entity color) + `top` (sphere, 0.9× shade). |
| `house` | `walls` (cube, the entity color) + `roof_l` / `roof_r` (sloped cubes, ±33°, `[165, 60, 45]`) + `door` + `window` + `chimney`. |
| `character` | `leg_l` / `leg_r` + `body` (the entity color) + `arm_l` / `arm_r` (0.85× shade) + `head` (sphere, `[232, 190, 150]`) + `hat`. |

`outline = true` on a kit assembly is a hard error if **any** part
is a disc/plane — the terrain's `ground` part is a plane, so
`outline = true` on a terrain always errors naming the part.
`scenes/grammar-kit.toml` (pinned frame 0:
`eb8c9c8daa9a5915d01be37ee4da11360fa53dc8ab891d7c7a1526c0ac0d486a`)
has all four kinds, a seeded terrain, a line of 5 trees, a house,
and 2 walkers.

#### 7.2.3 glTF model entities (`model`)

```toml
[[entity]]
name = "box"
model = "models/Box.glb"  # .glb only, under assets/, never downloaded
position = [0.0, 0.5, 0.0]
scale = [1.5, 1.5, 1.5]   # how you resize a model
rotation = [0.0, 30.0, 0.0]
animation = "Walk"        # optional clip name; omitted = clip 0
```

- `size` on a model is a hard error ("`size` is not used for glTF
  models … use `scale` to resize"); `color` on a model is a hard
  error the same way. Geometry and materials come from the `.glb`.
- `count` must be `1` for models (instancing is not implemented for
  models — hard error). `wire` + glTF is a hard error (no
  line-color policy decided).
- The file must end in `.glb`, must exist under `assets/`, must use
  only the allow-listed material extensions (WP-B2, see
  "StandardMaterial scalars"), and must have OPAQUE materials only —
  all parse-time hard errors. The 5 licensed models are Box / Avocado /
  BoomBox / Fox / CesiumMan (`ATTRIBUTION.md`); file units differ
  wildly (Box spans 1.0, BoomBox 0.02, Fox ~155 cm, Avocado 0.06,
  CesiumMan ~1.5) — set `scale` from the position bounds, not by
  guessing.
- `animation` names a clip (Fox: `Survey`, `Walk`, `Run`). Omitted =
  clip 0 (CesiumMan's single clip is unnamed, so it is clip 0). An
  unknown clip name is a hard error listing the available clips. A
  clip is loaded whenever the file **has** clips. The animation clock
  is `FrameTick` only (`(N / 24) mod duration`), so a walk is
  deterministic.
- `outline` on a model defaults to `true` in toon (one shell per
  mesh; skinned shells inflate in bind space — see §3.8).
  `outline = false` restores the pre-shell render bit-for-bit.
- `scenes/grammar-model.toml` (pinned frame 0:
  `cfe3be7fcf77b483e511477b2c59e52c533cb781194746c831cda982afecd260`)
  is a scaled, rotated Box on a disc.

### 7.3 `[[light]]`

```toml
[[light]]
kind = "point"        # point | directional | spot (spot: see "Spot lights and light cookies"; toon / flat: "Style parity")
position = [4.0, 8.0, 4.0]   # point only — REQUIRED for point
direction = [0.2, -0.25, 0.94]  # directional only — REQUIRED for directional
intensity = 600.0     # REQUIRED; point: candela-ish; directional: lux
shadows = true        # directional only, default false
```

| Field | Point | Directional |
| --- | --- | --- |
| `kind` | `"point"` | `"directional"` — unknown kind is a hard error. |
| `position` | **Required** `[x, y, z]` | Hard error if present ("a directional light has no position — give `direction` instead"). |
| `direction` | Hard error if present | **Required** `[x, y, z]`, the direction the light **travels** (normalized at parse; a zero or non-finite direction is a hard error). |
| `intensity` | Required, candela-ish (the demo's 600) | Required, illuminance in lux (Bevy default daylight is 10000; 400 is a low sun, 1000 an overcast day). |
| `shadows` | Hard error if present, either value — point lights always cast shadows here, so the key would be meaningless. | Optional, default `false`. `true` opts into Bevy cascaded shadow maps (2048, 4 cascades, all Bevy defaults). |

Multiple lights are allowed; all spawn. A scalar `key_light` track
drives **all** of them (§7.9). No lights at all is legal (§7.1).

**Environment sun override.** When an `[environment]` preset is
present (§7.4), the preset's sun **is** the key light: it replaces
the first light's position and multiplies its intensity by the
preset's `sun_intensity_scale` — but only if the first light is a
point light. If the first light is directional, the preset sun has
no position to override and its intensity scale is a point-light
concept, so the directional light keeps its authored illuminance.
A scene with no light at all gets a synthetic sun: a point light at
the preset sun position with intensity `1200 × sun_intensity_scale`.
The first light also takes the preset's sun light color.

**Key direction (toon/flat).** The cel/flat shading follows the
scene's key light, resolved once: first directional light wins
(shading points toward it, opposite its travel direction); else the
first point light (direction from the scene origin toward its
position); else the fixed `(4, 8, 4)` direction. A point light at
the origin resolves to nothing and the fixed direction stands. (The
glTF re-materialing path still uses the fixed direction — §6.)

### 7.4 `[environment]`

```toml
[environment]
preset = "day"  # day | sunset | night | foggy — REQUIRED in the table
fog_directional_light_color = [255, 200, 120]  # optional, sRGB [r, g, b]
```

`preset` is required inside the table; an unknown preset is a hard
error listing the four. With no `[environment]` table the style
pack's own clear color and lights apply. With a preset, all of this
changes together, in every style: sky (clear color), sun
position/intensity/color, fog, ambient light, and a visible sun disc
(a static sphere at sun-direction × 20, y clamped to [2, 9], emissive
in toon so it glows instead of reading grey).

| Preset | Sky | Sun position | Sun intensity scale | Sun light color | Fog density | Ambient | Sun disc color / radius |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `day` | (135, 206, 235) | [5, 9, −4] | 1.0 | (255, 244, 220) | 0 | 80 | (255, 244, 200) / 2.0 |
| `sunset` | (255, 150, 80) | [−9, 2.5, −5] | 1.1 | (255, 170, 90) | 0.008 | 90 | (255, 180, 60) / 2.4 |
| `night` | (12, 16, 38) | [7, 8, −6] | 0.35 | (190, 200, 255) | 0.008 | 14 | (220, 225, 255) / 1.7 |
| `foggy` | (198, 205, 210) | [3, 9, −5] | 0.55 | (235, 238, 240) | 0.06 | 140 | (240, 240, 235) / 2.0 |

Fog is a PBR `DistanceFog` component (exponential falloff, color =
the sky), sampled by toon/flat too — it is only inserted when the
density is `> 0`. Ambient is a per-camera `AmbientLight` override
with the preset's brightness; toon/flat sample it when a preset is
present (the gate is 1.0 exactly then, 0.0 otherwise — see
`environment.ambient`). `fog_directional_light_color` arms Bevy's
directional-light inscattering term in the fog; it needs a
directional light in the scene to do anything visible — setting the
color alone changes no hash (see `fog.inscattering`).

### 7.5 `[style-params]`, `[outline]`, `[post]`, `[gi]`, `[shader-patch]` — the option tables

These are covered in full in §3.2 (style-params), §3.8 (outline),
§3.9 (post), §7.10 (`[gi]`), and the "Shader patches" section at the
end of this document (`[shader-patch]`). The grammar facts, in one place:

- **`[style-params]`** — optional; every knob optional, absent = its
  default; ranges and the `toon_shadow_boundary < toon_mid_boundary`
  ordering are hard errors naming the knob and the rule. Like every
  table, it rejects unknown keys (`deny_unknown_fields`) —
  a typo'd knob is a hard error naming the key. The table is inert
  in `pbr`/`wire` (parses, changes nothing) and has no effect on the
  demo scene (no TOML). Knobs: `toon_shadow_boundary` 0.05 [0, 1],
  `toon_mid_boundary` 0.6 [0, 1], `toon_spec_threshold` 0.92 [0, 1],
  `toon_rim_strength` 0.5 [0, 1], `toon_rim_power` 3.0 (0, 64],
  `toon_emissive_strength` 0.0 [0, 1], `flat_ambient_floor` 0.35
  [0, 1], `flat_diffuse_scale` 1.0 [0, 2].
- **`[outline]`** — toon only; a table on a non-toon scene is a hard
  error. `width` (default 1.06, must be finite and `> 1.0`, no upper
  bound), `color` (default black `[0, 0, 0]`, sRGB), `enabled`
  (default `true`). Every field optional; each defaults
  independently. Per-entity `outline` is §7.2.
- **`[post]`** — `tonemapping` (default `"linear"`; the ten names:
  `none`, `linear`, `reinhard`, `reinhard-luminance`, `aces-fitted`,
  `agx`, `somewhat-boring-display-transform`, `tony-mc-mapface`,
  `blender-filmic`, `khronos-pbr-neutral`; unknown name is a hard
  error). A non-linear mode implies HDR on the camera; `linear` /
  `none` stay LDR. `bloom = true` (default off) plus seven knobs
  (`bloom_intensity` 0.15, `bloom_low_frequency_boost` 0.7,
  `bloom_low_frequency_boost_curvature` 0.95,
  `bloom_high_pass_frequency` 1.0, `bloom_threshold` 0.0,
  `bloom_threshold_softness` 0.0, `bloom_composite`
  `"energy-conserving"` | `"additive"`) — any `bloom_*` knob without
  `bloom = true` is a hard error naming the rule. Unset knobs take
  Bevy's `Bloom::NATURAL` defaults. WP-G adds `bloom_scale = [x, y]`
  (Bevy `Bloom::scale`, each finite and > 0, default `[1, 1]`): a
  large x stretches every glow sideways (anamorphic look; Bevy notes
  that large values may show sampling artifacts, and
  `max_mip_dimension` stays at its NATURAL 512). Example:
  `scenes/post-bloom-anamorphic.toml` (control
  `scenes/post-bloom-anamorphic-off.toml`). Loop 9 adds four more knobs
  (full section: §11): `vignette_strength` 0..=1 (absent or `0.0` =
  off), `chromatic_aberration_strength` 0..=1 (same switch rule),
  `film_grain_strength` 0..=1 with optional fixed `film_grain_seed`,
  and `auto_exposure = true` with `auto_exposure_target` (0, 1],
  default 0.18) and `auto_exposure_speed` 0..=1 (default 1.0); any
  `auto_exposure_*` knob without `auto_exposure = true` is a hard
  error. Auto-exposure implies HDR like bloom.
- **`[gi]`** — `mode` (default `"sky"`; the only value, anything else
  is a hard error), `intensity` (default `1.0`, finite and `>= 0`, no
  upper bound). PBR only and requires an `[environment]` preset (both
  are hard errors naming the rule). Full section: §7.10.
- **`[shader-patch]`** — one patch per scene: `hook` (required:
  `toon.fragment_color` | `flat.fragment_color` | `post.color`),
  `code` (required: straight-line WGSL statements assigning to
  `color`, max 4096 bytes, empty is a hard error), `[shader-patch.uniforms]`
  (optional: name → number, max 8, finite). Unknown keys are hard
  errors naming the key (`deny_unknown_fields`, like
  `[style-params]`). Material hooks need their style (hard error
  otherwise); `post.color` works in every style. Banned words
  (`time`, `random`, …), undeclared uniforms, and bad WGSL are hard
  errors naming the problem. Full section: "Shader patches" at the
  end of this document.

### 7.6 Cameras as tracks (and the `[[camera]]` table)

This section covers cameras driven by named tracks. Static and
lens-carrying cameras are declared with the `[[camera]]` table
(position, look_at, projection, lens, `name` for cuts), documented
later in this file and in the agent guide; the track rules below
apply to both. There is one active camera entity per frame; its
transform follows whichever camera track (or `[[camera]]`) is active.

**Default pose.** With no camera tracks at all, the camera sits at
`(-2.5, 4.5, 9.0)` looking at the origin `(0, 0, 0)`, fov 45°
(`0.78539816` rad).

**The pair.** A `camera_position` track (e.g. `"cam_a"`) pairs with
a `camera_look_at` track named `"<position-track-name>_target"`
(e.g. `"cam_a_target"`). Both have `target = "camera"` and `[x, y, z]`
keyframes. The pairing is by **name** — but only when there is more
than one look-at track: a **lone** `camera_look_at` track (the only
one in the timeline) aims the active camera under any name, so a
single-camera scene never needs the pairing name (an unnamed pair
works: the loader auto-names it `camera_camera_position` +
`camera_camera_look_at`, and the lone look-at aims). A look-at track
that pairs with no reachable camera track and is not the lone one is
a load-time hard error naming the track and the rule — never a silent
no-op. In multi-camera scenes, name both tracks explicitly.

**Initial pose.** From the first keyframe of the first
`camera_position` track plus its look-at track — or the origin
`(0, 0, 0)` when there is no (paired) look-at track.

**During playback.** Position, look-at and fov apply independently.
The active track is the first `camera_position` track by default,
and the latest cut at or before the frame once cuts exist. A
`camera_position` track **without** a look-at track moves the camera
but never turns it: it keeps its initial orientation (looking at the
frame-0 target, or the origin). A `camera_look_at` track with no
position track aims the camera from the pose the scene setup left it
in. A `camera_position` track no cut ever selects is a load-time hard
error, as is an unpaired non-lone look-at track.

**FOV.** A `scalar` track with `target = "camera"` drives the
field of view, in **radians** (default 45° = `0.78539816` rad;
probe-verified: a `0.78539816` fov track renders byte-identical to
no fov track). It applies **independently** of position/look-at
tracks (probe-verified: a `0.6` fov track with a position track
alone narrows the view). A value outside (0, π) radians is a
load-time hard error — a value like 90 almost certainly means
degrees; divide by 57.29578.

**Cuts.** `[[cut]] frame = 24, camera = "cam_b"` names a
`camera_position` track by name; the cut lands on exactly that
frame (the new camera is active from that frame inclusive — a hard
viewpoint change, not a blend). A cut naming a missing camera track
is a hard error listing the camera tracks; a cut at
`frame >= duration_frames` is a hard error (no rendered frame can
reach it).

`scenes/grammar-camera.toml` (pinned frame 0:
`403c4946da08f656262c7261d3b1f752026e23520d8a5a99e11c35f3f123c13b`)
has two cameras, a cut at 24, and an fov track that narrows the view
at frame 0 (`0.6` rad) and opens it by frame 47.

### 7.7 `[[track]]` — the full reference

```toml
[[track]]
name = "cube_translation"   # optional; defaults to "<target>_<kind>"
kind = "translation"        # translation | rotation_euler | scalar |
                            # camera_position | camera_look_at
target = "cube"             # entity name; "camera" for camera tracks;
                            # "key_light" (or "camera" for fov) for scalar
[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]     # [x, y, z] for Vec3 kinds, a number for scalar
easing = "smoothstep"       # linear | smoothstep, default linear
```

| Kind | Target | Value | What it does |
| --- | --- | --- | --- |
| `translation` | an entity name | `[x, y, z]` world units | Sets the entity's position **absolutely** (not a delta). |
| `rotation_euler` | an entity name | `[x, y, z]` **radians**, XYZ order | Sets the entity's rotation **absolutely** — overwrites the entity `rotation` field and, on a disc, the base flat rotation. |
| `scalar` | `"key_light"` | a number | Light intensity. Drives **all** lights in the scene: every point light's intensity and every directional light's illuminance (probe-verified). |
| `scalar` | `"camera"` | a number, **radians** | Camera fov (default 45°). Applies independently of position/look-at tracks (§7.6); values outside (0, π) are a hard error. |
| `camera_position` | `"camera"` | `[x, y, z]` | Camera position (see §7.6). |
| `camera_look_at` | `"camera"` | `[x, y, z]` | Camera look-at target — paired by name `"<position-track>_target"` when there is more than one look-at track; a lone look-at aims under any name (see §7.6). |

**Units are the trap.** The entity `rotation` field is **degrees**;
a `rotation_euler` track value is **radians**. Probe-verified: a
track keyframe of `[0, 1.5707963, 0]` renders byte-identical to an
entity `rotation = [0, 90, 0]`. A `90` in a track is ~14.3 turns, not
90° — if a tracked rotation spins wildly, check the units first.

**Targets.** `translation` / `rotation_euler` target an entity by
name — the **expanded** name for instanced/kit parts (e.g.
`tree#3_trunk`, `walker#1_body`). Targeting a name that is not an
entity is a hard error listing the entities in the scene. Camera
tracks must have `target = "camera"` (anything else is a hard
error); scalar tracks must target `"key_light"` or `"camera"`
(anything else is a hard error).

**Names.** `name` is optional and defaults to `"<target>_<kind>"`
(e.g. `"cube_translation"`). Two tracks resolving to the same name
are a hard error — including two **unnamed** tracks on the same
target+kind, which both default to the same name (probe-verified:
two unnamed `translation` tracks on `"cube"` error with
`duplicate track name "cube_translation"`). A cut names a
`camera_position` track by this name, so name your cameras.

**Keyframes.** A track needs at least one `[[track.keyframes]]`
entry: a missing keyframes section is a TOML `missing field
'keyframes'` error; an explicit empty `keyframes = []` is the
loader's "`no keyframes`" error. Each keyframe is `frame` (integer),
`value` (the wrong shape for the kind is a hard error: a scalar
where `[x, y, z]` is needed, or an array where a scalar is needed),
and `easing` (optional, default `"linear"`). Easing is **per-segment
and read from the starting keyframe** of the segment: the easing on
keyframe N governs the segment N → N+1. `linear` interpolates
straight; `smoothstep` eases in and out (`t²(3−2t)`).

**Sampling.** Keyframes are sorted by frame at parse, so file order
does not matter. Sampling holds the first keyframe before the range
and the last keyframe after it, and lerps between the surrounding
keyframes. A single-keyframe track is a constant.

**Out-of-range rule.** Rendered frames are `0..duration_frames-1`.
A keyframe exactly at `duration_frames` is allowed **if it is the
first at-or-beyond in its track** — it still shapes the interpolation
of earlier frames (keyframes at 0 and 48 in a 48-frame scene: frame
47 interpolates 47/48 of the way). A **second** keyframe at-or-beyond
is a hard error naming the frame and the duration; a lone keyframe
past the end is the hold value for every frame. Duplicate keyframes
at the same frame are allowed (zero-length segment, the first wins).

### 7.8 The error contract — and the silent-ignore traps

**Hard errors.** A bad scene exits 1 on the CLI (or returns MCP
`-32602`) with a message naming the bad value and listing the valid
options. Verified messages include: unknown style / shape / kind /
preset / tonemapping / bloom composite / placement / easing;
`size` / `color` missing on a shape; wrong `size` arity;
`scale` / `spacing` / `area` ≤ 0; `count = 0`; not exactly one of
`shape` / `kind` / `model`; duplicate entity or track names;
translation/rotation target not an entity; scalar target not
`key_light`/`camera`; camera track target not `"camera"`; cut
naming a missing camera track; cut or keyframe no rendered frame can
reach; cross-field light errors (`direction` on a point light,
`position` or `shadows` on a point light, missing/zero `direction`
on a directional light); `[outline]` on a non-toon scene;
`outline = true` on a disc/plane (or on a kit part that is one);
`bloom_*` knob without `bloom = true`; `[style-params]`
out-of-range, `shadow >= mid`, or unknown key; glTF gate errors
(not `.glb`, file missing, an extension outside the WP-B2 allow-list, non-OPAQUE materials,
unknown clip); `wire` + glTF; dead tracks — a `camera_position`
track no cut ever selects, an unpaired non-lone `camera_look_at`
track, a second `scalar` track on the same target, a `key_light`
scalar track in a scene with no light, a camera fov outside
(0, π) radians, a second `translation` / `rotation_euler` track of
the same kind on the same target. Validate before any long render — a
bad scene fails fast at parse time, not at frame 700.

**Silent ignores — the traps.** These parse and render, and change
nothing (or less than you think). All probe-verified in loop 8:

1. **No longer a trap: unknown TOML keys are hard errors in every
   table.** Top-level (a misspelled table name such as
   `[motionblur]` too), `[[entity]]`, `[[light]]`, `[outline]`,
   `[post]`, `[[track]]` and its keyframes, `[[cut]]` and every
   sub-table: a typo'd key fails to parse, naming the key and its
   table (`(in [post])`). It used to be silent outside
   `[style-params]` and `[environment]`; if a scene renders but
   looks wrong, suspect one of the inert knobs below instead.
4. **`[style-params]` in `pbr`/`wire` parses and changes nothing.**
5. **`fog_directional_light_color` with no directional light** arms
   the inscattering term but scatters zero (§7.4).
6. **Track rotation is radians, entity rotation is degrees** (§7.7).
7. **A scalar `key_light` track drives all lights**, not just the
   first (§7.7).
6. **The scene file's `style` wins over `--style`** (§7.1).
7. **Keyframes sort by frame** — file order never matters (§7.7).
8. **Kit parts always carry the `#<i>_<part>` suffix**, even at
    `count = 1`; shape entities at `count = 1` keep the plain name
    (§7.2).
9. **A point light at the origin contributes no key direction** —
    the fixed `(4, 8, 4)` stands (§7.3).
10. **`describe_scene` does not report `[outline]`, `[style-params]`,
    or glTF models** — it reports entities (expanded parts only, so
    the kit kind is lost), lights, tracks, cuts, the *resolved*
    environment values (not the preset name), and `[post]`. Check the
    file itself, not the tool output, for the missing pieces.

### 7.9 Complete examples

Three scenes that actually render, all pinned in the registry:

- **Minimal** — `scenes/grammar-minimal.toml`, §7.1 above. One
  frame, PBR, default camera. Frame 0:
  `f17c26d47b72674271e80c30a13662a8360f686485714c600d0145b0cf570758`.
- **Toon with tracks** — `scenes/grammar-tracks.toml`, pinned frame
  24 (`5ba96106b1fe99d54eb39fe3e3179ec0daf93460c64b92d44e1c53d2f0dc8505`,
  25-frame render). Translation (smoothstep), 180° `rotation_euler`
  in radians, key-light swell, off-default `[style-params]` knobs,
  widened `[outline]`:

```toml
name = "grammar-tracks"
style = "toon"
duration_frames = 48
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
color = [124, 144, 255]

[[entity]]
name = "ground"
shape = "disc"
size = [4.0]
position = [0.0, 0.0, 0.0]
color = [255, 255, 255]

[style-params]
toon_spec_threshold = 0.97
toon_rim_strength = 0.7

[outline]
width = 1.12

[[track]]
name = "cube_translation"
kind = "translation"
target = "cube"
[[track.keyframes]]
frame = 0
value = [-2.5, 0.5, 0.0]
easing = "smoothstep"
[[track.keyframes]]
frame = 47
value = [2.5, 0.5, 0.0]
easing = "linear"

[[track]]
name = "cube_rotation"
kind = "rotation_euler"
target = "cube"
[[track.keyframes]]
frame = 0
value = [0.0, 0.0, 0.0]
easing = "linear"
[[track.keyframes]]
frame = 47
value = [0.0, 3.14159, 0.0]
easing = "linear"

[[track]]
name = "cam_a"
kind = "camera_position"
target = "camera"
[[track.keyframes]]
frame = 0
value = [-6.0, 3.0, 6.0]
easing = "smoothstep"
[[track.keyframes]]
frame = 23
value = [6.0, 3.0, 6.0]
easing = "linear"

[[track]]
name = "cam_a_target"
kind = "camera_look_at"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]
[[track.keyframes]]
frame = 47
value = [0.0, 0.5, 0.0]

[[track]]
name = "key_light_intensity"
kind = "scalar"
target = "key_light"
[[track.keyframes]]
frame = 0
value = 600.0
easing = "smoothstep"
[[track.keyframes]]
frame = 24
value = 1200.0
easing = "smoothstep"
[[track.keyframes]]
frame = 47
value = 600.0
easing = "linear"
```

- **Everything else** — `scenes/grammar-entity.toml` (all four
  shapes, frame 0
  `ffa58eb0d46dc3b4f475ce6d4ed48e157aac1b0b0b3a24967241718ca0c87f9f`),
  `scenes/grammar-kit.toml` (all four kit kinds, frame 0
  `eb8c9c8daa9a5915d01be37ee4da11360fa53dc8ab891d7c7a1526c0ac0d486a`),
  `scenes/grammar-model.toml` (glTF Box, frame 0
  `cfe3be7fcf77b483e511477b2c59e52c533cb781194746c831cda982afecd260`),
  `scenes/grammar-camera.toml` (two cameras + cut + fov, frame 0
  `403c4946da08f656262c7261d3b1f752026e23520d8a5a99e11c35f3f123c13b`).
  Each file's header comment says which `scene.*` registry entry
  pins it.

### 7.10 `[gi]` — global illumination, wave 1: sky image-based lighting

```toml
[gi]
mode = "sky"       # only value in loop 9; anything else is a hard error
intensity = 1.0    # optional, default 1.0; finite and >= 0, no upper bound
```

**What it is.** A view environment map: Bevy's shipped
`EnvironmentMapLight` on the camera, whose diffuse/specular cubemaps
are authored in code from the scene's `[environment]` preset sky
colour (`src/gi.rs`). The diffuse map is a true irradiance map —
each texel stores E(n) = ∫ L(ω)·max(0, n·ω) dω, evaluated by fixed
numeric integration (256-point Fibonacci sphere, tabulated on a
33-point n.y grid; uniform-sky check: E = π·L within 0.04%). The
specular map is the raw sky radiance (the same approximation Bevy's
own `hemispherical_gradient` helper makes). While GI is on, the flat
`AmbientLight` is NOT inserted — the environment map *is* the
ambient, so nothing is double-counted.

**What it is not (read this before calling it GI).** Sky IBL only:
indirect light from the *environment* (sky/ground). It does not
capture light bounced off scene geometry — no inter-reflection, no
colour bleed from a red wall onto the floor. Irradiance volumes,
SSGI, and voxel cone tracing would add that; all three were spiked
in loop 9 and are NO-GO for one round.

**Effect.** Directional ambient: up-facing surfaces get sky light,
down-facing surfaces get ground light, sideways surfaces get the
horizon. On the example scene (`scenes/gi-sky.toml`, a white sphere
over a white disc under the `day` preset) the sphere top reads
(78, 102, 113) sRGB, the underside (63, 68, 72), the ground disc
(78, 103, 113) — against ~(57, 58, 58) everywhere without GI
(mean abs diff 16.38, 54.08% of pixels differ; nothing clips, the
brightest pixel is the sky clear colour at 235).

**Rules (hard errors, naming the rule — the §7.8 idiom).**

- `[gi]` only applies to style `"pbr"`. The toon/flat custom
  shaders never sample environment maps, so GI there would be
  silently meaningless (the `[outline]`-on-non-toon precedent).
- `[gi]` needs an `[environment]` preset: the preset's sky colour
  is what the cubemap is built from.
- `mode` must be `"sky"`; `intensity` must be finite and `>= 0`.
- Unknown keys in `[gi]` are a hard error (`deny_unknown_fields`).

**Derived, not authored.** Presets carry no ground colour, so the
ground is the sky darkened ×0.12 in linear space. The horizon
blend is `smoothstep(-0.08, 0.25, dir.y)` between ground and sky.
Cubemap faces are 4×4 (not Bevy's 1×1) so the horizon blends
instead of snapping at the 45° face boundaries. **Scale:** the
preset sky colour is unit-scale sRGB (0–1) but the pipeline is
physical (EV100 exposure), so the authored radiance is multiplied
by 50 (`SKY_RADIANCE_SCALE` in `src/gi.rs`) to land in the
pipeline's physical range at the default `intensity = 1.0`.
Measured sweep at intensity 1.0-equivalent: scale 1 → ground disc
57 sRGB (invisible), 20 → 66, 50 → 78, 100 → 95, with sphere
top/bottom 66/60, 78/63, 95/67. 50 is the balanced point:
unmistakable directionality, nothing clips. The user-facing
`intensity` stays a clean multiplier around that calibrated
default.

**Determinism.** The cubemap is a pure function of preset values,
built once in `Startup` — no compute passes, no RNG, no temporal
state. A view environment map needs no binding arrays (unlike probe
env maps), so it is headless-safe on lavapipe. Repeat renders are
100% identical: `scenes/gi-sky.toml` rendered twice gives
`1609d1de…` both times (two separate runs, `renders/gi-sky-c` and
`renders/gi-sky-d`); the unit tests in `src/gi.rs` also pin the
irradiance math (uniform-sky E = π·L within 0.04%, table monotone
in n.y).

## Appendix: pinned example hashes

Every `example_hash` in `mechanisms.toml`, in one place, so a reader
without a TOML parser can still check a render. All values are
frame-N raw-pixel SHA-256 on lavapipe (mesa-vulkan-drivers 25.2.8),
DEBUG binary, 640×360 unless the example says otherwise.

Re-pin 2026-11-11 (loop 12): `light.shadows`, `light.csm` and
`material.sss` were re-pinned from their loop-11 values — the only
change is Avian `enhanced-determinism` (bevy_math → libm), a 1-ULP
drift of 3–4 px of 230,400 at ±1 LSB, alpha identical, `director
verify` SSIM 1.000000 / mean abs 0.0000 on all three (verified
independently on merged master against a no-libm binary that
reproduces the old pins exactly). Perceptually identical; the
old pins are recorded in the re-pin commit message.

| Mechanism | Example | Pinned frame | Raw-pixel SHA-256 |
| --- | --- | --- | --- |
| `style.pbr` | scenes/orbit.toml (pbr, 1f) | frame 0 | `4c1a8334f28e6aed5bab6f848333dab4c562f182c3acb035931928b4bba6f515` |
| `style.toon` | scenes/orbit.toml (toon, 1f) | frame 0 | `a2edcd38e91f14aa8e01d86bd71d0771a76e767b960e6bdb36066f6307e68b09` |
| `style.flat` | scenes/orbit.toml (flat, 1f) | frame 0 | `21a999837dbf2b0f4bc0687ef168c7027b4df7255921e395c304f8b93f37393d` |
| `style.wire` | scenes/orbit.toml (wire, 1f) | frame 0 | `1bff6ed7181b5504aa29122a916a2799097e85e417f4a312540fb1019d7d3f09` |
| `style-params.toon` | scenes/spec-toon-defaults.toml (toon, 1f) | frame 0 | `a2edcd38e91f14aa8e01d86bd71d0771a76e767b960e6bdb36066f6307e68b09` |
| `style-params.flat` | scenes/spec-flat-defaults.toml (flat, 1f) | frame 0 | `21a999837dbf2b0f4bc0687ef168c7027b4df7255921e395c304f8b93f37393d` |
| `outline.shell` | scenes/outline.toml (toon, 1f) | frame 0 | `0c4d274df97a33e65ea39a3d90756a777fc4926f90d44bebc6b765518750d20d` |
| `light.point` | scenes/pointlight.toml (pbr, 1f) | frame 0 | `dda89b6ef1df8f8cbc98fde87f7c96f798b2d73f879c3bcf61b824b179ab3394` |
| `light.directional` | scenes/directional.toml (pbr, 1f) | frame 0 | `e39dcd79d9a36000ce0c0ae2ef07c0a59fcb24f0b76f1f9cb00a11f82ea3955f` |
| `light.key-direction` | scenes/meadow.toml (toon, 1f) | frame 0 | `2f4fd9201236474fa159c106f25cecb8f5953c4b472efbba723a29c3182dd02e` |
| `light.shadows` | scenes/shadow-dir.toml (pbr, 1f) | frame 0 | `f6358ed24d5184743101463f58749010f0db90299624a3e247ade2a3c6adc0cb` |
| `light.point-shadows` | scenes/shadow-point.toml (toon, 1f) | frame 0 | `6105c65fedcf17aecef12b9c8f29c4d3bbc7c3c62a131ca36c4e2f151eeeda07` |
| `light.csm` | scenes/csm-forest.toml (pbr, 1f) | frame 0 | `29147322b5d3b0b0f5dadc988372a23c0f8806297e55befbbb65c740af85b82d` |
| `fog.distance` | scenes/fog-glow.toml (pbr, 1f) | frame 0 | `db7a52fc10732227a577cf6da0b404862b50a9dc8c02a55324e748e80a895ed8` |
| `fog.inscattering` | scenes/fog-glow-dir.toml (pbr, 1f) | frame 0 | `59f64e8fff864125d10b67ed8eba2ef824437ff4bc3ee4737666f49c6705a63b` |
| `environment.preset` | scenes/forest.toml (pbr, 1f) | frame 0 | `7d215950906c2843a2a230576de91af1713c41db7040b53148059a3a489944b5` |
| `environment.ambient` | scenes/meadow.toml (toon, 1f) | frame 0 | `2f4fd9201236474fa159c106f25cecb8f5953c4b472efbba723a29c3182dd02e` |
| `gi.sky` | scenes/gi-sky.toml (pbr, 1f) | frame 0 | `1609d1de84d2d460e5d6df4ca0bdeddcc049a55e34ced338ee54351daa331bca` |
| `timeline.tracks` | scenes/orbit.toml (pbr, 1f) | frame 0 | `4c1a8334f28e6aed5bab6f848333dab4c562f182c3acb035931928b4bba6f515` |
| `timeline.cuts` | scenes/orbit.toml (pbr, 25f) | frame 24 | `1cf4346f7c9636fdae45306493007afb75e8535f2b2b826956157d9cf47219a8` |
| `kit.procedural` | scenes/meadow.toml (pbr, 1f) | frame 0 | `db7a52fc10732227a577cf6da0b404862b50a9dc8c02a55324e748e80a895ed8` |
| `kit.instancing` | scenes/forest.toml (pbr, 1f) | frame 0 | `7d215950906c2843a2a230576de91af1713c41db7040b53148059a3a489944b5` |
| `gltf.load-gate` | scenes/gltf-box.toml (pbr, 1f) | frame 0 | `1edb6984f7a9140fd8ebc6438abeba9940a5dae1fe7875f493d7d25af2b7b4ae` |
| `gltf.rematerialize` | scenes/gltf-boombox-toon.toml (toon, 1f) | frame 0 | `eaa3d07225826210947f10c523f7bab580ef8a1bb364d7fa08266517e27341b7` |
| `gltf.animation` | scenes/gltf-fox.toml (pbr, 1f) | frame 0 | `44b36f8d1f8280567a34a36df50f1da20f57cd163cbe771941f9006c0e3bdbfe` |
| `animation.skeletal` | scenes/anim-fox-walk.toml (pbr, 6f) | frame 5 | `76a078024e78ed8dea3ab086897e836cffbef86c9bea924f20004d98107eb105` |
| `animation.blending` | scenes/anim-fox-blend.toml (pbr, 6f) | frame 5 | `f9733b82b3d4148a290fc3a508260a3388051717a33ca23cfe2a851c18c75670` |
| `animation.ik-two-bone` | scenes/anim-ik-two-bone.toml (pbr, 6f) | frame 5 | `2c70d0c0d5aa757dcd239642e077586a7e54282a0edf09027de19f5648428c44` |
| `animation.ik-fabrik` | scenes/anim-ik-fabrik.toml (pbr, 6f) | frame 5 | `28357711d5e279b00ffcb4d931633e8753608289ce9a5b81b5cefc7a99b6e5e4` |
| `post.tonemapping` | scenes/post-tonemap.toml (pbr, 1f) | frame 0 | `8b8efca405e1b32b51b0479ebf8770b0c80731485f4b3d134021ccd955f98bf7` |
| `post.bloom` | scenes/post-bloom.toml (pbr, 1f) | frame 0 | `2e33de1a899f6d0b1068c83a0020aa3c4793cffbc005ca6fe196a8c30a19e9ae` |
| `post.vignette` | scenes/post-vignette.toml (pbr, 1f) | frame 0 | `8036a28a1ee73e015c54786b7ce023eb86e3cf3357a538f87ef9b30dcc28a821` |
| `post.chromatic-aberration` | scenes/post-chromatic-aberration.toml (pbr, 1f) | frame 0 | `b04c60e3b65c22dcac9ba6dfbc738e42dd45843b2c9a45e799686a5e68f4be02` |
| `post.film-grain` | scenes/post-film-grain.toml (pbr, 1f) | frame 0 | `40a9d995817a6670143f1a7dd0d997f681b3b07db9b72e359a0d23ff8e2e0e4e` |
| `post.auto-exposure` | scenes/post-auto-exposure.toml (pbr, 1f) | frame 0 | `59bd1f4b004c73a2f48ed0c9f4b15074ca297bb56c7d09487bf54f6f8978bca7` |
| `post.halftone` | scenes/post-halftone.toml (toon, 1f) | frame 0 | `c6e91aaa58192ed3ab4f3da115adad6f9682613e39f68beb0daac269274c245b` |
| `determinism.render-twice` | scenes/orbit.toml (pbr, 6f) | frame 0 | `(render twice, must agree)` |
| `trust.perceptual-verify` | scenes/orbit.toml (pbr, 1f) | frame 0 | `(no pin — verified by `director verify` exit code; see §15)` |
| `trust.render-manifest` | scenes/orbit.toml (pbr, 1f) | frame 0 | `(no pin — verified by `director verify-manifest` exit code; see §15)` |
| `scene.top-level` | scenes/grammar-minimal.toml (pbr, 1f) | frame 0 | `f17c26d47b72674271e80c30a13662a8360f686485714c600d0145b0cf570758` |
| `scene.entity-shape` | scenes/grammar-entity.toml (toon, 1f) | frame 0 | `ffa58eb0d46dc3b4f475ce6d4ed48e157aac1b0b0b3a24967241718ca0c87f9f` |
| `scene.entity-kit` | scenes/grammar-kit.toml (pbr, 1f) | frame 0 | `eb8c9c8daa9a5915d01be37ee4da11360fa53dc8ab891d7c7a1526c0ac0d486a` |
| `scene.entity-model` | scenes/grammar-model.toml (pbr, 1f) | frame 0 | `cfe3be7fcf77b483e511477b2c59e52c533cb781194746c831cda982afecd260` |
| `scene.camera` | scenes/grammar-camera.toml (pbr, 1f) | frame 0 | `403c4946da08f656262c7261d3b1f752026e23520d8a5a99e11c35f3f123c13b` |
| `scene.tracks` | scenes/grammar-tracks.toml (toon, 25f) | frame 24 | `5ba96106b1fe99d54eb39fe3e3179ec0daf93460c64b92d44e1c53d2f0dc8505` |
| `scene.errors` | scenes/grammar-minimal.toml (pbr, 1f) | frame 0 | `f17c26d47b72674271e80c30a13662a8360f686485714c600d0145b0cf570758` |
| `ao.ssao` | scenes/ao-orbit.toml (pbr, 1f) | frame 0 | `d0f1029016848920afed7640c3d256db5c2575f843d19d5579438bdae3d2ba6b` |
| `ao.ssao-toon` | scenes/ao-orbit.toml (toon, 1f) | frame 0 | `4882e70c6cae34b0764d9854aa119f17ea5a52de842158bdad28d7c05dba3b3c` |
| `ao.ssao-flat` | scenes/ao-orbit.toml (flat, 1f) | frame 0 | `180d86cc603f637be7df9d32d6a3766d7b0820a5c60fbfa433b9a30ad4dcecd3` |
| `material.noise` | scenes/material-noise.toml (pbr, 1f) | frame 0 | `3e3361853fd3083c0ba03b07892aa12c333d59783387c188d7393449f7833a3a` |
| `material.normal-map` | scenes/material-normal.toml (pbr, 1f) | frame 0 | `35792fd5b138b3deb1c7384222a1041f37eaa382be1e0f899137ae2ea6286b8f` |
| `material.roughness-metalness` | scenes/material-rough-metal.toml (pbr, 1f) | frame 0 | `dbeab73200bec7c0c31ef514bd075362c13957ec2df465470ec5f179bc1e188e` |
| `volumetrics.fog` | scenes/volumetrics.toml (pbr, 1f) | frame 0 | `5a3aebce65be2d20f1b0d342ba4d4208d8e1dd822253fe092eb0ecf02e690b44` |
| `dof.gaussian` | scenes/dof.toml (pbr, 1f) | frame 0 | `d945774b81e0e34cf8180f6d4a963a4f3bdb365efba055d7cd59c729dc722cec` |
| `motion-blur` | scenes/motion-blur.toml (pbr, 13f) | frame 12 | `982f35e8fed7d4fca3ed6a5364857fcf0a5655ee944e570a2f36878d90fd2c07` |
| `motion-blur.determinism` | scenes/motion-blur.toml (pbr, 13f) | frame 12 | `(render twice, must agree)` |
| `aa.msaa` | scenes/aa-msaa-off.toml (pbr, 1f) | frame 0 | `c7176599fa7765dc9b4f15b6c9f686aa43f56e1edf509120e65689c387bf3b2a` |
| `aa.fxaa` | scenes/aa-fxaa.toml (pbr, 1f) | frame 0 | `af12c002a54507b71aa3e58d301ed177ad7482f8fae28a05c4033bb2ed0a2ee7` |
| `material.sss` | scenes/sss-leaf.toml (pbr, 1f) | frame 0 | `8959dac511e4e4f5e8a59a6af106497bf8b9fb2ae599705074b8dc99659a8cac` |
| `decal.forward` | scenes/decal-stain.toml (pbr, 1f) | frame 0 | `dad2021754014b97e776cebf5212d9f64810e2d5e64f5d9dea6b291d485771e0` |
| `culling.occlusion` | scenes/culling-film.toml (pbr, 1f) | frame 0 | `185a1afa27a494e08b9113a6af17f397ef6f26f08cf284577405585a00ed8c98` |
| `reflections.ssr` | scenes/reflections-ssr.toml (pbr, 1f) | frame 0 | `6cdf8ee1c0c30b5b70ee5fc723e3ca8665203cf1ab231afa461e4dc0a5e0666f` |
| `reflections.probe` | scenes/reflections-probe.toml (pbr, 1f) | frame 0 | `f559dd98d1a867e0e5b5d77fde3cddc99311af634e424a45dcd02016e0f0c2f2` |
| `transparency.refraction` | scenes/glass.toml (pbr, 1f) | frame 0 | `aef629b23b7870a3fcc854c84d057a893ec16a7a77273ad65ae406791f40314a` |
| `water.surface` | scenes/water.toml (pbr, 12f) | frame 0 | `faa5d4662be45afcc30265f12039267bf3680c71ebddd32ab1989ebf3fac4eb2` |
| `sky.procedural` | scenes/sky.toml (pbr, 1f) | frame 0 | `c21e63f23d7637a7f2a98a3a4793c672b0aacd79b66392ae0e349a4f1cfaafdf` |
| `particles.cpu` | scenes/particles-rain.toml (pbr, 13f) | frame 12 | `59ca46ad59f2af72fa12bc58580750d1abff7125b19bc1f79863d59f8adc3b36` |
| `particles.speedlines` | scenes/particles-speedlines.toml (toon, 13f) | frame 12 | `5fb7829f5a71b5659e697506dfb6aab68aaa74245885dc930d194359bba10094` |
| `terrain.heightmap` | scenes/terrain-heightmap.toml (pbr, 1f) | frame 0 | `b3266c0f563770e6737433e63dc1ce2da5303dc2b4082cb3f789a0ce1e51d29a` |
Regenerated from `mechanisms.toml` (loop 8). Do not hand-edit: re-run the generator, or the check script will catch the drift only if the registry itself is right — the table here is a convenience copy; the registry is the authority.

## 8. Ambient occlusion (`[ao]`, loop 9)

Bevy 0.20.1's screen-space ambient occlusion, as a first-class,
scene-configurable mechanism (`ao.ssao` in the registry). It is
Bevy's `ScreenSpaceAmbientOcclusion` component (VBAO / XeGTAO —
`bevy_pbr/src/ssao/` in the local registry source); the plugin is
already added by Bevy's `PbrPlugin`, so the engine only puts the
component on the camera. No Cargo change, no new plugin, no new
material type.

```toml
[ao]
enabled = true       # optional, default true when the table is present
quality = "high"     # optional: low | medium | high | ultra (default "high")
radius = 0.7285      # optional, must be finite and > 0 (default 0.7285)
thickness = 0.25     # optional, must be finite and >= 0 (default 0.25)
```

### 8.1 Which styles it applies to

| Style | How AO reaches the picture |
| --- | --- |
| `pbr` | Natively: Bevy's `pbr_fragment.wesl` multiplies its INDIRECT diffuse (irradiance volume, environment map, ambient light) by the SSAO factor, and its indirect specular by the specular-occlusion formula. Direct light (point / directional) is NOT occluded — that is Bevy's rule, stated in the component docs ("SSAO does not apply to direct lighting"). |
| `toon` | The custom shader samples the SAME SSAO texture PBR samples (group 0 binding 17, `SCREEN_SPACE_AMBIENT_OCCLUSION` view-key def) and multiplies its diffuse color by Bevy's `ssao_multibounce` factor — the same texture, the same function. One deliberate difference from PBR: the cel bands have no direct/indirect split, so the factor applies to the whole band color (and to the scene-ambient addition, which PBR also occludes). Specular band, fresnel rim, and emissive terms are NOT occluded. The sun disc survives: its emissive mix replaces the occluded color with the unlit base color at emissive 1.0. |
| `flat` | Same as toon: the same texture and the same `ssao_multibounce` factor multiply the whole diffuse color (ambient floor + Lambert — flat's `light` factor has no direct/indirect split either). The sampled emissive term is NOT occluded. |
| `wire` | Does not apply. A `[ao]` table on a `wire` scene is a hard error (same idiom as `[outline]` on a non-toon scene): the wire look is unlit triangle edges with no diffuse term for AO to darken. |

The outline shells are unlit `StandardMaterial`, so SSAO never
darkens them. glTF models get AO through whichever material they
render with (PBR natively; toon/flat through the re-materialed
custom materials).

### 8.2 The knobs

| Knob | Default | Range | Effect |
| --- | --- | --- | --- |
| `enabled` | `true` (when the table is present) | bool | Master switch. `false` (or no `[ao]` table at all) inserts nothing and renders byte-identical to before. |
| `quality` | `"high"` | `low` \| `medium` \| `high` \| `ultra` | Bevy's `ScreenSpaceAmbientOcclusionQualityLevel`: Low 4 spp (1 slice × 2×2), Medium 8 spp, High 18 spp, Ultra 54 spp. Higher = less noise, slower. |
| `radius` | `0.7285` | finite, `> 0` | Maximum sample distance, in view-space units (Bevy's `DEFAULT_SSAO_RADIUS` = 0.5 × 1.457). Larger = broader occlusion, more haloing and noise. |
| `thickness` | `0.25` | finite, `>= 0` | Constant estimated object thickness, in view-space units: how far behind an object a ray must be to pass behind it. |

There is NO strength/intensity knob: Bevy 0.20.1's component
exposes only `quality_level`, `radius`, and
`constant_object_thickness` — no strength field exists to expose,
so the engine does not invent one. `radius` is the breadth
control.

All ranges are hard errors naming the knob and the rule; an
unknown key in `[ao]` is a hard error naming the key
(`deny_unknown_fields`, like `[style-params]` and
`[environment]`). Bevy's `Custom` quality level (explicit slice /
sample counts) is deliberately not a scene knob: it is a tuning
escape hatch, not a look.

### 8.3 The MSAA switch (read this before comparing hashes)

Enabling AO also switches the camera to `Msaa::Off`. Bevy
requires it: SSAO's extract (`ssao/mod.rs`,
`extract_ssao_settings`) skips any camera whose MSAA is not off,
logging "SSAO is being used which requires Msaa::Off", and every
Director camera otherwise carries Bevy's default MSAA 4x
(`register_required_components::<Camera, Msaa>` in Bevy's camera
plugin). The component's `#[require]` auto-inserts the
`DepthPrepass` + `NormalPrepass` the SSAO compute passes read —
no other camera change.

Consequence: an AO pin differs from the same scene's no-AO pin by
SSAO **plus** the MSAA switch together. The SSAO-only
contribution is isolated by the radius probes
(same `Msaa::Off` in both renders,
different `radius` → different hashes, so the difference is SSAO
alone. Do not "correct" an AO pin by re-rendering with MSAA — the
MSAA switch is part of the mechanism.

### 8.4 Determinism

Repeat renders are 100% identical (verified: render-twice on the
AO example scenes, and a moved-knob re-render). Why it holds,
verified against the local Bevy 0.20.1 source rather than assumed:

- The SSAO shader's noise comes from a fixed 64×64 Hilbert LUT
  (`load_noise` in `ssao.wesl`: `textureLoad(hilbert_index_lut,
  pixel_coordinates % 64, 0)`). The only frame-dependent term —
  `index += 288u * (globals.frame_count % 64u)` plus the R2
  sequence — sits inside the `@if(TEMPORAL_JITTER)` branch, and
  that def is set only when the camera carries `TemporalJitter`
  (i.e. TAA). This engine never adds `TemporalAntiAliasing` /
  `TemporalJitter`, so the branch is off and the noise is a pure
  function of pixel position.
- The spatial denoiser (`spatial_denoise.wesl`) takes no frame
  input at all — a fixed 3×3 bilateral filter over the noisy
  texture and the depth-difference texture.
- The SSAO texture is therefore a pure function of the frame's
  depth + normal prepasses, which are themselves deterministic.

### 8.5 Worked example

Start from orbit in PBR (pinned: `style.pbr`). You want the cube
to sit on the ground instead of floating on it — darken the
contact ring where the cube meets the disc:

```toml
# copy of scenes/orbit.toml, plus:
[ao]
enabled = true
```

Render 1 frame and compare with the `style.pbr` pin: the hash
MUST differ (you changed the picture — and the camera is now
`Msaa::Off`, see §8.3), and `check_determinism` on the new scene
MUST pass. If the hash did not change, check that the scene file
really contains the `[ao]` table (a typo'd key is a hard error,
not a silent ignore — so a silent no-change means the table is
absent, not misspelled). The same scene renders in toon and flat
with the `[ao]` table unchanged (registry entries `ao.ssao-toon`
and `ao.ssao-flat` pin those); in `wire` the same table is a hard
error.

### 8.6 Known limits

- **PBR occludes indirect light only.** In a scene lit almost
  entirely by direct light with a dim ambient, the PBR effect is
  small (the contact ring darkens; sunlit faces do not move). The
  toon/flat shaders deliberately occlude the whole diffuse term
  instead (§8.1) — that is a stylization choice, not a bug.
- **No strength knob** (§8.2). If a scene needs weaker AO, lower
  the `radius` (narrower occlusion) or the `quality` (noisier,
  weaker-looking) — there is no intensity slider to turn down.
- **AO costs a prepass + three compute passes per frame** (depth
  preprocess, SSAO, spatial denoise) at the render resolution, on
  lavapipe as on a GPU. The `[ao]` table is off by default, so
  scenes that do not ask for it pay nothing.
## 9. Volumetric fog / light shafts (`[volumetrics]`, loop 9)

Volumetric fog is Bevy's raymarched fog (`bevy_light::VolumetricFog`
on the camera + one `bevy_light::FogVolume` box), exposed as the
`[volumetrics]` table plus a `volumetric = true` key on a directional
`[[light]]`. It is the fog that has *volume*: a light shining through
it draws visible shafts (god rays) where geometry shadows it, and
the air inside the box gains a luminous haze. It is a different
mechanism from distance fog (§3.5, §7.4) — see "Composing with
distance fog" below — and it is style-agnostic: the pass runs after
the main pass and before early post-processing, compositing onto the
finished frame, so shafts appear in pbr, toon and flat alike with no
per-style shader work (unlike `DistanceFog`, which each shader
samples itself).

### 9.1 Grammar

```toml
[volumetrics]
enabled = true            # optional master switch, default true
density = 0.1             # optional, default 0.1; finite and >= 0
color = [255, 255, 255]   # optional fog color, sRGB, default white
absorption = 0.3          # optional, default 0.3; finite and >= 0
scattering = 0.3          # optional, default 0.3; finite and >= 0
scattering_asymmetry = 0.5 # optional Henyey-Greenstein g, default 0.5;
                          # finite and in (-1, 1)
light_tint = [255, 255, 255] # optional, sRGB, default white
light_intensity = 1.0     # optional, default 1.0; finite and >= 0
ambient_color = [255, 255, 255] # optional, sRGB, default white
ambient_intensity = 0.1   # optional, default 0.1; finite and >= 0
step_count = 64           # optional raymarch steps, default 64; >= 1
jitter = 1.0              # optional march dither, a fraction of one
                          # step in (0, 1]; absent = none (WP-J3, §9.8)
center = [0.0, 2.0, 0.0]  # optional box centre [x, y, z], default [0, 2, 0]
size = [30.0, 8.0, 30.0]  # optional box size [x, y, z] in metres,
                          # default [30, 8, 30]; each side finite and > 0

[[light]]
kind = "directional"
direction = [0.2, -0.25, 0.94]
intensity = 400.0
shadows = true            # required by volumetric = true
volumetric = true         # optional, default false: this light is a
                          # VolumetricLight that scatters in the volume
```

Every `[volumetrics]` field is optional and defaults independently
to Bevy's `FogVolume` / `VolumetricFog` defaults. Unknown keys are a
hard error (`deny_unknown_fields` — the same strictness as
`[environment]`); every range above is a hard error naming the knob
and the rule. The table is another option table alongside
`[style-params]`, `[outline]`, `[post]` and `[gi]` (see §7.5); this
section is its grammar.

The volume is a unit cube positioned by `center` and scaled by
`size`: `center` is the box centre in world space, `size` its size
in metres. The defaults ([0, 2, 0] / [30, 8, 30]) cover a meadow
scene out to the treeline. Only what is inside the box gets the
volumetric treatment; rays that miss the box return nothing, and
rays are clipped at the first opaque surface (the depth buffer
bounds the march), so fog never bleeds through solid ground.

### 9.2 The light: what makes a shaft

A shaft needs three things, and the loader enforces all of them —
there is no configuration in which the table is present but silently
does nothing:

1. **An enabled `[volumetrics]` table** (`enabled` defaults to
   `true`; `enabled = false` is the off switch — the table parses
   and is otherwise inert, and since WP-G it also switches off every
   light's `volumetric = true`, so a shared light fragment with
   volumetric lights can be included by a scene without fog).
2. **A directional light with `volumetric = true`** (which inserts
   Bevy's `VolumetricLight` on it). The light must also have
   `shadows = true` on the same light: Bevy samples the light's
   shadow map at every march step to decide whether that sample is
   in light, and without a shadow map there is nothing to carve a
   shaft out of. `volumetric = true` without `shadows = true` is a
   hard error naming the rule.
3. **Geometry between the light and the camera** to cast the
   shadows the shafts are cut from. In the example scene the low
   sun shines through the treeline toward the camera, so the trees'
   shadows become the dark columns between the shafts.

Two more hard errors close the no-op cases (the engine idiom — a
silent no-op is a bug, not a default):

- An enabled table with **no** `volumetric = true` light is a hard
  error. This is not pedantry: Bevy's own extract gate
  (`extract_volumetric_fog` in bevy_pbr 0.20.1, verified against the
  local source) strips the entire volumetric pass — removing
  `VolumetricFog` from the view and `FogVolume` from the render
  world — when the scene has zero `VolumetricLight` entities, so the
  table would render exactly like no table.
- A `volumetric = true` light with **no enabled table** is a hard
  error for the mirror reason: the marker does nothing without the
  volume.

`volumetric = true` is also valid on a point light (its shadow
cubemap carves the shafts) — see "Volumetric point lights and density
noise" at the end of this file. Volumetric spot lights work too — see "Volumetric spot lights" at the end of this file.

### 9.3 The knobs, and what they do to the picture

- **`density`** (`FogVolume.density_factor`) is the thickness: how
  much light each march step absorbs and scatters. `0.0` makes the
  volume contribute nothing visible (the pass still runs;
  `enabled = false` is the real off switch). No upper bound — a
  denser fog than any preset is a legitimate aesthetic choice.
- **`color`** (`fog_color`) tints the scattered light; **`light_tint`**
  and **`light_intensity`** are Bevy's nonphysical multipliers on it
  (tint first, then intensity).
- **`absorption` / `scattering`** split each step's extinction into
  light swallowed vs light scattered. Raising both darkens the
  background seen through the box (Beer's law) and brightens the
  shafts.
- **`scattering_asymmetry`** is the Henyey-Greenstein `g`. Higher
  `g` concentrates scattering forward, so shafts flare as the camera
  turns toward the light source and fade as it turns away. Bevy's
  default is 0.5 (its doc comment says 0.8; the `Default` impl is
  authoritative, and 0.5 is what this engine defaults to). The
  allowed range is (-1, 1) exclusive: |g| >= 1 makes the phase
  denominator hit zero at exact alignment (NaN).
- **`ambient_color` / `ambient_intensity`** (`VolumetricFog`) are the
  ambient veil inside the box — light that is there without any
  directional light. Set `ambient_intensity = 0` to see only the
  shafts, with no veil.
- **`step_count`** is the raymarch steps per pixel (default 64).
  More steps = less banding, slower render. The step count is fixed
  per scene, never adaptive.
- **`center` / `size`** place the box. A box that does not intersect
  the view changes nothing visible (rays miss it) — that is a scene
  authoring fact, not an error: the loader cannot know where the
  camera looks.

### 9.4 Determinism

Repeat renders are bit-identical, by construction:

- **Uniform density.** No density texture is ever attached, so the
  density field is a fixed function of the TOML parameters. A
  textured density field (Bevy supports a 3D voxel texture with a
  scrollable offset) would be a later mechanism, and would need a
  fixed generated texture — never a per-run one.
- **Jitter pinned to 0.0.** Bevy offsets each ray by interleaved
  gradient noise scaled by `VolumetricFog.jitter` (which also varies
  with the frame counter). The default is already 0.0; the spawn
  code pins it explicitly so determinism is a property of this code,
  not of a default.
- **Fixed step count, fixed shadow maps.** The march and the shadow
  fetch are pure functions of the scene; shadow-map determinism is
  already pinned by the shadow scenes (`light.shadows`).

Repeat renders of the example scene agree (rendered twice,
hashes compared frame by frame); the registry entry `volumetrics.fog`
pins its frame-0 hash.

### 9.5 Composing with distance fog

Both fogs may be on at once, and they **stack — neither wins**:

- **Distance fog** (`[environment]` density / `fog_density`) hazes
  every surface by depth, in-shader, everywhere in the frame. It
  has no volume and no shafts.
- **Volumetric fog** raymarches only inside its box and adds
  extinction + inscattered light (the shafts) on top of the
  finished frame, after distance fog has already hazed the surfaces.

So a scene with volumetrics but no distance fog (e.g. preset `day`,
density 0) still shows shafts inside the box; a scene with distance
fog but no volumetrics has haze but no shafts. The example scene
`scenes/volumetrics.toml` has both on (sunset preset, 0.008 —
light): the treeline fades slightly by distance, and the shafts cut
through the haze inside the box. A heavier composition was verified
in tuning (foggy preset, 0.06, + volumetrics: frame 0 `4ba6a263…`
vs control `c89d7c2e…`) — the dense fog darkened the whole frame and
hid the beam, which is why the shipped example uses the lighter
sunset preset. Its control, `scenes/volumetrics-off.toml`,
is byte-identical except the volumetric pass (table deleted,
`volumetric = true` removed — both must go together) and shows the
same haze with no shafts; the frame-0 hash delta between the two is
the pure volumetric effect.

### 9.6 Known limits

- **Further boxes** come from `[[volumetrics.volumes]]` (§9.7, WP-I5).
  They share the table's view-level knobs (`step_count`, ambient,
  jitter) and have no density noise.
- **Density texture:** optional seeded, scrolling noise
  (`[volumetrics.density_noise]`, see the end of this file).
- **Point lights:** `volumetric = true` works on them too (see §9.2).
- **The box must intersect the view.** A misplaced box is silently
  invisible — the loader cannot know the camera frustum.
- **`fog_directional_light_color` (distance-fog inscattering) and
  volumetrics are independent terms.** The first tints distance fog
  where the view aligns with a directional light; the second
  raymarches shafts. They do not interact.

### 9.7 More than one fog box (`[[volumetrics.volumes]]`, WP-I5)

Bevy renders every `FogVolume` entity a view sees: the volumetric fog
node loops over the view's fog volumes and runs one ray-march pass per
volume, each blended over the previous result
(`vendor/bevy_pbr/src/volumetric_fog/render.rs:338`, built per view at
`:653-706`). The main `[volumetrics]` box stays as it is; each
`[[volumetrics.volumes]]` entry spawns one more `FogVolume` with its own
transform and per-volume fields:

```toml
[volumetrics]
density = 0.04             # the main box, as before

[[volumetrics.volumes]]
center = [2.0, 1.0, -3.0]  # required, box centre [x, y, z]
size = [1.5, 2.0, 1.5]     # required, metres, each side finite and > 0
density = 0.6              # FogVolume.density_factor, default 0.1, >= 0
color = [120, 140, 255]    # fog_color, sRGB, default white
absorption = 0.3           # default 0.3, >= 0
scattering = 0.3           # default 0.3, >= 0
scattering_asymmetry = 0.5 # default 0.5, in (-1, 1)
light_tint = [255, 255, 255] # default white
light_intensity = 1.0      # default 1, >= 0
```

The defaults are Bevy's `FogVolume::default()` values. At most 8 boxes
(each one is another fog pass per camera). Unknown keys, a missing
`center` or `size`, a non-positive side and every range above are hard
errors naming the entry (`#<index>`) and the rule. The boxes are
spawned after the main box in file order, so the blend order is fixed.
They have no density noise (the noise texture belongs to the main box).
With `enabled = false` the whole table, boxes included, is off (the
table's existing switch). A reflector with `volumetrics = true` mirrors
every box. Scenes: `scenes/volumetrics-volumes.toml` (a dense blue box
beside the main shaft; control `-off` without the array),
`scenes/volumetrics-volumes-neg.toml` (a zero side). Registry:
`volumetrics.volumes`.

## 10. Materials and procedural textures (loop 9, Engineer C)

One `[entity.material]` table per entity turns a flat-color surface
into a textured one. The textures are procedural — generated in code
from a seed, no binary image files are shipped — so the repo stays
small and every texture is a pure function of its parameters. The
registry mirrors this section as three `material.*` entries
(`material.noise`, `material.normal-map`,
`material.roughness-metalness`); if the two disagree, the registry
wins.

### 10.1 The table

`[entity.material]` is a subtable of an `[[entity]]` entry (shape or
kit; see §10.5 for what it does on each form):

```toml
[[entity]]
name = "rock"
shape = "sphere"
size = [1.0]
position = [0.0, 1.0, 0.0]
color = [150, 140, 130]

[entity.material]
noise_seed = 42           # integer, default 0
noise_scale = 4           # integer cells across the texture, 1..=32
noise_octaves = 3         # integer fBm octaves, 1..=8
albedo_noise = 0.6        # 0..=1, 0 = off
normal_strength = 1.5     # 0..=4, 0 = off (PBR only)
roughness_map = true      # noise drives roughness (PBR only)
metalness_map = true      # noise drives metalness (PBR only)
roughness = 0.35          # optional scalar, 0..=1 (PBR only)
metalness = 0.0           # optional scalar, 0..=1 (PBR only)
```

Every field is optional; each defaults independently. The table is
`deny_unknown_fields` (like `[style-params]`): a typo'd knob is a
hard error naming the key. Ranges are hard errors naming the entity,
the knob, and the rule. Absent = the flat-color material every
existing scene has — a scene without the table renders bit-for-bit as
before, and a table that sets nothing (all defaults) does too.

### 10.2 The noise

The one heightfield behind all three maps is a value-noise fBm:

- **Lattice:** integer-hash lattice values in [0, 1) (SplitMix-style
  mixing of the lattice coordinates and the seed), smoothstep
  interpolation. No wall clock, no unseeded randomness, no trig, no
  platform-dependent libm calls — the same
  (`noise_seed`, `noise_scale`, `noise_octaves`) rebuilds the same
  bytes on every run.
- **Tiling:** the lattice wraps modulo `noise_scale`, so the texture
  tiles seamlessly. That is why `noise_scale` is an INTEGER cell
  count (1..=32): a fractional scale cannot wrap a lattice exactly,
  and a silently rounded scale would be a knob that sometimes changes
  nothing. (Writing `noise_scale = 4.0` is a TOML type error naming
  the field, not a silent rounding.)
- **Octaves:** `noise_octaves` (1..=8, default 3) fBm octaves,
  frequency doubling and amplitude halving per octave, each octave on
  its own seed stream (else every octave would be the same field at a
  different frequency) and its own lattice period (`scale * 2^k`, so
  every octave tiles too).
- **Resolution:** 256×256 for every generated texture. Fixed, not a
  knob — fine enough that a noise bump reads on a 640×360 frame, small
  enough that generation is instant (65k texels).
- **Sharing:** textures are cached by their exact parameters, so two
  entities sharing a material share one `Image` asset (same handle,
  one upload); different parameters never collide.
- **Inert parameters:** `noise_seed` / `noise_scale` /
  `noise_octaves` alone do nothing — they only matter when a map is
  on. A table that sets only them renders byte-identical to no table.

### 10.3 The three maps

All three are encodings of the one heightfield:

| Knob | Map | Encoding |
| --- | --- | --- |
| `albedo_noise` (0..=1) | albedo | Grayscale sRGB texture, texel `1 - s + s * noise`. Multiplies the base color in the shader, so it darkens the surface variably and never brightens past the base color. |
| `normal_strength` (0..=4) | normal | Sobel central differences of the heightfield (wrapped, so the gradient tiles too), encoded as `normalize(-gx*s, -gy*s, 1)` in tangent space (glTF/OpenGL convention: green encodes the −v slope). The gradient is measured in CELL space, so strength 1.0 is "as generated" regardless of the cell count. Linear format (data, not color). |
| `roughness_map` / `metalness_map` (bool) | metallic-roughness | Bevy's channel layout: G = roughness, B = metalness (R unused, A opaque). Roughness is the noise remapped to [0.05, 0.95] (never exactly 0 or 1); metalness is the noise in [0, 1]. An UNMAPPED channel is 1.0, the pass-through, so the scalar still controls that channel alone. Linear format. |

### 10.4 What each style does with a material

| Style | Albedo noise | Normal map | Roughness / metalness |
| --- | --- | --- | --- |
| `pbr` | base-color texture | normal map (tangents generated at spawn) | metallic-roughness texture + scalars |
| `toon` | base-color texture (all three cel bands are multiplied by the sampled texel — the noise survives cel quantization exactly like a glTF texture does) | — (no normal model in the cel shader) | — (no roughness/metalness model) |
| `flat` | base-color texture (the faceted color is multiplied by the sampled texel) | — | — |
| `wire` | hard error | hard error | hard error |

The toon/flat limitation is a property of the shaders, not a
silent drop: the normal / roughness / metalness maps have no meaning
in a 3-band cel shader or a faceted Lambert shader, so they are
documented as PBR-only rather than faked. A scene that needs them
visibly is a PBR scene. A `[entity.material]` table on a wire scene
is a parse-time hard error (same idiom as `[outline]` on a non-toon
scene: a table that can do nothing is an error, not an ignore).

**Scalar / map interaction (PBR, Bevy's rule):** the
metallic-roughness texture MULTIPLIES the scalar. When a map is on
and the author did NOT set the scalar, the scalar is reset to 1.0
first — otherwise the default 0.5 roughness would halve the texture
and the default 0.0 metallic would zero the metalness map (a silent
no-op). When the author DID set the scalar, it multiplies the
texture. `roughness` / `metalness` with no map are plain scalars on
`StandardMaterial::from(Color)` (roughness 0.5, metallic 0.0).

**Tangents:** the PBR shader only applies a normal map when
`VERTEX_TANGENTS` is set, and Bevy primitives ship positions +
normals + UVs but no tangents. The engine generates them at spawn
(mikktspace, deterministic) — only for entities with a normal map,
so every other mesh is untouched and its render is bit-identical.
All four shapes carry indices + UVs + normals, so generation
succeeds for all of them; a failure panics naming the entity and the
shape (the glTF load-gate precedent), never a silent untextured
render.

### 10.5 Which entity forms take a material

- **Shapes:** every `[[entity]]` with `shape`. Instanced copies
  (`count > 1`) share the `[[entity]]` value — and the generated
  texture handles, via the cache.
- **Kit:** the `[[entity]]` value is copied onto every part of the
  assembly (a noisy tree gets noisy bark and foliage alike — the
  material is per-entity, not per-part).
- **glTF models:** hard error for the procedural keys. Materials come
  from the `.glb`, including its own textures. A model takes only the
  explicit overrides of "StandardMaterial scalars → glTF models"
  (base colour, roughness, metalness factors and a few scalars; WP-I1). (Applying a procedural material to a re-materialed glTF
  mesh is a later loop's work, not this one's.)

### 10.6 Proof

Each map has a pinned example scene (frame 0, PBR, 640×360) plus an
off-baseline: the same scene with the `[entity.material]` table(s)
removed, which must hash differently — a map that changes no pixels
is a dead map.

| Map | Example scene | Off-baseline |
| --- | --- | --- |
| albedo noise | `scenes/material-noise.toml` | same scene, table removed |
| normal map | `scenes/material-normal.toml` | same scene, table removed |
| roughness / metalness maps + scalars | `scenes/material-rough-metal.toml` | same scene, both tables removed |

The toon path has its own scene, `scenes/material-noise-toon.toml`
(same noise parameters as the PBR scene, style `toon`); its frame-0
hash is not pinned in the registry (the registry pin for the noise
texture is the PBR scene). All three pinned scenes are render-twice
deterministic.

### 10.7 Known limits

- **The normal map's green-channel orientation was not verified
  against a reference ramp.** The encoding follows the glTF/OpenGL
  convention (`normalize(-gx*s, -gy*s, 1)`), but no render was run
  against a known-gradient heightfield to confirm which way the
  bumps point under a known light. If a bump reads as a dent, the
  fix is a one-sign change in `src/material.rs::normal_image`. The
  map is deterministic and visibly perturbs shading either way.
- **No external image files (loop 9).** There was deliberately no
  `normal_map = "path.png"` knob in loop 9. File-backed maps landed
  later as their own mechanism, `[entity.material.maps]` — see
  "Texture maps (`material.texture-maps`)" (end of this file) for its path rule,
  format rule and determinism story.
- **No per-part kit materials, no glTF materials.** See §10.5.
- **`describe_scene` does not report `[entity.material]`** — same
  gap as `[outline]` / `[style-params]` (§7.8.10). Check the file
  itself, not the tool output.

## 11. Loop 9 post cheap wins (vignette, chromatic aberration, film grain, auto-exposure)

Four mechanisms appended to the `[post]` chain in loop 9, wave 1
(Engineer E). They compose with tonemapping and bloom in this order:

bloom -> effect stack (chromatic aberration, vignette) ->
auto-exposure (meter + apply, HDR) -> tonemapping -> film grain (last).

Each has its own registry entry (`post.vignette`,
`post.chromatic-aberration`, `post.film-grain`, `post.auto-exposure`)
with a pinned frame-0 hash; the registry is the authority. All four
apply identically to PBR, toon, and flat (they run downstream of all
materials), and all four are inert when off: a scene without the knob
renders bit-identically to the control.

### 11.1 Vignette (`post.vignette`)

Bevy's native `Vignette` (`bevy_post_process::effect_stack`), no
custom code. One knob:

```toml
[post]
vignette_strength = 0.3
```

The strength IS the switch: absent or `0.0` = off (no component is
spawned). Range 0..=1 (Bevy's documented range: 0.0 no effect, 1.0
fully black corners); non-finite or out of range is a hard error.
Everything else takes Bevy's `Vignette::default`: radius 0.75,
smoothness 5.0, roundness 1.0, center, black, edge compensation 1.0.
The pass runs in Bevy's effect stack, before tonemapping. Shipped
scene: `scenes/post-vignette.toml` (strength 0.3 on the foggy meadow).

WP-G adds the shape (Bevy 0.20.1 `Vignette::radius / smoothness /
roundness`, `bevy_post_process` `effect_stack/vignette.rs`):

```toml
[post]
vignette_strength = 0.6
vignette_radius = 0.55     # size of the clear centre (default 0.75)
vignette_smoothness = 2.0  # falloff exponent: low = soft, high = hard edge (default 5.0)
vignette_roundness = 2.0   # 1 = circle; > 1 wider than tall, < 1 taller (default 1.0)
```

Each must be finite and > 0 (radius and roundness are divisors in
Bevy's shader, smoothness is a `pow` exponent where 0 would erase the
vignette), and each needs `vignette_strength` > 0 — without the
switch the knob would do nothing, so it is a hard error. Absent =
Bevy's default, byte-identical to before. Static only (a track on
them is a hard error naming the reason). Example:
`scenes/post-vignette-shape.toml` (control `scenes/post-vignette.toml`).

### 11.2 Chromatic aberration (`post.chromatic-aberration`)

Bevy's native `ChromaticAberration`
(`bevy_post_process::effect_stack`), no custom code. One knob:

```toml
[post]
chromatic_aberration_strength = 0.1
```

The strength IS the switch: absent or `0.0` = off. Range 0..=1;
non-finite or out of range is a hard error. The strength is the
streak size as a fraction of the window size (Bevy's default is
0.02, so 0.1 is already strong). `max_samples` stays at Bevy's
default (8) and the LUT is Bevy's default 3x1 red/green/blue
gradient (the *Inside* technique); neither is a scene knob. The pass
runs in Bevy's effect stack, before tonemapping. Shipped scene:
`scenes/post-chromatic-aberration.toml` (strength 0.1).

### 11.3 Film grain (`post.film-grain`)

Bevy 0.20 has no film grain (zero hits for "grain" in
`bevy_post_process-0.20.1`), so this is a custom fullscreen pass:
`src/shaders/director_grain.wesl` + `DirectorFilmGrain`
component + `director_film_grain` system in `src/post.rs`, following
`bevy_core_pipeline::blit` exactly. It runs LAST, after tonemapping,
in display space — and, implementation-wise, after the upscaling
blit, writing straight to the out texture. It does NOT use the
`post_process_write()` ping-pong: that form was built first
(matching Bevy's effect stack exactly) and it crushed the sky to
(0,0,0) with MSAA-quantised alpha even when the grain did not draw
at all, while the same main texture read correctly without the
toggle — the toggle breaks the next frame's main-pass clear on this
stack. The after-blit form sidesteps the ping-pong entirely; the
sky, the frame mean, and the diff all measure as designed.

```toml
[post]
film_grain_strength = 0.25
film_grain_seed = 2654435769
```

The strength IS the switch: absent or `0.0` = off. Range 0..=1;
each pixel shifts by up to +-0.5 * strength, the same offset in all
three channels (monochrome grain, the classic film look). The seed
defaults to 2654435769 (0x9E3779B9, the golden-ratio constant) and
is fixed for the render — same seed + same frame = same pattern,
always; a different seed is a different fixed pattern, never
randomness.

Determinism is the whole design: the noise is one fixed integer hash
(the lowbias32 mixer) of (pixel, frame index, seed). No wall clock,
no unseeded random input. The frame index is `RenderJob::post_tick` (the
saved frame number + 1; the + 1 is the offset every render always
had), extracted to the render world as `RenderFrameTick`, so saved
frame N carries the same pattern in a full render, a `--frame-range`
shard and a `--stride` / `--preview` render, and a repeat render is
bit-identical. (Before WP-G the index was `FrameTick` read after the
frame clock's advance, i.e. N + stride: a strided preview differed
from the full render on every frame, frame 0 included.) Shipped
scene: `scenes/post-film-grain.toml` (strength 0.25).

### 11.4 Auto-exposure (`post.auto-exposure`)

A custom per-frame metering pair, because Bevy's native
`AutoExposure` cannot be deterministic in this engine: reading its
source, `auto_exposure.wesl` adapts by
`settings.speed_up * globals.delta_time` (wall-clock frame time),
and its exposure state carries across frames — which would also
break the engine's frame-range sharding byte-identity. (It is not
even in `PostProcessPlugin`; nothing of it is wired in.) The custom
pair is `src/shaders/director_ae_meter.wesl` +
`director_ae_apply.wesl`, `DirectorAutoExposure` component, and the
`director_auto_exposure` system in `src/post.rs`. Both passes run in
one system call, in one command stream, before tonemapping, in HDR
linear space — so enabling it implies `Hdr` on the camera, exactly
like bloom.

```toml
[post]
auto_exposure = true
auto_exposure_target = 0.18
auto_exposure_speed = 1.0
```

Semantics, defined (there is no temporal state anywhere):

- **Metering region:** the whole frame, equal weight. The meter pass
  renders the fullscreen triangle into a 1x1 target; its single
  fragment loops over the HDR frame on a fixed 4px stride grid
  (160x90 = 14,400 samples at 640x360) and writes the MEAN LOG2
  LUMINANCE (Rec.709 weights, log2 floor at 1e-4 so black pixels stay
  finite). No mask, no percentile filter in v1 — the grid mean IS
  the meter.
- **Adaptation:** instant, per-frame, no history. The apply pass
  reads the meter and multiplies the frame by
  `2 ^ ((log2(target) - mean_log_lum) * speed)`, clamped to +-8
  stops. The applied gain is a pure function of the frame, so repeat
  renders are bit-identical and frame-range shards match full
  renders.
- **`speed` is a fraction, not a rate:** 1.0 applies the full
  metered correction in one frame, 0 applies none. It is
  deliberately NOT Bevy's temporal speed (stops/second toward a
  carried exposure state) — a temporal rate multiplies by wall-clock
  delta time and cannot be deterministic here.
- **The +-8 stop clamp is a fixed safety rail,** not a knob: a
  near-black frame would otherwise ask for +10.8 stops and blow
  every highlight to white.

`auto_exposure_target` is the target mean luminance, linear
(0.18 = middle grey, the default); it must be in (0, 1] because 0
would be -inf in log2 space. Any `auto_exposure_*` knob without
`auto_exposure = true` is a hard error naming the rule, exactly like
the `bloom_*` knobs. Shipped scene: `scenes/post-auto-exposure.toml`
(target 0.18, speed 1.0 — the foggy meadow meters brighter than
0.18, so it darkens ~2 stops).

## Halftone / screen tone (`post.halftone`, loop 15)

A fullscreen effect fused into the film-grain pass (fallback (C),
HT-1): halftone-then-grain in one fragment, grain stays LAST.
Implementation: `src/shaders/director_grain.wesl` (dot math) +
`DirectorHalftone` component + the six halftone fields appended to
`DirectorPostUniform` (`halftone_dot_size`, `halftone_angle_rad`,
`halftone_strength`, `halftone_color_r/g/b` after `pad2` — 14
scalars / 56 bytes, mirrored in all three WESL structs that declare
it) + `prepare_director_post_uniforms` filling them from the
component + `director_film_grain` running when grain OR halftone
is present. The AE shaders declare the fields but do not use them.

```toml
[post]
halftone_strength = 0.8
halftone_dot_size = 4
halftone_angle = 45.0
halftone_color = [0, 0, 0]
```

The strength IS the switch: absent or `0.0` = off (no component is
spawned, bit-identical to the control). Range 0..=1; non-finite or
out of range is a hard error. Any `halftone_*` sub-knob
(`halftone_dot_size`, `halftone_angle`, `halftone_color`) set while
`halftone_strength` is absent or 0.0 is a hard error naming the rule
(the bloom/AE convention — note the deliberate asymmetry:
`film_grain_seed` without strength is silently ignored today, the
older looser precedent, NOT copied here).

The dot law: luminance `L` is the Rec.709 dot of the display-space
rgb (the same weights as the auto-exposure meter). Cell coordinates
come from rotating pixel coordinates by the grid angle and dividing
by `dot_size`; `d` is the distance from the cell centre in cell
units. Dot radius (cell units) `r = k * sqrt(1 - L)` — dot *area*
is then proportional to ink coverage `1 - L`, the classic AM-screen
law — with coverage `c = 1 - smoothstep(r - w, r + w, d)` and edge
width `w = 0.75 / dot_size` cell units (~0.75 px, anti-aliased edge).
Output = `mix(frame_display, halftone_color_display, strength * c)`,
converted back to linear for the target. The pattern has NO frame
term: the dots are fixed to the page, not the world (screen tone
stays put while the camera moves), and determinism is trivial (a
pure function of pixel + uniforms; the example renders twice
identically).

`halftone_dot_size` is in pixels, so the pin is tied to 640x360
(the grain convention — grain is px-space too). `halftone_angle`
accepts any finite value and is normalized mod 180 in `resolve`
(angles are periodic; hard-erroring 181 degrees would be pedantic);
non-finite is a hard error. `halftone_color` is sRGB `[r, g, b]`,
default black, mixed in display space (`channel / 255.0`, no linear
conversion). There is no `levels` / quantization knob in v1.

Placement: fallback (C) shipped. Placement (A) — a separate
`Core3dSystems::PostProcess` system after tonemapping using
`post_process_write()` (the AE-apply pattern) — was tried first and
hit the loop-9 ping-pong crush on the placement probe: halftone-only
sky mean 10.4 vs control 204.4 (sky pixel exactly [0,0,0]),
strength-independent (0.1 strength: 11.4) and identical on frame 1,
while the `post.color` probe of the same dot math on the same scene
keeps the sky (179.0) — the crush is the ping-pong, not the dot
math. Under (C): halftone-only sky 179.8, grain-only 204.3,
both-together 179.8 (n=38400, control 204.4) — no crush, and the
both-together hash (963b9f6c61a3) differs from halftone-only
(c6e91aaa5819) and grain-only (d081636ed317). The `post.film-grain`
pin is reproduced bit-for-bit with halftone off
(40a9d995817a6670143f1a7dd0d997f681b3b07db9b72e359a0d23ff8e2e0e4e),
so (C) is not a re-pin. (B) (grain samples the out texture when
halftone is present) stays rejected: it couples grain's source
selection to another mechanism.

The dot math was proven BEFORE any engine code, with the shader-patch
`post.color` hook as a probe (a toon meadow copy with a `[shader-patch]`
table, 5 uniforms, dot math on linear luminance — no round trip, which
the snippet cannot express). Probe results: grid period 4 px at
`dot_size = 4` and 8 px at `dot_size = 8` (horizontal autocorrelation
peaks 0.947 / 0.891), angle 0 vs 45 renders differ, and the radius law
passes its three sub-checks at the tuned `k = 0.45` — round 0
(k=0.7071, linear luminance) FAILED (mid-grey coverage 96.8% vs
66.2% ceiling; near-white drop 32.4 vs bound 31.8), round 1 (k=0.5)
near-white PASSED (drop 16.7, coverage 32.6%) but mid-grey FAILED
on coverage (67.4% vs 66.2%), round 2 (k=0.45) PASSED (mid-grey
drop 31.1, coverage 57.7%; near-white drop 13.8, coverage 28.2%;
black sub-check omitted — no black pixels in the control). The
probe-tuned `k` is a STARTING VALUE only: constants tuned on linear
luminance do not transfer 1:1 to the display-space pass, so the
first-class value was re-validated by gate leg 4 and HT-5. Shipped
`k = 0.45`, edge width `w = 0.75 / dot_size`: first-class leg 4
mid-grey drop 30.8 coverage 43.8%, near-white drop 14.3 (bound
31.8) coverage 22.3% (ceiling 33.1%); the normative `k = 1/sqrt(2)`
= 0.7071 FAILS leg 4 in display space (mid-grey coverage 80.6% vs
66.2% ceiling, near-white coverage 36.6% vs 33.1%), so the shipped
dots do NOT touch the cell corners at `L = 0` — the gate's radius
law governs. HT-5 (cel-band read): lit 218.7 / mid 179.3 / shadow
151.3, ordered, separations 39.5 / 27.9 (>= 20) — PASS at the
shipped strength 0.8, no retune. HT-6 (outline retention): the
control frame has NO pixels within 5 levels of black (darkest
pixel lum 138.2; 0 pixels even within 30 levels), so the 80%
retention rule is vacuous on this scene — recorded as a finding;
the halftone frame has 127 pixels <= 30 (dots darkening the shadow
band, expected, not outline loss).

Shipped scene: `scenes/post-halftone.toml` (a toon copy of the foggy
meadow, strength 0.8, dot 4 px, 45 degrees, black dots; all four
knobs set explicitly even where they equal the default, so the pin
proves the shipped values). The halftone knobs ride in
`DirectorPostUniform` (14 scalars / 56 bytes — the six halftone
fields appended after `pad2`; `DirectorPostUniform` was NOT reused
as-is in the (A) sense — its three pads hold at most 3 scalars and
halftone needs 6 fields, so (C) extends it instead). The red-dot
gate leg (`halftone_color = [255, 0, 0]` differs from the black-dot
frame and from the control) is the proof the colour uniform lands
at the right offsets — the shipped black-dot example alone cannot
catch a colour-offset bug.

## Depth of field (`[dof]`, loop 10)

Bevy 0.20.1's `DepthOfField` component (`bevy_post_process::dof`),
exposed as the optional `[dof]` table. The plugin is already added
by `PostProcessPlugin`, so the engine only puts the component on the
camera. Absent = off, bit-identical to before; present = on (unless
`enabled = false`, which is byte-identical to absent). The pass runs
after bloom, before tonemapping, and reads color + the view depth
texture — no prepass is required (the plugin sets `TEXTURE_BINDING`
on the view depth texture itself, and reads the multisampled depth
when MSAA is on).

```toml
[dof]
enabled = true         # optional, default true when the table is present
mode = "gaussian"      # optional: gaussian | bokeh (default gaussian)
focal_distance = 1.58  # optional, metres to the plane in focus, must be finite and > 0
aperture_f_stops = 1.0 # optional, must be finite and > 0 (default Bevy's f/1.0 — wide open)
sensor_height = 0.01866 # optional, metres (default Super 35 18.66mm)
max_circle_of_confusion_diameter = 64.0 # optional, pixels, must be finite and > 0
max_depth = 2.5        # optional (WP-G), metres, finite and > 0; default infinity
```

`max_depth` is Bevy's `DepthOfField::max_depth`: nothing is treated
as farther than this for the blur, the sky and clear colour included
(Bevy treats them as infinitely far, so without it they blur to the
max circle of confusion). Absent = infinity, Bevy's default and the
old behaviour. Static only. Example: `scenes/dof-max-depth.toml`
(control `scenes/dof.toml`): with focus 1.58 m and `max_depth = 2.5`
the far cube and ground blur as if 2.5 m away.

The blur is Bevy's physical circle of confusion:
`CoC = f^2 / (sensor * N) * |depth - focus| / (depth * (focus - f))`,
in pixels after multiplying by the framebuffer height and clamping
to `max_circle_of_confusion_diameter`. `focal_length` comes from the
sensor height and the camera FOV (`f = sensor / (2 tan(fov/2))`),
and `depth` is the VIEW depth (distance along the view axis, not
Euclidean distance) — so `focal_distance` must be set to the view
depth of the subject, which the example scene's comments spell out.

That physics has a sharp practical edge: the blur is tiny at long
focal distances. The first version of the example scene focused at
8.38 m and the Gaussian pass was a byte-identical no-op (max CoC
~0.5 px at 640x360) — only the bokeh mode moved pixels at all, and
only on the ground's near edge (3.76% of pixels). A close focus is
what makes DoF visible: the shipped scene puts the camera ~1.6 m
from the near cube (focal 1.58 m), so the far cube (~5.71 m) blurs
at ~4.5 px and the far ground at ~5.3 px (mean_abs_diff 0.1203,
23.50% of pixels differ from no-DoF). Rule of thumb for new scenes:
focus close (a metre or two) or the blur will be sub-pixel and the
table will silently do nothing.

- **Modes:** `gaussian` is a separable two-pass blur
  (horizontal, then vertical, via `gaussian_blur.wesl`);
  `bokeh` is a hexagonal blur in two dual-input passes
  (`box_blur_a`/`box_blur_b`). Both read the same CoC; on the
  example they render different frames (bokeh hash
  `25a729e6...`, gaussian hash `bee0f2f5...`).
- **Knob behaviour (probed):** focal 5.71 m (focus on the far
  cube), aperture f/0.5, and max CoC 2 px each render a different
  frame; aperture f/8 renders byte-identical to no DoF (the CoC
  drops to ~0.6 px — physically consistent, not a bug).
  `focal_distance = 0`, `mode = "tilt"`, and unknown keys are hard
  errors naming the rule.
- **Determinism:** a pure function of the frame's color + depth,
  no temporal state — repeat renders are identical and
  frame-range shards match full runs.

Registry: `dof.gaussian` (pinned frame 0,
`d945774b81e0e34cf8180f6d4a963a4f3bdb365efba055d7cd59c729dc722cec`).
Shipped scene: `scenes/dof.toml`.

## Motion blur (`[motion-blur]`, loop 10)

Bevy 0.20.1's `MotionBlur` component (`bevy_post_process::
motion_blur`), exposed as the optional `[motion-blur]` table. Also
already in `PostProcessPlugin`; the component `#[require]`s the
motion-vector prepass, which Bevy auto-inserts — the engine never
adds it by hand. Absent = off, bit-identical to before. The pass
runs before bloom and blends the current frame with the previous
frame along the motion vectors; the pipeline specialises on the
`Msaa` sample count, so it works with the default MSAA 4x.

```toml
[motion-blur]
enabled = true      # optional, default true when the table is present
shutter_angle = 0.5 # optional, 0..1 is physical (0.5 = 180 degrees at 24fps); must be finite and > 0
samples = 1         # optional, per-pixel samples per direction (1 = 3 taps); must be >= 1
```

Frame 0 of a run has no motion — the pre-roll renders the frozen
tick, so previous == current — and is byte-identical with the table
on or off (the motion-blur frame 0 IS the orbit frame 0 on the
same binary). The blur appears from frame 1, where the vectors
span the previous frame; the pin is frame 12 of a 13-frame run
(`48f29fc9...`, vs the no-blur frame 12 `800e0d9d...`; mean_abs_diff
0.2453, 34.34% of pixels differ).
`shutter_angle = 1.0` and `samples = 3` each render a different
frame 12; `shutter_angle = 0` and `samples = 0` are hard errors
(0 = no blur — remove the table instead).

Determinism is bounded one-previous-frame history: repeat full runs
are identical (registry `motion-blur.determinism`, render-twice
over 13 frames), and a frame's blur depends on the PREVIOUS rendered
frame (Bevy's motion vectors are current minus previous transforms
and view) plus `globals.frame_count` (the sample jitter,
`motion_blur.wesl`). Since WP-G a strided or sharded render of a
motion-blur scene matches the full render byte for byte: it renders
frame N-1 (unsaved) right before every saved frame N whose
predecessor it would not render anyway (the render plan in
`RenderJob::plan`), and Bevy's `FrameCount` is driven so frame N
renders with the count the full render gives it (see "Frame-count
pin" below). Before WP-G a shard starting at frame S rendered S's
content during pre-roll, so its "previous" frame was S and the blur
was zero (the `--frame-range 12 12` shard of the example rendered
the no-blur frame 12 exactly). Gate: `tests/preview_identity.rs`
(stride 4, `--preview`, `--frame-range 5 8`, `--frame-range 3 8
--stride 5`, each against the full render, for `motion-blur.toml`,
`post-film-grain.toml` and `preview-grain-motion-blur.toml`).
Cost: up to one extra rendered frame per saved frame.

Registry: `motion-blur` (pinned frame 12 of 13) and
`motion-blur.determinism` (render-twice). Shipped scene:
`scenes/motion-blur.toml` (the orbit scene + the default table).

Toon variant (`motion-blur.toon`, loop 15) — NO-GO. The same orbit scene
with `style = "toon"` (`scenes/motion-blur-toon.toml`, control
`scenes/motion-blur-toon-off.toml`) was verified against the pre-stated
§5.5 legs and failed two of them for mechanism reasons, so no registry
entry was created and no hash was pinned: frame 0 differs from the
no-blur control by exactly one pixel — (174, 179) on the cube edge,
blur-on `[157,155,178]` vs off `[123,126,187]` — where pbr is
byte-identical, and frame 12 moves only 2.37% of pixels (bar 10%;
mean_abs_diff 0.3576 passes and exceeds the pbr proof 0.2453) because
toon's flat cel bands quantize the small shading changes that make
34.34% of pbr pixels differ. What did pass: render-twice identical over
13 frames; the outline smears with the body (405 control outline pixels,
only 16.5% remain at the same positions); the frame-24 cut is clean
(1.5443 / 16.66%, below the smear bar); cel bands stay ordered lit >
mid > shadow on the blur frame with no solid artefact blocks; and
`shutter_angle = 1.0` / `samples = 3` each render a different frame 12.
The blur substantively works under toon, but it does not meet the two
pre-stated toon bars; re-scoping those bars is a future-loop design
decision, not a re-pin of this verdict.

## Anti-aliasing (`[aa]`, loop 10)

The optional `[aa]` table. Absent = off in the sense that nothing
is inserted — the camera keeps Bevy's default MSAA 4x,
bit-identical to before. Three routes land; two are documented
NO-GOs.

```toml
[aa]
msaa = 0               # optional: 0 | 4 samples (0 = off); absent = Bevy default 4x
fxaa = true            # optional: single fullscreen FXAA pass after tonemapping; false = absent
fxaa_sensitivity = "high" # optional: low | medium | high | ultra | extreme (default high); errors without fxaa = true
smaa = true            # NO-GO on lavapipe: hard error (see below); false = absent
smaa_preset = "high"   # optional: low | medium | high | ultra (default high); errors without smaa = true
```

- **MSAA** (`bevy_render::view::Msaa`, built in, no new
  dependency): Off = 1, Sample2, Sample4 (default), Sample8 in
  Bevy — but only 0 and 4 render on lavapipe. `msaa = 0` renders a
  different frame from the default 4x (the `aa.msaa` pin
  `1df56f23...` vs the orbit frame 0 on the same binary
  `bf7d15b5...`), and `msaa = 4`
  restores the orbit frame exactly. `msaa = 2` and `msaa = 8` are
  hard errors: on lavapipe the view-target texture creation fails
  (wgpu validation) and the render exits 1 with no frame and no
  message — Bevy logs the error, and Director runs without
  LogPlugin, so the log is swallowed. `[ao]` enabled +
  `msaa` != 0 is a hard error (SSAO requires `Msaa::Off`);
  `msaa = 0` + `[ao]` renders the `ao.ssao` pin.
- **FXAA** (`bevy_anti_alias::fxaa::Fxaa`, needs the
  `bevy_anti_alias` Cargo feature): one fullscreen pass after
  tonemapping, reading the finished frame. No prepass, no `Msaa`
  requirement; deterministic single-frame. The example is the
  orbit scene at `msaa = 0` with FXAA on, so its pin
  (`3a2566f7...`) differs from the `msaa = 0` baseline by the
  FXAA pass alone (mean_abs_diff 0.0277 over 0.91% of pixels —
  edge-localised, as expected). `fxaa_sensitivity = "low"`
  renders a different frame; a sensitivity without `fxaa = true`
  is a hard error. The two thresholds share one knob (Bevy
  default High / High) — they are not split because no probe
  distinguishes them on lavapipe.
- **SMAA — documented NO-GO on lavapipe.** `smaa = true` is a
  hard error. The diagnosis in short: Bevy
  ships a three-pass SMAA (edge detection, blending weights,
  neighborhood blending) with real LUTs from the `smaa_luts`
  Cargo feature (without the feature the plugin substitutes a
  1x1 magenta placeholder for BOTH LUTs — SMAA without the
  feature is broken by design). With the feature on, the LUTs
  load, the bind groups build, and the pipelines are ready
  (proven by a temporary render-world diagnostic) — yet the
  output is byte-identical to no-SMAA on all 13 frames and all
  presets. The pass chain produces zero blending weights on
  lavapipe (prime suspects: SMAA pipeline compilation or stencil
  handling on lavapipe, both invisible because LogPlugin is
  off). FXAA is the landed post-process AA. The `smaa` field
  stays in the code (always `None`) so re-enabling is a
  one-line change once the issue is root-caused.
- **TAA — documented NO-GO.** `bevy_anti_alias::taa::
  TemporalAntiAliasing` has no key in this table: history accumulation
  makes frame N a function of frames 0..N, not of frame index N
  alone; the jitter phase is driven by `FrameCount`, which
  counts app ticks including pre-roll, so a pin would depend on
  `--pre-roll`; and it breaks the frame-range sharding
  invariant. Any one of the three is sufficient.

Determinism: MSAA resolve on lavapipe is a fixed sample pattern
and FXAA is a single-frame pass — both are pure functions of the
frame, so repeat renders are identical and frame-range shards
match full runs.

Registry: `aa.msaa` (pinned frame 0,
`c7176599fa7765dc9b4f15b6c9f686aa43f56e1edf509120e65689c387bf3b2a`)
and `aa.fxaa` (pinned frame 0,
`af12c002a54507b71aa3e58d301ed177ad7482f8fae28a05c4033bb2ed0a2ee7`).
Shipped scenes: `scenes/aa-msaa-off.toml`,
`scenes/aa-fxaa.toml`.
## Subsurface scattering — diffuse transmission (`material.sss`, loop 10)

Bevy has no dedicated subsurface-scattering system, but
`StandardMaterial::diffuse_transmission` is the approximate
translucency route, and it is sampled in the FORWARD fragment shader
(`bevy_pbr-0.20.1/src/render/pbr_fragment.wesl:490-493`), not only
in the deferred path. One knob on the `[entity.material]` table:

```toml
[[entity]]
name = "wax"
shape = "sphere"
size = [1.0]
position = [0.0, 1.0, 0.0]
color = [232, 190, 150]

[entity.material]
diffuse_transmission = 0.8   # 0..=1, 0 = off (the default)
```

Semantics, from Bevy's own docs on the field
(`bevy_pbr-0.20.1/src/pbr_material.rs:199-222`): "Implemented as a
second, flipped Lambertian diffuse lobe, which provides an
inexpensive but plausible approximation of translucency for thin
dielectric objects (e.g. paper, leaves, some fabrics) or thicker
volumetric materials with short scattering distances (e.g.
porcelain, wax)." 0.0 = none (the default), 1.0 = all diffuse light
transmitted; above 0.5 the lit side renders darker than the back
side (the leaf case). The transmitted light is modulated by
`base_color`, so skin / wax / leaf colour comes from the entity
colour — there is no separate transmission-colour knob.

### Which styles it applies to

PBR only. The toon/flat custom shaders have no transmission model
and ignore the knob (documented, same treatment as
`normal_strength` / `roughness_map` in §10.4 — a shader limitation,
not a silent drop). A `[entity.material]` table on a wire scene is
already a parse-time hard error (§10.4), so the knob can never be
meaningless there either.

### Honest limits

- It is a flipped Lambertian lobe, not true scattering: no
  thickness falloff, no blur, no wavelength-dependent depth. A wax
  ball glows from behind; it does not scatter red deeper than green.
- Transmitted shadows need the `TransmittedShadowReceiver`
  component (Bevy docs, same section); without it the backside lobe
  ignores shadows. Not landed this round — the back-lit example
  scene is lit by an unshadowed point light, so nothing is lost
  there, but a shadowed back-lit subject would leak light through
  its occluder.
- The `diffuse_transmission_texture` (alpha-channel map) needs the
  `pbr_transmission_textures` Cargo feature. WP-B2 enabled it (glTF
  files read it), but shapes still have no map slot for it — scalar
  only on shapes.
- `specular_transmission` (refraction / glass) is a different
  mechanism: screen-space, needs `ScreenSpaceTransmission` on the
  camera. NOT landed here, and not to be confused with this knob.

### Proof

Example scene: `scenes/sss-leaf.toml` (wax ball 0.8 + leaf 0.9,
back-lit; a plain ball of the same colour with no knob is the
control). Pinned frame-0 raw hash:
`8959dac511e4e4f5e8a59a6af106497bf8b9fb2ae599705074b8dc99659a8cac`
(rendered twice, identical). Off-baseline (the two
`[entity.material]` tables removed):
`d2f3a4c805c173603bd9b3f9536ff0a80170b41f3c2ec7ad5bb74437a67997e9` —
different, and the on-vs-off `director diff` is mean abs 2.2541,
4.61% of pixels: wax-ball centre (157,128,100) vs (50,40,31),
leaf (63,127,48) vs (16,33,14), plain control (52,42,34) in both.
Determinism: a material scalar, no new passes, no RNG;
render-twice agrees.

Light choice, measured: the spike's first-draft scene used a
600-intensity point light behind the subjects, but probes showed
the transmitted lobe at that intensity is ~1/255 — the engine's
ambient floor (~50/255 on these colours) swallows it whole, and
the leaf showed zero change at all (the lobe is real and scales
linearly with intensity — a 60000 point light moves the ball
centre from (50,40,32) to (93,75,59) — it is just dim at house
intensities). The shipped scene therefore uses a directional
back-light at 2000 lux (a fifth of Bevy's 10000-lux daylight
default; 10000 clips the wax ball to white): wax-ball centre
(192,157,124) against the plain control's (50,40,32) in the probe.

## Forward decals (`decal.forward`, loop 10)

Bevy 0.20.1 ships two decal systems (`bevy_pbr-0.20.1/src/decal/`);
this engine lands the forward one. A `[[decal]]` table places a
textured quad just above a surface — a ground stain, a wall poster —
without editing any model:

```toml
[[decal]]
name = "stain"
kind = "stain"              # "stain" | "poster"
position = [0.8, 0.02, 1.2]
size = [3.0, 3.0]           # [width, depth] in metres, both > 0
color = [70, 45, 25]
seed = 11                   # stain only; poster ignores it
depth_fade_factor = 8.0     # optional, default 8.0, must be > 0

[[decal]]
name = "poster"
kind = "poster"
position = [0.0, 1.3, -1.88]
rotation = [90.0, 0.0, 0.0]  # stands the quad up, facing +Z
size = [1.6, 1.0]
color = [200, 60, 50]
```

Under the hood this is Bevy's `ForwardDecal` component plus a
`ForwardDecalMaterial<StandardMaterial>` — an `ExtendedMaterial`
with the `ForwardDecalMaterialExt` extension
(`depth_fade_factor`, default 8.0). `ForwardDecalPlugin` is added
by `PbrPlugin` by default
(`bevy_pbr-0.20.1/src/lib.rs:237`), so no App / plugin change was
needed. The camera gets a `DepthPrepass` only when the scene has
decals, so every existing scene is untouched. The decal material is
a `StandardMaterial` with a base-colour texture carrying alpha and
`AlphaMode::Blend`; the shader (`decal/forward.wesl:22-52`)
projects the quad onto the surface behind it from the depth
prepass (UV parallax + depth fade), so a quad floating just above
the ground wraps onto the ground instead of floating as a card.

### Geometry convention

The decal mesh is Bevy's 1×1 quad lying in the XZ plane, facing
+Y. `size = [w, h]` spans world X / world Z when unrotated;
`rotation` is Euler degrees with the same convention as entities,
so `rotation = [90, 0, 0]` turns the +Y normal to +Z and stands the
quad up as a poster on a wall (the same rotation the `sss-leaf`
leaf plane uses). The quad must float just above its surface (the
example stain sits 0.02 m above the ground) — coplanar with the
surface it would z-fight; far above it the depth fade would wash
it out.

### The textures (generated in code, no image files)

Both kinds are 256×256 sRGB textures built from the same seeded
fBm heightfield the material system uses (`src/material.rs`), cached
by (`kind`, `seed`, `color`) so two decals sharing parameters share
one `Image` asset:

- **stain:** RGB is the decal colour; alpha is an irregular noise
  blotch — the fBm value (scale 4, octaves 3) remapped to a mask
  with a radial falloff to the quad border, so the blotch fades to
  transparent before the quad edge and never shows a hard square.
  `seed` selects the blotch shape.
- **poster:** opaque (alpha 255 everywhere) — a hard-edged rect
  whose outer 8% band is the colour shaded to 0.55, a darker border
  frame. `seed` is accepted and ignored (a poster has no noise in
  it).

### Which styles it applies to

PBR only: the decal material is a `StandardMaterial` extension, and
the toon/flat/wire packs have no decal pass. A `[[decal]]` table on
a non-PBR scene is a parse-time hard error, following the `[gi]`
idiom — a table that can do nothing is an error, not an ignore.

### Known limits

- **Clustered decals are a documented NO-GO this round:**
  `ClusteredDecalPlugin` requires bindless textures AND the
  `pbr_clustered_decals` Cargo feature
  (`decal/clustered.rs:570-585`), neither of which the engine
  enables on lavapipe. Its only advantage over forward decals
  (projection onto arbitrary surfaces inside a bounding volume) is
  not needed for stains/posters. Revisit if a use case needs decals
  inside a volume rather than on a placed quad.
- A forward decal is a flat quad: it cannot wrap around a corner or
  fill a volume, and looking at one at a steep angle distorts it
  (Bevy's own usage note — mitigated here by padding the stain
  texture with transparent pixels at the edges, which the radial
  falloff already does).
- Decals do not cast or receive shadows (the extension disables
  both); a decal on a shadowed floor is lit as if unshadowed.
- No external image files: there is deliberately no
  `texture = "path.png"` knob, same policy as §10.7.

### Proof

Example scene: `scenes/decal-stain.toml` (ground stain + wall
poster). Pinned frame-0 raw hash:
`dad2021754014b97e776cebf5212d9f64810e2d5e64f5d9dea6b291d485771e0`
(rendered twice, identical). Off-baseline (both `[[decal]]`
entries removed):
`2fe0f47c5757c2eed263dbf4894bdf563b009a036626f10e9d1ec1f2c505239c` —
different; the on-vs-off `director diff` is mean abs 0.7391,
4.75% of pixels. Determinism: fixed quad mesh, fixed generated
texture, no RNG; render-twice agrees.

## Occlusion culling (`culling.occlusion`, loop 10)

Bevy's built-in two-phase GPU occlusion culling, as a scene-level
opt-in:

```toml
[culling]
occlusion = true   # optional; the table itself is the opt-in, so
                   # a bare [culling] table also enables it
```

The camera gets a `DepthPrepass` + `OcclusionCulling`; any
directional-light entity gets `OcclusionCulling` too, so its shadow
cascades are culled. No plugin change was needed:
`OcclusionCullingPlugin` is in Bevy's `RenderPlugin`
(`bevy_render-0.20.1/src/lib.rs:417`), part of `DefaultPlugins`.
Style-agnostic — culling happens before any material pass — and a
scene without the table renders bit-identically to before (no
prepass, no culling component).

How it works (`bevy_render-0.20.1/src/occlusion_culling/mod.rs`):
the depth prepass is split in two — an early prepass renders last
frame's visible set, a hierarchical Z-buffer (depth pyramid) is
built from it, mesh bounding boxes are tested against it, and
meshes provably behind already-rendered geometry are skipped
entirely; the rest render in a late prepass and then the main pass
as usual. It requires a `DepthPrepass` (without one the component
is ignored) and is incompatible with deferred shading (the engine
is forward, so fine). No MSAA gate is stated anywhere in the
module, unlike SSAO.

### The gate is different for this mechanism

Occlusion culling is pixel-identical BY CONSTRUCTION: only meshes
whose bounding box is provably behind already-rendered geometry
are skipped. So its gate is not "moves pixels" but the reverse —
**identical pixels with the mechanism on vs off, plus a measured
render-time improvement.** The proof is a full-preview
`director diff` (on vs off) with zero differing pixels, plus a
frame-0 hash equality, plus the timing table below. Measured
caveat: toon/flat frame 0 differs by exactly 1 pixel (a
first-frame depth-prepass artifact at a silhouette edge; frame 1+
is identical) — see the measurement section.

### Measurement (film-shot1-forest `--preview`, 45 frames, release binary, lavapipe)

The brief's "Forest PBR 48-frame cold preview is 10.97 s" number
is `film-shot1-forest-pbr`'s FULL 45-frame preview (cold 10.97 s,
warm 9.42 s) — the only cell over
the 10 s bar. The 48-frame `forest-pbr` preview is 5.72 s cold
(PASS). The measurement target is therefore `film-shot1-forest`,
cold and warm, before/after. Warm = real shader cache; cold = fresh
`MESA_GLSL_CACHE_DIR` per run (the `bench-coldpreview.sh`
pattern).

| run | before (no culling) | after (`[culling]`) |
| --- | --- | --- |
| warm #1 | 75.90 s | 54.69 s |
| warm #2 | 61.40 s | 44.76 s |
| warm #3 | 69.10 s | 52.60 s |
| cold #1 | 85.72 s | 42.68 s |
| cold #2 | 64.87 s | 43.28 s |

Medians: warm 69.10 s → 52.60 s (−24%); cold mean 75.30 s →
42.98 s (−43%). **But read the control before quoting −24%:**
the no-culling control `forest --preview` warm also got faster
between runs (35.09/24.67/23.78 s, median 24.67 s, → after
27.93/19.29/14.68 s, median 19.29 s, −22%) — the box was less
loaded during the after-run, so part of the before→after gain is
load drift, not culling. The load-matched comparison is inside
the after-run itself: `film-shot1-forest` (no culling) warm
77.49/55.89/55.51 s (median 55.89 s) vs `culling-film` warm
54.69/44.76/52.60 s (median 52.60 s) = **−6%**; cold
57.69/37.00 s (mean 47.35 s) vs 42.68/43.28 s (mean 42.98 s) =
**−9%**. Individual runs vary ±30% under the sibling-worktree
contention, so the honest effect size is **~6–9% faster on this
scene, load-matched**; the −24% before→after figure is the
optimistic bound and includes drift. (A second, independent
before-set measured by a concurrent worker in the same worktree
— film warm 69.34/70.61/59.28 s, median 69.34 s; forest warm
21.48/22.78/21.49 s, median 21.49 s — agrees with the before
medians above, so the before numbers are not a one-off.)

Baseline reference (loop 3, quiet box): 10.97 s cold / 9.42 s warm.
Bar: 10 s. Verdict: **improvement measured, bar not evaluable on
this box** — every run on the loaded box is 37–86 s, ~5–7x the
quiet-box reference, so the 10 s bar cannot be checked here; scaled
by the same contention factor the culling preview would sit around
the bar on a quiet box, but that is an extrapolation, not a
measurement. The gate asked for a measured improvement, and the
load-matched ~6–9% is one (plus pixel-identity, below).

Cross-style pixel-identity (culling on vs off, frame 0, orbit):
PBR identical (the 45-frame preview diff below is the strong form);
**wire identical** (raw hash `1bff6ed7…` both); **toon and flat
differ by exactly 1 pixel on frame 0 only** — pixel (174,179),
index 114734, a silhouette edge; toon (123,126,187) vs
(157,155,178), flat (186,194,240) vs (208,215,239). Frame 1 is
identical for both (toon frame-1 hash `b2bbf1a6…` both, flat
`99267197…` both, 0 differing pixels). The 1-pixel flip is a
first-frame-only depth-prepass/occlusion-query initialization
artifact at a silhouette edge, not a culling logic error: occlusion
culling removes whole meshes, and a 1-pixel change cannot be a
mesh removal. The mechanism is therefore pixel-identical on PBR
(all frames) and wire, and 1-pixel-off on toon/flat frame 0 only.
The registry keeps all four styles with this caveat in its notes.

### Honest limits

- **Point-light shadow cubemaps are NOT culled.** A
  directional-light shadow view gets `OcclusionCulling` when the
  LIGHT entity carries the component
  (`bevy_pbr-0.20.1/src/render/light.rs:2036-2044`); point/spot
  shadow views never get it. The film/forest scenes use point
  lights, so the 6-face shadow cubemap is not culled by this
  mechanism — any win comes from the main view only.
- Occlusion culling has overhead of its own (bounding-box tests +
  the depth pyramid); Bevy's own docs say to enable it only when
  measured faster on the scene. If the measurement above is neutral
  or negative, the honest result is a NO-GO for the perf claim with
  numbers, not a landed mechanism that happens to be slower.
- The last-frame-visible feedback is a pure function of the frame
  sequence, so render-twice still holds — verified empirically.

### Mesh-swap LOD: NO-GO under this round's gate (documented, not dropped)

Bevy's HLOD route exists and is available by default:
`VisibilityRange` (`bevy_camera-0.20.1/src/visibility/range.rs`,
`VisibilityRange::abrupt(start, end)` for hard cutoffs with no
dithering crossfade; `VisibilityRangePlugin` is in `DefaultPlugins`
via `bevy_camera`). It hides/shows whole entities by camera
distance — the standard way to swap a high-poly mesh for a low-poly
mesh or a billboard — and it is deterministic (a pure function of
camera distance). It is NO-GO here for one reason: it changes
pixels by design. A lower-poly mesh renders a different
silhouette, so any scene with a LOD swap renders differently with
the mechanism on vs off — and this round's gate for LOD/culling is
*identical pixels* plus a measured time improvement. There is no
pixel-identical mesh-swap LOD in general. Landing it would fail the
stated gate, so it is not landed; the route is recorded here for a
future round if the director relaxes the gate to "small, bounded
pixel change + pinned hash" (the normal mechanism gate), in which
case the work is: per-tree-part `VisibilityRange::abrupt` pairs +
low-poly sphere variants (`UVSphere { sectors: 8, stacks: 5 }`,
80 tris, vs the current mesh).

Why the route matters — the tessellation finding:
`Mesh::from(Sphere::new(r))` builds an **icosphere with 5
subdivisions** (`SphereMeshBuilder` derives `Default`;
`SphereKind::default()` is `Ico { subdivisions: 5 }`,
`bevy_mesh-0.20.1/src/primitives/dim3/sphere.rs:45-49`). That is
**20,480 triangles per sphere**. The forest is 25 trees × 2 spheres
+ 5 hills + head + sun disc ≈ 58 spheres ≈ **1.15 M triangles per
frame in the main view alone**, times 7 passes (main + 6
point-light shadow-cubemap faces) ≈ **8 M triangles per frame** on
the lavapipe software rasterizer. Distance LOD on foliage spheres
is therefore the engine's largest available per-frame lever — but
it is a pixel-changing lever, and this round's gate forbids it. The
occlusion-culling landing above is the pixel-identical lever
available now.

### Proof

Example scene: `scenes/culling-film.toml` (film-shot1-forest +
`[culling]`). Pinned frame-0 raw hash:
`185a1afa27a494e08b9113a6af17f397ef6f26f08cf284577405585a00ed8c98` —
it equals film-shot1-forest's frame-0 hash
(`185a1afa27a494e08b9113a6af17f397ef6f26f08cf284577405585a00ed8c98`),
since the mechanism must not change the image. On-vs-off full
45-frame preview `director diff`: **45/45 identical, mean abs
diff 0.0000, 0 differing pixels**. Determinism: the example scene
rendered twice agrees.
Caveat: toon/flat frame 0 differs by exactly 1 pixel (see the
cross-style paragraph above); PBR and wire are exactly identical.
## Point-light shadows in toon/flat (loop 10, wave 2)

Until loop 10, only directional lights cast shadows in toon/flat.
PBR point lights already cast shadows — every `PointLight` spawns
with `shadow_maps_enabled: true` — but the cel/flat shaders only
ever sampled the first directional light's shadow map, so a night
or interior scene lit by a point light showed no shadows in toon
or flat. This loop closes that gap with no format change: no new
TOML key, no new resource, no new uniform. The factor is computed
in the shader from Bevy's own live uniforms, in the loop-6 idiom.

`key_point_light_shadow_factor` (in `assets/shaders/toon.wesl`
and `assets/shaders/flat.wesl`) finds the fragment's cluster
(`view_fragment_cluster_index`, exactly as PBR does), takes the
first shadow-enabled point light in that cluster's point-light
range, and returns `shadows::fetch_point_shadow` for it — the same
function, with the same arguments, that PBR calls for the same
light (light id, world position, world normal, frag coord). The
cluster lists are built from Bevy's sorted light list (point
lights first, shadow-enabled first, then by entity) and lights
spawn in scene-file order, so for a single-point-light scene —
every shipped point-light scene — that is the scene's first point
light, i.e. the key light. With several point lights it is the
first shadow-casting one reaching the fragment: the honest
collapse of PBR's per-light attenuation onto the single cel
diffuse term. `is_orthographic` follows the view (WP9): it was
false while the engine had no orthographic camera; it is now Bevy's
VIEW_PROJECTION_ORTHOGRAPHIC view def (see "Style parity"). There is no
point-shadow fog term to replicate: Bevy's `apply_fog` attenuates
inscattering per directional light only.

Precedence in `key_light_shadow_factor` (both shaders): the first
directional light with shadows enabled wins (loop-6 behavior
unchanged); only when the scene has no directional light at all
is the first shadow-enabled point light in the fragment's cluster
fetched; else 1.0. A directional light that exists but casts no
shadows does NOT fall through to the point fetch — that would
wrongly darken scenes like fog-glow-dir (directional shadows-off
plus a point fill light), and its pin would move. This matches
the `SceneKeyLight` precedence (first directional, else first
point). Identity: `s = 1.0` reproduces the old computation
exactly. Toon mixes its diffuse band toward the shadow band by
`(1 - s)` (specular band and rim unattenuated); flat multiplies
its Lambert term by `s` (ambient floor stays).

Shipped scene: `scenes/shadow-point.toml` — one cube on a white
ground disc, one point light at `[5, 2, 3]`, intensity 600, no
`[environment]` (so no preset sun is synthesised). Pinned hash
(toon, frame 0): `6105c65fedcf17aecef12b9c8f29c4d3bbc7c3c62a131ca36c4e2f151eeeda07`
(flat: `71dd2e82ddaf7c34ec1032f07473c805aabd696713b2869da0407b7646b02bd6`;
PBR is unchanged at `cc23bc0f849431007c907e07662786fdf757e3c637c0c711e9bd89c383de8c3b`).
Against the pre-loop-10 binary in the same environment, toon
moves by mean abs diff 2.6370 / 19.22% px and flat by 1.4613 /
13.86% — the cube's long shadow appears on the disc. The same
mechanism moves orbit toon, meadow toon/flat, village toon/flat,
pointlight toon/flat, and the demo toon FILE hash (the demo scene
has a point light at `(4, 8, 4)` and no directional light); those
pins move by design and are the director's to re-pin. The
loop-6 pointlight counterfactual (toon/flat byte-identical with
the light present vs deleted) no longer holds, also by design.

Parity (loop-6 method, linear space, bright variant at intensity
60000, where the shadow is clearly measurable): over the
PBR-defined shadow set, the shadow factor `s` is ~0 in all three
styles (PBR mean 0.022 / median 0.000, toon 0.036 / 0.034, flat
0.011 / 0.000), and 99% of the measurable PBR shadow lies inside
the toon/flat shadow. At the shipped intensity 600 the PBR
direct term is ~0.0001 linear (physical `1/d^2` falloff plus the
`1/(4*pi)` candela conversion), so the PBR shadow is numerically
present but invisible there; toon/flat diffuse is
intensity-independent, so the same shadow factor is clearly
visible. The toon/flat shadow extends farther left/down than
PBR's measurable shadow only where PBR's direct term has faded
below measurability — the PBR shadow band itself reaches the
same left edge (verified on a x20 drop map). The weak broad toon
change on the bare disc with no caster (`s ~ 0.93`, growing
toward the camera) is disc self-shadowing (shadow acne) from
Bevy's own fetch at grazing angles; it is shared with PBR,
which samples the same map with the same fetch, and is a Bevy
bias-tuning matter, not a wrong shadow shape.

## Cascaded shadow maps: scene-configurable CSM (loop 10, wave 2)

Bevy already ships cascaded shadow maps — `CascadeShadowConfig`
is a `#[require]` component on `DirectionalLight` (default 4
cascades, 2048 map, max distance 150, first cascade far bound 10,
overlap 0.2) — but no scene could steer it. This loop exposes
five optional keys on the directional `[[light]]`:

- `cascades` (1..=4, default 4; Bevy `MAX_CASCADES_PER_LIGHT`
  is 4)
- `cascade_first_far` (> 0.1, default 10.0)
- `cascade_max_distance` (> 0.1, default 150.0; must exceed
  `cascade_first_far` when `cascades` > 1)
- `cascade_overlap` ([0, 1), default 0.2)
- `shadow_map_size` (power of two, 256..=8192, default 2048)

All default to Bevy defaults when absent; any key set implies
nothing about the others. `minimum_distance` is deliberately not
exposed (Bevy default 0.1; Bevy's own docs say it barely moves
quality). The config is built with `CascadeShadowConfigBuilder`
and inserted on the light entity after spawn (an explicit
`insert` replaces the `#[require]` default, the same pattern
loop 9 used for `VolumetricLight`); `shadow_map_size` is a
global resource (`DirectionalLightShadowMap`, init-resourced by
`LightPlugin`), replaced in `setup_scene_file` before the first
frame when set.

Hard errors (exit 1, naming the rule): any CSM key on a point
light; any CSM key with `shadows != true` on the same light;
`cascades` outside 1..=4; `cascade_first_far` <= 0.1 or
non-finite; `cascade_max_distance` <= 0.1, non-finite, or <=
`cascade_first_far` when `cascades` > 1; `cascade_overlap`
outside [0, 1) or non-finite; `shadow_map_size` not a power of
two or outside 256..=8192; `cascade_first_far` /
`cascade_overlap` set with `cascades = 1` (Bevy ignores both
with one cascade); conflicting `shadow_map_size` values across
directional lights (the same value twice is fine). `convert`
proves at most one distinct value is set. All thirteen probes
were verified (rc=1, no output dir); the two positive controls
(same size twice; explicit `shadows = false` with no CSM keys)
render fine, the latter byte-identical to the bare scene.

Shipped scene: `scenes/csm-forest.toml` — the forest geometry
(24x24 terrain, 25 seeded scatter trees, walker, drifting
camera) under a shadow-casting directional light with
`cascades = 1`: the whole 150-unit range in a single shadow map.
Pinned hash (PBR, frame 0):
`29147322b5d3b0b0f5dadc988372a23c0f8806297e55befbbb65c740af85b82d`.
The control (same scene with the CSM keys deleted, i.e. Bevy
defaults) renders `f0533ec9eae166731c9237a6cb577c45079dda3a03d6df7a9b4ec084fb1ed091`
on both binaries — the old binary ignores the unknown key, the
new binary with the key removed reproduces it exactly, so the
only difference is the `cascades = 1` key. `cascades = 1` vs
defaults moves pixels by mean abs diff 0.6533 / 19.93%. Every
knob moves pixels: `cascade_max_distance` 30 vs 150 (0.6063 /
19.78%), `cascades` 2 vs 1 (0.2077 / 7.80%), `shadow_map_size`
512 vs 2048 (1.1818 / 34.25%), `cascade_first_far` 5 vs 10
(0.0566 / 4.91%), `cascade_overlap` 0 vs 0.2 (0.0229 / 1.78%).
Determinism: the scene rendered twice gives identical raw
hashes. MCP `describe` does not report the new CSM keys
(`src/mcp.rs` is outside this workstream's file list) — the
same gap loop 6 flagged for `shadows`.
## Screen-space reflections (`[reflections] ssr`, loop 10)

Bevy 0.20.1's shipped `ScreenSpaceReflections` (raymarched depth-buffer
reflections, `bevy_pbr/src/ssr/`), on the camera. The component's
`#[require]` auto-inserts the `DepthPrepass` + `DeferredPrepass` it
reads, so this camera renders **deferred** while every other scene
stays forward — deferred is per-view in Bevy 0.20, not a global
switch, and no existing pin moves. Enabling SSR also switches the
camera to `Msaa::Off` (deferred rendering has no MSAA; Bevy's
`check_msaa` would do it anyway with a warning — the `[ao]`
precedent is explicit over warn-path).

```toml
[reflections]
ssr = true
ssr_min_roughness = [0.08, 0.12]  # optional [lo, hi] in [0, 1], lo <= hi
ssr_max_roughness = [0.55, 0.6]   # optional [lo, hi] in [0, 1], lo <= hi
ssr_thickness = 0.25              # optional, finite and >= 0
ssr_linear_steps = 10             # optional, >= 1
ssr_linear_march_exponent = 1.0   # optional, finite and > 0
ssr_bisection_steps = 5           # optional, >= 0
ssr_use_secant = true             # optional bool
ssr_edge_fadeout = [0.0, 0.0]     # optional [lo, hi] in [0, 1], lo <= hi
```

Semantics:

- **What it reflects:** on-screen geometry only. The raymarch reads
  the depth prepass, so an object that leaves the frame disappears
  from reflections. The reflection probe (§ reflections.probe) is the
  off-screen complement.
- **Where it applies:** the roughness fade ranges are Bevy's: SSR
  fades in over `ssr_min_roughness` (below the low end: no SSR, the
  env map / lights carry the specular) and out over
  `ssr_max_roughness` (above the high end: rough surfaces don't get
  mirror reflections). `ssr_thickness` is the assumed thickness of
  depth-buffer fragments (world units) — the raymarch only has 2.5D
  information. `ssr_linear_steps` / `ssr_bisection_steps` /
  `ssr_use_secant` trade raymarch quality for GPU time; the defaults
  are Bevy's own, from the h3r2tic settings they ship.
- **PBR only, hard error otherwise:** the toon/flat/wire shaders
  never write the deferred G-buffer SSR reads, so the table on a
  non-PBR scene would be silently meaningless. SSR knobs without
  `ssr = true` are a hard error naming the rule (the bloom precedent).
- **Determinism:** the raymarch shader's noise is the PCG fallback
  branch (`ssr.wesl`): the seed is a XOR-sum of pixel coordinates and
  `globals.frame_count`. This build does not enable Bevy's
  `bluenoise_texture` feature, so there is no STBN texture and no
  temporal layer cycling. `frame_count` at capture is fixed by the
  fixed pre-roll (default 10, clamped >= 4), so repeat renders
  should be bit-identical — verified by rendering the example scene
  twice (the determinism gate), not by this argument.
- **Cost note:** deferred + raymarch on lavapipe is the slowest
  single mechanism in the registry; the example scene is 1 frame by
  design.

Shipped scene: `scenes/reflections-ssr.toml` (polished metal floor
+ bright red sphere + white metal sphere + white block, day preset,
all Bevy SSR defaults). The control is
`scenes/reflections-ssr-off.toml` (identical, no `[reflections]`).

## Reflection probes (`[reflections.probe]`, loop 10)

Bevy 0.20.1's shipped reflection probe: a `LightProbe` box carrying
an `EnvironmentMapLight` cubemap pair, applied parallax-corrected to
fragments inside the box, falling back to the view environment map
outside it (`bevy_pbr/src/light_probe/`, max 8 probes per view,
nearest-first). The probe carries `ParallaxCorrection::Auto`.

```toml
[reflections.probe]
preset = "sunset"           # optional: day | sunset | night | foggy
position = [0.0, 1.0, 0.0]  # optional box centre, default [0, 1, 0]
size = [4.0, 3.0, 4.0]      # optional box full extents, each > 0
falloff = 0.25              # optional, [0, 0.5]
intensity = 1.0             # optional, finite and >= 0
```

Semantics:

- **Superseded by `[[probe]]`** ("Light probes" at the end of this
  file: image or baked cubemaps, several probes; the two compose, see
  "`[[probe]]` and `[reflections.probe]`" there). This key stays for
  existing scenes.
- **The cubemap is authored, not captured:** Bevy 0.20 ships the
  probe consumer but no scene-capture baker
  (`GeneratedEnvironmentMapLight` only *filters* a cubemap you
  already have). The probe cubemap is built from its preset's sky
  colour with the same builder as `[gi]` (`gi::sky_environment_map`:
  a true irradiance map for diffuse, raw sky radiance for specular,
  4x4 faces, x50 radiance scale). A probe therefore reflects the
  *sky*, not scene geometry — SSR is the route for geometry
  reflections. What a probe adds over `[gi]` is *localisation*:
  a contrasting preset inside one region (warm sunset light in a day
  scene), bounded by the box, with parallax correction and falloff.
- **`preset` default:** the scene's `[environment]` preset when the
  scene has one, else `"day"`. An unknown preset is a hard error
  naming the valid presets.
- **`size` is the box:** the probe is a unit cube scaled by the
  entity's transform, so `size` is the full extents in world units.
  `falloff` is the per-axis blend ratio inside the box edges (0.25
  = a 0.75 core at full strength, blending to the view env map at
  the edges); 0.5 leaves no full-strength core.
- **Binding arrays:** probes need wgpu binding arrays
  (`TEXTURE_BINDING_ARRAY` + non-uniform indexing). Bevy disables
  reflection probes silently where binding arrays are unusable — the
  no-array fallback binds only the view cubemap, so a probe there
  would be a silent no-op. On lavapipe (mesa-vulkan-drivers 25.2.8)
  binding arrays ARE usable: the probe moves pixels (on/off diff
  mean abs 0.66, 7.26% of pixels; see the registry `effects` entry).
  If the driver ever changes, the pinned hash is the tripwire.
- **PBR only, hard error otherwise:** probes feed the PBR shader's
  env-map path, which the toon/flat/wire shaders never sample.
- **Determinism:** the cubemap is a pure function of preset values
  built once in `Startup` (no compute passes, no RNG, no temporal
  state), exactly like `[gi]` — deterministic by construction.

Shipped scene: `scenes/reflections-probe.toml` (day scene, one
sunset probe over a 4x3x4 box; a metal sphere inside the box
reflects the warm sunset sky, the identical sphere outside it has
no env map at all). The control is
`scenes/reflections-probe-off.toml` (identical, no probe).
## Transparency and refraction (`[entity.material]`, loop 10)

Bevy 0.20 screen-space transmission, exposed as `[entity.material]`
knobs. `transmission` (0..=1, default 0) is the switch:
`specular_transmission > 0` routes the material to Bevy's
`Transmissive3d` pass, which samples the opaque scene behind the
material through the transmission texture, offset by Snell refraction
through `thickness` with the material `ior`. The base color modulates
the transmitted light; the diffuse term is scaled by
`(1 - transmission)`. `thickness` (metres, default 0) is the volume
beneath the surface: 0 is an infinitely-thin film (transmitted without
distortion), > 0 is a thick lens. `ior` (default 1.5, Bevy's) is the
index of refraction: glass 1.52, water 1.33. `attenuation_color`
(sRGB, default white) + `attenuation_distance` (metres, default None =
Bevy's infinity, no absorption) tint the transmitted light toward the
color over the distance. `diffuse_transmission` (0..=1, default 0) is
translucency — an opaque-pass term that lights the backside of thin
material (leaves, paper, lampshades) and needs no camera component.

The engine inserts `ScreenSpaceTransmission` on the camera whenever
any entity — or the water surface — uses `transmission > 0`. This is
the one integration that can silently no-op: Bevy's
`queue_material_meshes` gates the transmissive routing on
`Has<ScreenSpaceTransmission>` on the camera, so without the component
a transmissive material silently falls back to opaque routing and the
glass renders as a solid sphere. No transmissive material = no
component = the pre-loop-10 pipeline, bit-identical. `steps` is
Bevy's default 1.

`roughness` doubles as the frosted-glass knob: the transmission blur
intensity is proportional to `roughness^2`, so a rough glass blurs
the refraction. It is deterministic here: the blur's
`interleaved_gradient_noise` reads `frame_count` only under
`TEMPORAL_JITTER`, and Director never adds TAA, so the noise is a pure
function of pixel position.

PBR only: a transmission switch on a toon/flat/wire scene is a hard
error (the toon/flat shaders have no refraction model; wire is already
a hard error for any non-default material). Switch rules, all hard
errors naming the knob and the rule (the bloom-knob idiom):
`thickness` / `attenuation_color` / `attenuation_distance` are inert
without `transmission > 0` or `diffuse_transmission > 0`; `ior` is
inert without `transmission > 0` (it shapes specular refraction only);
attenuation is inert with `thickness = 0` (the ray exits immediately,
so the attenuation factor is exactly 1).

Honest limits. **Transmissive objects do not refract each other:**
with `steps = 1` the transmission texture is copied once before the
whole transmissive phase, so glass refracts the opaque scene only —
glass in front of water shows the opaque scene through it, not the
water. Since WP-B4, `[transparency] transmission_steps` raises
the number of copies (see `transparency.transmission-settings`). **Transmission on glTF
models is out of scope:** `[entity.material]` is already a hard error
on models (materials come from the .glb). **MSAA is not a blocker:**
the transmissive node copies `target.main_texture()`, which is the
single-sampled resolve target, so the copy is valid with the engine's
default MSAA 4x cameras (unlike SSAO, which needs `Msaa::Off`).

Example: `scenes/glass.toml` — a glass sphere (`transmission = 1.0`,
`thickness = 0.5`, `ior = 1.52`, `roughness = 0.05`) in front of three
brightly coloured cubes against the day preset. Control:
`scenes/glass-off.toml` (same scene, material table removed).
Measured 2026-11-10 (AMD EPYC 9D25 + lavapipe 25.2.8): glass vs
glass-off `director diff` frame 0 mean_abs_diff 0.3686, 2.72% of
pixels differ; glass frame-0 pinned hash
`aef629b23b7870a3fcc854c84d057a893ec16a7a77273ad65ae406791f40314a`
(registry `transparency.refraction`); render-twice identical.

## Water (`[water]`, loop 10)

One water surface per scene: a subdivided plane displaced every frame
by CPU Gerstner waves, with a `StandardMaterial` using specular
transmission (refraction, ior 1.33) and the PBR specular term for
reflection (sun glint + the `[gi]` sky env map when the scene has
one).

```
[water]
center = [0.0, 0.0, 0.0]  # surface centre [x, y, z]
size = [20.0, 20.0]       # [size] or [x, z] metres
segments = 64             # grid subdivisions per side, 8..=128
color = [10, 60, 74]      # deep-water color, sRGB (dark teal)
roughness = 0.08          # perceptual roughness
transmission = 1.0        # specular transmission
thickness = 0.6           # metres
ior = 1.33                # water
attenuation_color = [10, 60, 74]  # sRGB, default = color
attenuation_distance = 2.0        # metres
wave_amplitude = 0.12     # primary amplitude, metres
wave_length = 2.5         # primary wavelength, metres
wave_speed = 1.2          # phase speed, m/s
wave_direction = [1.0, 0.3] # primary travel direction [x, z]
```

Waves are three fixed Gerstner components: the primary along
`wave_direction`, secondaries at +40° / -55° with 0.5x / 0.25x
amplitude and 0.55x / 0.35x wavelength (fixed phases 1.7 / 3.1). The
TOML knobs scale the whole set; they do not re-author it. Total
steepness Q = 0.35 (GPU Gems convention `Q_i = Q / (k_i * A_i * N)`,
clamped to [0, 1]) gives sharp crests without looping the grid. The
normals are analytic, from the Gerstner partials (unit-tested against
finite differences in `src/water.rs`). Wave time is `frame / 60`, so
frame N of a render shows wave time N/60 s.

The mesh is rewritten every `Update` from the flat grid (never from
its current positions, so a missed frame cannot accumulate drift) and
re-extracted by the render world through the standard changed-asset
path. The water entity carries `NoFrustumCulling`: Bevy does not
update an entity's `Aabb` when its mesh is mutated, so the flat-plane
AABB would go stale as the waves move — and the water is the scene's
ground-like surface, always meant to be rendered. `enabled = false`
is the off switch (the table parses and is otherwise inert). PBR only:
`[water]` on a non-PBR scene is a hard error (the toon/flat shaders
have no transmission/refraction model).

Honest limits. **Reflection is the PBR specular term, not a planar
mirror pass:** Bevy ships no planar-reflection component, and a
second-camera re-render per frame is out of scope for one round. The
surface is one-sided (viewed from above). **Water refracts the opaque
scene only** (see the transparency section: transmissive objects do
not refract each other).

**Water × procedural sky (`[sky]`), stated exactly.** The water's
reflection samples the camera's environment map, and that map exists
only when the scene has `[gi]` — so the interaction depends on which
tables are present:

- **`[water]` + `[sky]` + `[gi]`:** the env map is built from the
  sky's own zenith/horizon gradient
  (`gi::sky_environment_map_gradient`), so the water's reflection
  follows the procedural sky's GRADIENT colours (zenith / horizon /
  ground-darkened). It does NOT follow the clouds or the sun glow:
  the env-map builder uses `sky_radiance` (the gradient model only),
  and neither the cloud texture nor the glow enters the cubemap.
  The visible dome and the reflected gradient are one sky's two
  faces, but they are not the same image.
- **`[water]` + `[sky]` WITHOUT `[gi]`:** there is no env map at
  all, so the water's specular reflection carries NO sky
  contribution — only sun glint from the directional light. The
  dome is still visible directly above the horizon, and it is part
  of the opaque scene, so it still shows THROUGH the water via
  refraction (the transmission texture holds the opaque scene,
  dome included), tinted by `attenuation_color` over `thickness` —
  what you see through the surface is the dome's below-horizon
  colour, not its gradient.
- **`[reflections.probe]`:** a probe's env map is authored from the
  probe preset's sky colour, not from `[sky]` — a probe does not
  carry the procedural sky either.
- **SSR (`[reflections] ssr`) on water:** not verified — whether
  Bevy's screen-space reflections apply to the transmissive water
  material was not established from a source read in this round, so
  no claim is made here. Do not assume the dome appears in the
  water via SSR until that is measured.

Example: `scenes/water.toml` — 20x20 m, 64 segments, waves
(amplitude 0.12 m, wavelength 2.5 m, speed 1.2 m/s), day preset +
`[gi]` sky, three half-submerged coloured cubes whose lower halves
are seen through the surface. 12 frames, so the waves visibly move.
Control: `scenes/water-off.toml` (same scene, no `[water]` table).
Measured 2026-11-10 (AMD EPYC 9D25 + lavapipe 25.2.8): water vs
water-off `director diff` over 12 frames, mean mean_abs_diff
79.2341, ~69.6% of pixels differ in every frame; all 12 water frame
hashes are distinct (waves move); water frame-0 pinned hash
`faa5d4662be45afcc30265f12039267bf3680c71ebddd32ab1989ebf3fac4eb2`
(registry `water.surface`); render-twice identical.
## 12. Procedural sky (`[sky]`, loop 10)

The `[environment]` preset's sky is a flat clear colour: the place
changes, but the sky itself has no gradient, no clouds, no sun glow.
`[sky]` replaces that flat colour with a dome: a big inward-facing
lat-long sphere (radius 40 m, centred on the origin), textured with
an equirectangular image generated in code at `Startup` — no image
files shipped, no shader work per style. Registry entry
`sky.procedural`.

```toml
[environment]
preset = "day"

[sky]
clouds = 0.6
sun_glow = 0.6
```

Semantics, defined:

- **One sky, not two:** the gradient is `gi::sky_radiance` — the
  SAME sky model the GI cubemap uses (zenith / horizon / ground, two
  smoothsteps) — so the visible sky and the GI light agree. When a
  scene has both `[sky]` and `[gi]`, the env map is built from the
  sky's own zenith/horizon (`gi::sky_environment_map_gradient`); a
  `[gi]`-only scene keeps the loop-9 flat sky and its pin. The
  gradient generalisation is byte-identical when zenith == horizon:
  the second blend only starts above y = 0.6, where the first blend
  has already saturated at the horizon. What the water reflects of
  this sky is narrower: only the gradient (not clouds or sun glow),
  and only when `[gi]` is also present — see the water section's
  "Water × procedural sky" paragraph.
- **Defaults are derivations, not tunes:** `horizon_color` defaults
  to the preset sky colour; `zenith_color` defaults to the preset sky
  darkened by 0.5 in LINEAR space (one stop darker — the overhead sky
  seen through less air). The below-horizon colour is the horizon
  darkened by `GROUND_DARKEN` (0.12), the same factor GI uses.
- **Sun glow:** `pow(max(dot(dir, sun_dir), 0), 8)` around the preset
  sun direction, in the disc's colour — a broad halo (~30 degrees),
  not a second disc. The glow is centred on the preset sun
  direction, not the clamped disc position, so glow and disc can sit
  a few degrees apart.
- **Clouds:** the material system's value-noise fBm
  (`material::fbm_value`), periodic in u so the seam wraps, masked by
  `smoothstep(1 - clouds, 1 - clouds + 0.25, fbm)` and faded in over
  the horizon band (`smoothstep(-0.02, 0.15, dir.y)`) so no cloud hangs
  below the horizon. `clouds = 0` is a clean gradient sky, `1` is
  overcast. The clouds are a 2D equirectangular texture, not
  volumetric clouds: they stretch near the poles and have no
  parallax.
- **Rendering, per style:** the dome is unlit in every style (PBR:
  `StandardMaterial { unlit: true }`; toon: `emissive.x = 1` with the
  texture — the shader's emissive mix outputs `base_color * texel`;
  flat: the new `FlatParams.emissive` field, same treatment). The
  dome is `NotShadowCaster`: a 40-metre sphere must never cast a
  shadow onto the scene. Distance fog still applies on top of the
  dome exactly as it applies to the sun disc — in the `foggy` preset
  (density 0.06) the dome reads mostly as the fog colour, which IS
  the preset sky colour, so the scene degrades to today's flat sky
  instead of breaking.
- **Limits:** the dome is fixed at the origin, radius 40 — the camera
  must stay inside it (every shipped scene does; a camera track that
  flies past 40 units would exit the sky). The texture is 512x256,
  generated once at `Startup` (131k fBm evaluations).
- **Hard errors, naming the rule:** `[sky]` needs an `[environment]`
  preset, and is not valid on style `wire` (a textured dome would be
  a wireframe sphere). Unknown keys are a hard error. Every knob is
  range-checked (`sun_glow` / `clouds` in [0, 1], `cloud_scale`
  integer 1..=32, `cloud_octaves` integer 1..=8).

Shipped scenes: `scenes/sky.toml` (day preset, clouds 0.35 at scale
8, sun glow 0.3 — a pure sky shot, the camera aimed up at ~30 degrees
elevation toward the sun's azimuth so the frame spans elevations
~7-52 degrees: horizon blue at the bottom, the zenith blend at the
top, cloud puffs across it, the sun glow in the upper frame) and the
control `scenes/sky-off.toml` (identical minus the `[sky]` table: the
flat preset clear colour). The up-aimed camera is load-bearing: the
default pose looks down 26 degrees, so from it the dome reads only as
its dark below-horizon ground colour and the gradient, clouds and glow
never enter the frame. The example knobs are tuned so each element
reads: the defaults (cloud scale 4, glow 0.6) make 90-degree cloud
blobs that cover the sky and clip the upper frame to white. Pinned
frame-0 raw-pixel hash: `c21e63f23d7637a7f2a98a3a4793c672b0aacd79b66392ae0e349a4f1cfaafdf` (see `mechanisms.toml` `sky.procedural`).

## 13. CPU particle system (`kind = "particles"`, loop 10)

Bevy 0.20 has no built-in GPU particle system. The external plugin
(`bevy_hanabi`) is NO-GO for this engine: it is not in the local
cargo registry cache, the registry is unreachable from this VM
(crates.io 403), its compute-shader simulation uses GPU atomics
(run-to-run ordering is a driver property, not a guarantee), and it
simulates on wall-clock delta time. So particles are CPU entities:
each particle is one ordinary spawned mesh (cube or sphere) whose
transform is a pure function of the frame index, computed from seeded
per-particle parameters. No wall clock, no RNG at runtime, no GPU
state — a particle at frame N is where the formula puts it, on every
run, on every driver. Registry entry `particles.cpu`.

```toml
[[entity]]
name = "rain"
kind = "particles"
position = [0.0, 0.0, 0.0]
seed = 7
area = [10.0, 10.0]

[entity.particles]
effect = "rain"
particles = 80
height = 6.0
```

Semantics, defined:

- **Effects:** six presets over one parametric model — rain
  (falls 9 m/s, stretched 5x cubes, pale blue-grey), snow (falls
  1.2 m/s, white spheres), smoke (rises 0.8 m/s, grey spheres that
  grow 0.6x -> 2x as they rise), fire (rises 1.8 m/s, orange spheres
  that shrink 1.3x -> 0.4x as they burn out and flicker by a
  per-(frame, particle) integer hash), dust (no vertical travel, a
  gentle bob around the middle of the column, tan cubes), speedlines
  (travels 12 m/s along local X, white cubes stretched 12x — see
  "Speed lines" below). Unknown effect names are a hard error
  listing the valid six.
- **The model, per particle:** seeded parameters (home position in
  the emitter footprint, fall/rise speed, phase, size jitter, sway
  amplitude/period) from an integer SplitMix stream over (`seed`,
  emitter, index); position at frame `f` is the seeded motion
  integrated over `f / 24` seconds, wrapped into the emitter column
  (`height`) so the swarm is in steady state from frame 0 (no
  spin-up: frame 0 already shows the full swarm, which is what makes
  a 1-frame pin meaningful). Scale carries the life phase. Rotation
  is identity for the five vertical effects; speedlines rotates the
  streak mesh by the emitter yaw (see "Speed lines" below).
- **Determinism:** `particle_transform` is a pure function of
  (emitter, emitter index, particle index, frame) — unit-tested
  (same inputs -> same transform; rain falls and wraps inside the
  column; smoke rises and grows; fire shrinks modulo flicker; dust
  stays in the column; speed 0 freezes vertical motion). The runtime
  system `animate_particles` runs after `apply_timeline` in the
  update chain and sets every particle's transform from the frame
  tick; a no-op when the scene has no particles.
- **Placement:** one emitter per entity instance (`count`, placed by
  the usual grid/line/scatter rules); each emitter owns `particles`
  particles. The visible swarm is ordinary `SceneEntity` entries
  (unit meshes — the runtime scale carries the size — named
  `{name}#p{global_index}`) carrying a `Particle` component. The
  `#p` prefix keeps particle names out of the emitter-instance
  namespace (`{name}#{i}`), so a two-emitter scene cannot collide.
  The emitter footprint (`area`) is rotated by the entity yaw.
- **Limits (documented, not hidden):** there is no per-particle
  colour or opacity animation — one shared material per emitter, and
  this engine has no transparency model for particles — so fire does
  not cool from yellow to red and smoke does not fade out; size is
  the only life-phase channel. Particle count is capped at 200 per
  emitter (a draw call per particle on lavapipe). Emitters are static
  in this round.
- **Hard errors, naming the rule:** tracks on individual particles
  are a parse-time hard error (the particle system owns those
  transforms); `outline = true` on a particles entity is a hard
  error (a shell on every particle would double the draw calls and
  read as black blobs); non-uniform `scale` is a hard error (it
  multiplies particle size only); `particles` must be an integer in
  1..=200, `height` finite and > 0, `speed` finite in [0, 10], `size`
  one value, finite and > 0. `[entity.particles]` on a non-particles
  kind (and `[entity.heightmap]` on a particles kind) is a hard
  error.

Shipped scenes: `scenes/particles-rain.toml` (13 frames; rain falls
9 m/s, so the column turns over in ~16 frames — frame 12 is
mid-flight, the pinned frame) and the control
`scenes/particles-rain-off.toml`, plus one-frame proofs
`scenes/particles-snow.toml`, `scenes/particles-smoke.toml`,
`scenes/particles-fire.toml`, `scenes/particles-dust.toml`. Pinned
frame-12 raw-pixel hash (rain): `59ca46ad59f2af72fa12bc58580750d1abff7125b19bc1f79863d59f8adc3b36` (see `mechanisms.toml`
`particles.cpu`).

### Speed lines (`particles.speedlines`, loop 15)

A sixth particle preset for manga motion streaks, on the same CPU
system — no new table, no new entity kind. Registry entry
`particles.speedlines`.

```toml
[[entity]]
name = "speedlines"
kind = "particles"
position = [0.0, 0.0, 0.0]
rotation = [0.0, 90.0, 0.0]   # yaw aims the streak travel direction
seed = 7
area = [12.0, 3.0]            # [travel extent, depth cross-section]
size = [0.05]                 # streak thickness (cross-section)

[entity.particles]
effect = "speedlines"
particles = 120
height = 2.0                  # vertical cross-section extent
speed = 1.0                   # multiplier over the 12 m/s base
```

- **Box re-reading:** for `speedlines` the emitter box is re-read
  as `area[0]` = travel extent along local X, `height` = vertical
  cross-section extent, `area[1]` = depth cross-section extent.
  `origin` (entity position) is the base of the box: streaks occupy
  `origin[1] .. origin[1] + height` vertically. Travel is along
  local +X, yaw-rotated by the emitter yaw (yaw 90° maps local +X
  to world −Z). An author copying the rain scene's
  `area = [10, 10], height = 6` would get a 10 m travel extent ×
  6 m tall × 10 m deep box of streaks — valid but big.
- **The `stretch` knob:** `stretch` in `[entity.particles]` sets
  streak length = thickness × stretch. Per-effect defaults: rain
  5.0 (the loop-10 hard-coded value, made explicit — the rain pin
  does not move), speedlines 12.0. Omitted = the per-effect
  default; explicit on rain / speedlines = override. Setting
  `stretch` on snow / smoke / fire / dust is a hard error naming
  the rule. `stretch` must be finite and > 0, no upper bound.
- **Yaw rotation:** `particle_transform` returns a rotation —
  identity for the five vertical effects, the yaw rotation for
  speedlines — so the stretch lies along the travel direction.
  The golden-values unit test proves the five existing transforms
  do not move.
- **Colour:** the preset white is the default; an entity `color`
  overrides it (black streaks: `color = [0, 0, 0]`).
- **Motion:** base speed 12.0 m/s, per-particle 0.7–1.3×, wrapped
  into the travel extent, so the swarm is in steady state from
  frame 0; `speed = 0` freezes the streaks in place. Sway is
  forced to 0 for speedlines (straight streaks).
- **Probes (loop 15, numbers in `mechanisms.toml`
  `particles.speedlines` notes):** SL-2 cel read PASS (median
  streak-centre luminance 255.0, shadow-band share 0.97% — no
  emissive fallback needed); SL-3 thickness PASS (median 4.0 px
  at the shipped `size = [0.05]`, bar ≥ 2 px); SL-4
  speedlines + motion blur together PASS (no crash, neither
  mechanism silently disabled: D1 3.4579 / 13.49%, D2 2.6553 /
  15.47% at frame 12). A2 elongation caveat: median
  connected-component elongation is 2.75× against a 3× bar —
  the shortfall is the bar, not the mechanism (foreshortening
  caps an isolated streak at ~2.7× here; the least-fragmented
  components score 3.73× median).

Shipped scenes: `scenes/particles-speedlines.toml` (13 frames,
toon, pinned frame 12) and the control
`scenes/particles-speedlines-off.toml`. Pinned frame-12
raw-pixel hash: `5fb7829f5a71b5659e697506dfb6aab68aaa74245885dc930d194359bba10094`
(see `mechanisms.toml` `particles.speedlines`).

## 14. Heightmap terrain (`kind = "heightmap"`, loop 10)

The existing `kind = "terrain"` kit is a flat plane plus five seeded
hills — a backdrop, not terrain. A heightmap is a grid mesh whose
vertices are displaced by the material system's value-noise fBm
(`material::fbm_value`), so the hills are continuous, tile seamlessly
(the fBm period wraps exactly across the mesh), and are a pure
function of (`seed`, `noise_scale`, `octaves`, `amplitude`,
`resolution`). No heightmap files are shipped; the mesh is built in
`Startup` from the `[entity.heightmap]` knobs. Registry entry
`terrain.heightmap`.

```toml
[[entity]]
name = "hills"
kind = "heightmap"
position = [0.0, 0.0, 0.0]
seed = 7
size = [20.0, 20.0]

[entity.heightmap]
amplitude = 1.5
resolution = 48
noise_scale = 4
noise_octaves = 3
```

Semantics, defined:

- **Heights:** `height_at(u, v) = (fbm(u * noise_scale, v *
  noise_scale, seed, noise_scale, octaves) - 0.5) * 2 * amplitude`,
  so heights span [-amplitude, +amplitude] around the entity's y.
  Opposite edges agree exactly (u=0 and u=1 are the same lattice
  point), so two terrains side by side meet. The mesh vertex at
  (u, v) has exactly the height `height_at` reports, so the mesh and
  the placement formula cannot disagree — `height_at` is public for
  exactly that: `y = height_at(u, v) * scale.y + position.y` for a
  point at `(position.x + (u - 0.5) * size.x * scale.x, position.z +
  (v - 0.5) * size.z * scale.z)`.
- **Mesh:** a (resolution+1)^2 grid over [-width/2, width/2] x
  [-depth/2, depth/2], planar UVs [0, 1] across the mesh, smooth
  normals from `Mesh::compute_normals` (a pure function of vertex
  positions + index order). Winding is up-facing (south x east =
  +y); the opposite order faces down and renders black from above.
  Default resolution 48 (2401 vertices, 4608 triangles, one draw
  call); range 8..=128.
- **Materials:** a heightmap takes `[entity.material]` like any
  shape (albedo noise tiles the terrain; a normal map gets tangents
  like any shape). Terrains cast shadows (hills shadow valleys) and
  carry a TimelineTarget, so tracks can move them.
- **Colour:** the entity's `color` IS the terrain's base colour
  (sRGB, default grass green `[90, 160, 80]`), exactly like any
  shape's colour — it is not ignored. It is the material's base
  colour in every style (PBR: `StandardMaterial::from(color)`; toon /
  flat: the style's base colour), and an `[entity.material]` albedo
  texture MULTIPLIES it (Bevy's `base_color_texture` multiplies
  `base_color`; the toon shader multiplies the cel bands by the
  sampled texel). So `color = [255, 255, 255]` shows the albedo noise
  un-tinted, `color = [90, 160, 80]` (the default) tints it green,
  and no `[entity.material]` table means a flat base colour. Setting
  `color` never errors and never silently drops: it always reaches
  the material.
- **Limits (documented, not hidden):** entities do NOT snap to the
  terrain height in this round — a house or tree placed on a
  heightmap sits at its authored y (usually 0) and will float over
  valleys or sink into hills. Placing things on the terrain is the
  author's job (sample the heightfield: `height_at` is public for
  exactly that, and the formula is above). The mesh is one draw call
  and one material; there is no LOD, no texture splatting by
  slope/height, and no erosion — the fBm field is the terrain.
- **Hard errors, naming the rule:** `outline = true` is a hard error
  (the heightmap is an open mesh; a shell would be coplanar with the
  surface); `size` needs 1 value [size] or 2 values [width, depth];
  `amplitude` finite and >= 0 (0 = flat); `resolution` integer
  8..=128; `noise_scale` integer 1..=32; `noise_octaves` integer
  1..=8. `[entity.heightmap]` on a non-heightmap kind (and
  `[entity.particles]` on a heightmap kind) is a hard error.

Shipped scenes: `scenes/terrain-heightmap.toml` (20x20 m, amplitude
1.5 m, seed 7, white sphere floating at y = 2.2 — above the 1.5 m
maximum height, since entities do not snap in this round) and the
control `scenes/terrain-heightmap-off.toml` (the flat `kind =
"terrain"` kit instead: the diff is the displacement itself).
Pinned frame-0 raw-pixel hash: `b3266c0f563770e6737433e63dc1ce2da5303dc2b4082cb3f789a0ce1e51d29a` (see `mechanisms.toml`
`terrain.heightmap`).
## Shader patches (`[shader-patch]`, loop 11)

An onBeforeCompile-style mechanism: agents patch shaders by declaring
one `[shader-patch]` table per scene — a hook name, a WGSL snippet,
and up to 8 declared scalar uniforms — without editing engine source.
The snippet is validated at parse time (banned words, then a real
naga WGSL compile-check), spliced into a generated copy of the target
shader at render time, and the render runs that copy. No patch = no
generated file, no changed pipeline, bit-identical renders.

### The hooks (three, small and explicit)

| Hook | Styles | Where the snippet lands | What it sees |
| --- | --- | --- | --- |
| `toon.fragment_color` | toon only | `toon.wesl` `fragment()`, just before the final `return`, after fog | Final fragment colour |
| `flat.fragment_color` | flat only | `flat.wesl` `fragment()`, just before the final `return`, after fog | Final fragment colour |
| `post.color` | any (this is the PBR-compatible hook) | Fullscreen pass LAST in the post chain (after tonemapping + blit, after film grain) | Final frame colour |

### The table

```toml
[shader-patch]
hook = "toon.fragment_color"
code = """
color = mix(color, vec3<f32>(1.0, 0.2, 0.2), tint * (0.5 + 0.5 * sin(patch_frame * 0.5)));
"""

[shader-patch.uniforms]
tint = 0.6
```

- `hook` (required): one of the three names above. Unknown hook is a
  hard error listing the known hooks. A material hook on the wrong
  style is a hard error naming the hook and the style
  (`toon.fragment_color` needs toon, `flat.fragment_color` needs
  flat); `post.color` works in every style.
- `code` (required): straight-line WGSL statements. Empty code is a
  hard error (an empty patch would be a silent no-op); over 4096
  bytes is a hard error. Unknown keys in the table are hard errors
  naming the key (`deny_unknown_fields`, like `[style-params]`).
- `[shader-patch.uniforms]` (optional): name → number, max 8, each
  finite. Integer values parse exactly like floats (`tint = 1` is
  `1.0`); a non-number value is a hard error naming the uniform.
  Uniform names must be valid WGSL identifiers and must not collide
  with the snippet inputs (`color`, `patch_frame`, `in`, `material`,
  `view`, `uv`) or WGSL keywords/types — a collision is a hard error
  naming the name. Slot order is alphabetical (TOML table order is
  not significant).

### The snippet contract

The snippet may read:

- `color: vec3<f32>` — the colour to transform. Material hooks: the
  fragment colour in LINEAR space, post-fog (post-lighting,
  post-ambient, post-SSAO, post-fog — the finished fragment colour
  before tonemapping). Post hook: the frame colour in LINEAR space
  (the sRGB-decoded tonemapped frame — see "Colour space" below).
- `patch_frame: f32` — the frame index (0-based, the scene frame, so
  frame-range shards agree with full renders).
- Its declared uniforms, each a `let f32`.
- Material hooks only: `in` (`VertexOutput`: `position`,
  `world_position`, `world_normal`, `uv`), `material` (the style's
  params struct: `ToonParams` / `FlatParams` fields), `view`
  (`world_position`, `exposure`, `viewport`).
- Post hook only: `uv: vec2<f32>` — the fullscreen uv (see "Post-hook
  `uv` coordinate space" below: [0, 1] x [0, 1], origin top-left, y
  increases downward).

The snippet may assign only to `color` and its own locals. Its own
locals may be declared with EITHER `let` or plain `var` — both are
ordinary function-scope locals and both pass validation (the
colour-space example below uses `var aim` / `var lin`); only
`var<...>` with an address-space annotation (`var<private>`,
`var<uniform>`, …) is a hard error, naming the construct. It may
NOT: declare functions or structs, loop (`for` / `while` / `loop` /
`switch`), `return` / `break` / `continue`, `discard`, sample
textures (`textureSample` / `textureLoad` / …), take derivatives
(`dpdx` / `dpdy` / `fwidth`), use `@` attributes or preprocessor
directives, or declare address-space variables (`var<…>`). `if` /
`else` on frame/uniform values is allowed. Every violation is a hard
error naming the word or construct — the check runs at parse time, so
`director render` and `validate_scene` / `validate_shader_patch`
reject a bad patch before any GPU work runs.

### Determinism

A patch is a pure function of the frame index and its declared
uniforms — nothing else. There is no wall-clock input anywhere: the
frame index reaches the shader through the engine's `FrameTick` (the
only clock), written into every toon/flat material once per frame, and
through `RenderFrameTick` (saved frame N + 1, the same in full,
sharded and strided renders since WP-G) for the post pass. Uniform values are fixed
for the render. Mentions of wall-clock time or unseeded randomness
(`time`, `clock`, `random`, `rand`, `now`, `date`) are hard errors
naming the word, and any use of an undeclared uniform is a hard error
naming it (naga reports it as an unknown identifier).

### Colour space (post hook)

The post hook sees LINEAR colour: `textureSample` on the sRGB-encoded
main texture decodes to linear, and the render-target store
re-encodes — so an identity snippet (`color = color;`) is bit-exact
(proven: it reproduces the unpatched hash exactly). A display-space
round trip through `linear_to_srgb` / `srgb_to_linear` is NOT
bit-exact (two transcendentals), so the template deliberately does no
conversion. To aim at a display value `d` (0..1 sRGB), convert it in
the snippet:

```wgsl
// sRGB display value -> linear, inline (snippets cannot declare
// functions — `fn` is banned — so write the conversion per channel).
var aim = vec3<f32>(0.5, 0.2, 0.8); // display values you aimed at
var lin = aim / vec3<f32>(12.92);
if aim.x > 0.04045 { lin.x = pow((aim.x + 0.055) / 1.055, 2.4); }
if aim.y > 0.04045 { lin.y = pow((aim.y + 0.055) / 1.055, 2.4); }
if aim.z > 0.04045 { lin.z = pow((aim.z + 0.055) / 1.055, 2.4); }
color = mix(color, lin, tint);
```

Or mix toward a linear constant directly (the shipped example mixes
toward `vec3<f32>(1.0, 0.9, 0.2)` in linear space). Endpoints 0.0 and
1.0 are the same in both spaces; mid-tones are not (0.5 display ≈
0.214 linear).

### Post-hook `uv` coordinate space

The post hook's `uv` is the fullscreen uv from Bevy's
`fullscreen_vertex_shader` (the same vertex shader the grain pass and
the blit use), and the template samples the main texture with it — so
`uv` and the sampled frame agree texel for texel:

- **Range:** `uv.x` and `uv.y` are both in [0, 1] across the visible
  frame. (The fullscreen triangle's offscreen vertices carry uv 2.0;
  those texels are never in the visible frame.)
- **Origin:** `uv = (0, 0)` is the TOP-LEFT pixel of the saved frame;
  `uv = (1, 1)` is the BOTTOM-RIGHT pixel.
- **y direction:** y increases DOWNWARD: `uv.y = 0` is the top row,
  `uv.y = 1` is the bottom row. `uv.y < 0.5` is the top half of the
  frame, `uv.y >= 0.5` the bottom half.
- **u direction:** `uv.x = 0` is the left column, `uv.x = 1` the right
  column.

So a vignette centred on the frame is `distance(uv, vec2<f32>(0.5,
0.5))`, a top-half / bottom-half split is `uv.y < 0.5`, and a
left-to-right gradient is `uv.x` — no flip is needed. (Do not confuse
this with a material hook's `in.uv`: that is the MESH's uv attribute
(the heightmap's planar [0, 1], a shape's own mapping), not the
screen. The two `uv`s are different coordinates that happen to share
a name.)

Verified against the vendored Bevy 0.20.1 source
(`bevy_core_pipeline/.../fullscreen_vertex_shader.wesl`: "The
top-left has UV 0,0, the bottom-left has 0,2, and the top-right has
2,0. This means that the UV gets interpolated to 1,1 at the
bottom-right corner of the clip-space rectangle that is at 1,-1 in
clip space") and empirically: a post patch `color = vec3<f32>(uv.x,
uv.y, 0.0);` renders a frame whose corners read top-left black,
top-right red, bottom-left green, bottom-right yellow.

### How it is built (for the next engineer)

- Validation (`src/shader_patch.rs`, single entry point
  `validate_patch`, used by the scene loader, the MCP
  `validate_shader_patch` tool, and `prepare_patch` alike): banned
  scan, then a naga parse + validate of the snippet inside a
  synthetic WGSL wrapper declaring exactly the names the real splice
  puts in scope (`in`, `material`, `view`, `patch_frame`, the uniform
  `let`s). The generated shaders themselves are WESL and cannot be
  parsed by naga; the fixed templates are covered by the pinned
  example renders instead.
- Generation: material hooks copy the base shader
  (`assets/shaders/toon.wesl` / `flat.wesl` — never edited), append
  three trailing uniform fields (`patch_a/b/c`: frame + 8 uniform
  slots) to the params struct, and insert the prelude + snippet
  before the fragment's final return. The file lands in
  `assets/shaders/generated/` (gitignored) under a deterministic name
  (hash of hook + code + uniform names — values live in uniforms, not
  in the file). The material's `fragment_shader()` returns the
  generated path only when the process-wide static for this render
  names it (set in `prepare_patch`, cleared at the top of every
  `run_unified` — the MCP server reuses one process, so state must
  never leak across renders). The post hook fills a fixed fullscreen
  template (same bind-group shape and placement as the film-grain
  pass) and runs through its own pipeline + 48-byte uniform buffer.
- The material uniform structs (`ToonParams` / `FlatParams`) gain the
  three trailing `vec4` fields, appended last so the layout of every
  existing field is unchanged; the base shaders never declare them.
  An identity patch reproduces the unpatched hash exactly for both
  material and post hooks (checked in `scripts/check-mechanisms.py`),
  which is the proof the splice is inert by itself.
- MCP: `validate_shader_patch` (validate without rendering) and
  `render_scene`'s optional `shader_patch` argument (same three
  fields as the TOML table). An inline patch conflicts with a
  `[shader-patch]` table already in the scene — one patch per render,
  a -32602 error naming the conflict. `describe_scene` reports the
  scene's patch (hook + uniforms) or null.

### Worked example

```toml
# scenes/shader-patch-toon.toml — red tint that ramps with the frame.
name = "shader-patch-toon"
style = "toon"
duration_frames = 24
# ... sphere + disc + point light + static camera (as spec-sphere-toon.toml)

[shader-patch]
hook = "toon.fragment_color"
code = """
color = mix(color, vec3<f32>(1.0, 0.2, 0.2), tint * (0.5 + 0.5 * sin(patch_frame * 0.5)));
"""
[shader-patch.uniforms]
tint = 0.6
```

Frame 0 mixes 30% red, frame 2 mixes 55% — all three frames of the
example differ, and frame 2 is the pin
(`58eb77d7e3a112cdd202699ea806aba190bbe00f2541e166346c95324a4b0b1f`).
The flat example mixes toward blue at 0.5
(`e0e16a1d5a2570b5f06ca4ef9f0108ccf72bb8a1326dfe7b596c2de8adc36392`);
the post example warms a PBR sphere toward yellow in linear space
(`6ee1fbeeb13d7e68d8d85f5eb98e21101da934383294d0d2545a656a13c7a66f`).

### Known limits / NO-GOs (documented, not dropped)

- **Vertex-transform hook: NO-GO this round.** Toon/flat use Bevy's
  default mesh vertex shader; a custom vertex stage would need a new
  material vertex shader + pipeline key per style. The fragment-colour
  hooks cover grading, tinting and frame-driven effects; a vertex
  hook is a future mechanism.
- **PBR fragment hook: NO-GO.** Bevy owns `pbr.wesl`; forking it is
  out of scope. `post.color` is the PBR-compatible hook (and works in
  every style).
- **Pre-lighting splice: NO-GO this round.** The fragment-colour hook
  already covers the colour-grading use cases; a pre-lighting point
  would need per-style intermediate names (`n_dot_l`, cel bands,
  Lambert term) in the contract. Future hook candidate.
- **One patch per scene.** Multiple patches (e.g. one per entity, or
  a material patch + a post patch together) are not supported; the
  second table would be a second `[shader-patch]` table, which TOML
  forbids, and the MCP inline patch conflicts with a table already
  in the scene. Per-entity patches are future work.
- **No runtime watchdog on post-pipeline readiness: LANDED in loop
  12 (gaps).** See "Post-pipeline readiness watchdog" below: a
  compile failure now panics during pre-roll with the shader error,
  and a pipeline that never becomes ready fails the render at the
  first saved frame (`AppExit::Error(2)`). The grain pass still has
  the old silent-skip shape — the same drew-flag pattern would cover
  it, but that is a follow-up, not this item.
- **Snippet surface is fixed.** Only the `in` / `material` / `view`
  fields listed in the contract above are available; other Bevy
  uniforms (shadow maps, cluster buffers, fog) are not in scope.
  A snippet reaching for one gets a naga "no field" error — use a
  material hook's `color` (which already includes fog, shadows, AO)
  or a post hook instead.
### Post-pipeline readiness watchdog (loop 12)

The loop-11 open item, landed. The failure it closes: if the
generated post shader failed to compile, its pipeline would never
become available and `director_shader_patch` would return early every
frame — the render then completed exit 0 with unpatched frames, a
silent no-op (reproduced in the loop-12 spike with
`DIRECTOR_TEST_BREAK_POST_SHADER=1`: exit 0, frame hash identical to
the unpatched hash `aac74b4f…`, no diagnostic). The hole was that
`PipelineCache::get_render_pipeline` returns `None` for `Queued`,
`Creating` AND `Err` alike, so "still compiling" and "failed to
compile" were indistinguishable at the call site. The watchdog uses
the distinct signal that does exist —
`PipelineCache::get_render_pipeline_state` (`Queued` / `Creating` /
`Ok` / `Err(ShaderCacheError)`, Bevy 0.20.1) — in two halves:

1. **Compile failure → panic during pre-roll.** If the pipeline
   state is `Err`, `director_shader_patch` panics immediately with
   the shader error (`director shader-patch post-pipeline watchdog:
   the post.color pipeline failed to compile: …`). A panic here is
   contained: the CLI exits 101, the MCP server turns the
   `spawn_blocking` `JoinError` into a failed tool call and stays
   alive. This is the realistic failure mode (a broken generated
   shader / a template regression — the snippet itself still
   naga-validates, so the failure is the engine's, not the patch's).
2. **Never ready → fail at the first saved frame.** If the pipeline
   never becomes ready (still `Queued` / `Creating` — e.g. the
   generated file vanished mid-render), the pass keeps skipping and
   the main world's `save_captured_frames` refuses the render with
   `AppExit::Error(2)` when the first frame is saved with the drew
   flag still clear. The flag is a process-wide `AtomicBool`
   (`shader_patch::post_patch_drew`), set by the pass after each
   successful draw and reset after every check, so each saved frame
   is judged on its own render. `Queued` / `Creating` on a pre-roll
   frame is normal (shader compilation is async) and is not a
   failure — only a captured frame rendered without the patch fails.

Residual gap (documented, not hidden): the never-ready half is
checked per saved frame, so it fires on the first captured frame —
one unpatched frame is already on disk when it fires, but the render
exits non-zero and no caller treats it as success. The grain pass
has the same silent-skip shape as the post pass had; the same
drew-flag pattern would cover it, but that is a follow-up.

Test hooks (test-only env vars, never set in normal use — the
`DIRECTOR_TEST_STALL` precedent): `DIRECTOR_TEST_BREAK_POST_SHADER=1`
appends invalid WGSL to the generated post shader (exercises half 1);
`DIRECTOR_TEST_POST_PIPELINE_NEVER_READY=1` makes the pass skip
every frame as if the pipeline never became ready (exercises half
2). Both are gated in `check-mechanisms.py` (`check_shader_patch`
§7): a broken shader must fail the render, and a never-ready
pipeline must fail it with exit code 2.

## 15. Trust mechanisms (loop 11, Team T)

The user said it plainly: "信任很重要，哈希一致的意义在于 agent
对引擎的信任" — trust is the point of hash consistency. Loop 10
proved the pins are host-bound (same binary, orbit `4c1a8334…` on
AMD EPYC 9D25 vs `bf7d15b5…` on Intel Xeon Platinum 8321HC). Two
mechanisms turn that from a trap into a story. Neither weakens the
exact-hash gates: the lavapipe pins still pass/fail exactly as
before, on the same host.

### 15.1 Perceptual verification (`trust.perceptual-verify`)

`director verify <dir-a> <dir-b>` compares two render directories
frame by frame and prints PASS/FAIL. Two metrics per frame, over
the decoded raw RGBA pixels:

- **SSIM** — structural similarity on luminance (Rec. 709),
  mean over non-overlapping 8×8 windows, C1 = (0.01·255)²,
  C2 = (0.03·255)² (the Wang et al. constants). 1.0 = identical.
- **mean abs diff** — mean absolute per-channel difference,
  0–255 (the existing `director diff` metric).

PASS iff every compared frame has SSIM >= `--ssim-min`
(default **0.99**) AND mean abs diff <= `--mean-abs-max`
(default **1.0**), with no missing/mismatched frames. Exit 0 on
PASS, 1 on FAIL (including missing/mismatched/empty, which are
structural failures, not perceptual ones). No contact sheet is
written — use `director diff <dir-a> <dir-b> --perceptual` for the
same SSIM column + `verify:` verdict line with `diff`'s unchanged
exit contract (a diff is a report, not a test).

Measured calibration (2026-11-10, AMD EPYC 9D25, release binary,
orbit frame 0, 640×360, 6-frame renders; perturbations applied to
frame 0 only):

| Case | SSIM | mean abs | Verdict |
| --- | --- | --- | --- |
| Identical re-render | 1.000000 | 0.0000 | PASS |
| One pixel ±1 LSB (the film flicker case) | 1.000000 | 0.0000 | PASS |
| ±1 LSB on 10% of pixels | 0.998384 | 0.0748 | PASS |
| +1 LSB on every pixel | 0.999353 | 0.7500 | PASS |
| ±2 LSB on every pixel | 0.939074 | 1.5000 | FAIL |
| +5 LSB on every pixel | 0.986159 | 3.7500 | FAIL |
| PBR vs toon, same scene | 0.243387 | 155.0295 | FAIL |
| Orbit vs meadow | 0.332933 | 104.5701 | FAIL |

Why 0.99 / 1.0: every PASS case has SSIM >= 0.998 and mean abs
<= 0.75; every FAIL case has SSIM <= 0.986 or mean abs >= 1.50.
The SSIM margin is thin on the fail side (+5 LSB everywhere
misses 0.99 by 0.004), but the mean-abs guardrail has a 2× margin
there (3.75 vs the 1.0 ceiling), and the two metrics must BOTH
pass — a uniform brightness shift that SSIM nearly forgives is
caught by mean abs, and a structured change that mean abs might
miss is caught by SSIM. The intended use is cross-host
(AMD vs Intel) and web-vs-lavapipe comparison, where the expected
difference is lavapipe rounding at the ±1 LSB scale — the
0.998384 / 0.0748 row is the model for that, and it passes with
room to spare.

**Open item — the literal AMD/Intel pair test was NOT possible.**
No Intel-host frame exists anywhere searchable: the loop-9 and
loop-10 backup tarballs were scanned frame by frame (56
orbit/probe frame-0 candidates in loop-10, all AMD raw hash
`4c1a8334…`), and all 565 `frame_000000.png` files in `renders/`
were raw-hashed — zero match `bf7d15b5…`. The Intel window
(2026-11-10, ~16:55 UTC to the 4th restart) left raw hashes in
the loop-10 log but no stored frames. The metric is therefore
validated on synthetic perturbations of known size plus
clearly-different scenes. The first Intel-host render of orbit
must be run through `director verify` against the AMD render
before anyone claims the cross-host story is proven end to end.

Limits: SSIM is luminance-only — a colour shift that preserves
luminance is invisible to it (that is what the mean-abs guardrail
is for). The metric compares PNG frames, so it works on any two
frame sets (native or web) without rendering.

### 15.2 Render manifest (`trust.render-manifest`)

Every `director render` writes `manifest.json` next to the
frames (one extra file; frame files, `--hash` output,
determinism and `finish` are untouched). Schema version 2 (schema 0/1 manifests
still verify with an `unchecked` note — see "Image inputs (schema
2)" below):

| Field | Content |
| --- | --- |
| `schema_version` | 2 |
| `engine.name` / `engine.version` | `director` / crate version (0.1.0) |
| `engine.git_commit` | Commit at BUILD time (`build.rs` bakes `git rev-parse HEAD`; `unknown` when git is unavailable) |
| `environment.host_cpu` | First `model name` line of `/proc/cpuinfo` |
| `environment.os` / `environment.arch` | e.g. `linux` / `x86_64` |
| `environment.driver` | `lavapipe (mesa-vulkan-drivers <version>)`, version from `dpkg-query` |
| `inputs.scene_file` / `inputs.scene_hash` | Scene path as given + SHA-256 of its bytes (inline MCP scenes hash the TOML text, `scene_file` null) |
| `inputs.assets` | SHA-256 of every shipped asset (`assets/models/*.glb`, `assets/shaders/*`), keyed by relative path |
| `render.frames` / `width` / `height` | As requested (scene length, not sampled count) |
| `render.stride` / `frame_range` / `pre_roll` / `style` | As requested; `style` null on demo/timeline paths |
| `render.seed` | Always `null` — the engine has no RNG seed; deterministic by construction, and the absence is recorded, not omitted |
| `frames[]` | `{file, raw_hash}` per saved frame, in order (same hash `render --hash` prints) |
| `generated_unix_secs` | Wall-clock seconds at write time (provenance only — never hashed) |

`director render … --print-manifest` also prints the manifest
JSON to stdout after the render. `director verify-manifest
<renders-dir>` checks it in three tiers, in order:

1. **Environment** — manifest host CPU / driver / git commit /
   version vs the current host. A mismatch is `ENV-MISMATCH`
   (exit 2): the pixels may be fine, they were just rendered
   somewhere else. Hashes are NOT compared on this path.
2. **Inputs** — the scene file, if it still exists at the
   recorded path, must hash to the recorded value. A missing
   scene file is reported as `unchecked`, not a failure (renders
   travel; the scene file may not have travelled with them).
3. **Frames** — every recorded frame must exist and its decoded
   raw RGBA pixels must hash to the recorded value. Disagreement
   is `MISMATCH` (exit 1). Agreement on all tiers is `MATCH`
   (exit 0).

MCP: `get_render_manifest {renders_dir}` returns the full
manifest plus the same three-tiered verification (`MATCH` /
`ENV-MISMATCH` / `MISMATCH`). It never renders. A directory with
no manifest is an MCP -32602 error.

Registry pins are (manifest → hash) tuples:
`scripts/check-mechanisms.py` verifies each pinned example's
manifest environment BEFORE comparing its hash, and reports an
environment mismatch as `ENV-MISMATCH` (check exit code 2 when
that is the only problem), distinctly from a pixel `FAIL`
(exit 1). A render that wrote no manifest is a FAIL, not an
env mismatch — every render must write one.

### Image inputs (schema 2)

Schema 2 adds `inputs.images`: an object mapping each image file the
scene references (material texture maps and light cookies, canonical
absolute path) to the SHA-256 of its bytes, sorted by path. The field
is always present in a schema-2 manifest (`{}` when the scene
references no image file). `director verify-manifest` checks it in
Tier 2, after includes: a changed image is `MISMATCH` (exit 1); a
missing image (or a path that is a directory, or a dangling symlink)
is `unchecked`, never a failure; a present-but-unreadable image is
`MISMATCH`. A schema-2 manifest with the `images` key deleted or null
is `MISMATCH` (`images: field missing from a schema 2 manifest`).
Schema 0/1 manifests predate image hashing: they verify with an
`unchecked` note naming their schema version, and the image check is
skipped. A manifest with a schema version newer than 2 also skips the
image check with an `unchecked` note. A render directory that travels
without its images reports every image as `unchecked`: writer-produced
canonical absolute keys cannot resolve to a same-named file elsewhere.
A hand-edited manifest with a relative image key is reported as
`unchecked` without resolution; and if the same absolute
path happens to exist on the verifying host, the file at that path is
re-checked (MATCH or MISMATCH on its bytes) — a same-path re-check, not
a verification of the render's inputs.
## 16. Web build (WASM, loop 11)

The engine also builds for the browser — as a **preview**, not as a
second renderer. Registry entries: `web.build`, `web.determinism`,
`web.no-mcp` (kind `web`, `verify = "skip"`: the native
`check-mechanisms.py` runs the native binary on lavapipe and cannot
verify a browser build; the web build is verified by
`scripts/setup-web.sh` plus a live-browser check, which is still an
open item).

**Build and serve.** One-time machine setup, then build + glue:

```sh
./scripts/setup-web.sh   # wasm std for Rust 1.99.1 + wasm-bindgen-cli 0.2.130, then build + glue
cd web && python3 -m http.server 8000   # open http://localhost:8000/
```

The commands, spelled out: `cargo build --release --target
wasm32-unknown-unknown --lib`, then `wasm-bindgen --target web
--out-dir web/pkg target/wasm32-unknown-unknown/release/director_web.wasm`.
The page is `web/index.html`: one `<canvas id="director">`, one
module script importing the glue. No bundler, no trunk, no wasm-pack;
no COOP/COEP headers (single-threaded, no SharedArrayBuffer).

**Backends.** WebGPU (`navigator.gpu`, via the `bevy/webgpu`
feature) is primary; WebGL2 (via `bevy/webgl2`) is the fallback
candidate — the web runner requests `BROWSER_WEBGPU | GL`. Director
currently enables both features; before loop 11 it enabled neither,
so a wasm build would have had no web backend at all. Whether wgpu
actually falls back to GL when `navigator.gpu` is absent is
**unverified without a browser**. Director issues no compute work
(no storage buffers, no atomics, no compute dispatches — the particle
system is CPU-side by design), so WebGL2's lack of compute is not a
blocker; SSAO, SSR (deferred path, with Bevy's WebGL2 G-buffer
padding), CSM, volumetric fog, MSAA/FXAA and the custom toon/flat
fragment shaders are all expected to run on both backends, and all
still need a live-browser check per backend.

**How a scene reaches the web build.** There is no filesystem in a
browser: JS passes the TOML text into the wasm export
(`director_start(toml)`), and the same
`scene_file::parse_scene_text` the CLI uses parses it inside wasm.
`director_start_demo()` runs the M1 demo; `director_start_default_scene()`
runs the embedded `scenes/orbit.toml` (`include_str!`, so the demo
page needs no fetch). The preview loops the scene's frames
(`FrameTick` advances once per rendered frame and wraps at the scene
length). `.glb` models are conditional, not landed: Bevy's web asset
reader plausibly fetches `assets/` over HTTP when served, but it is
unverified, so the shipped demo is procedural-only.

**Determinism — read this before trusting anything on web.**
The scene *function* is deterministic on web (frame N is a pure
function of `FrameTick`, the same code as native), but the *pixels*
are not hash-deterministic across GPUs, drivers, or browsers
(rasterisation, WGSL→GLSL vs WGSL→native compilation, MSAA resolve,
SSAO noise, tonemapping precision all vary). The pinned-hash
criterion stays on native lavapipe only. **No web entry carries an
`example_hash`, and none may be added** without a
same-machine/same-browser re-baseline protocol that does not exist
yet. The web build is preview-only for verification: a way to *see*
a scene, not to *verify* it.

**What is NOT on web (by verdict, not by omission).** No MCP server
(stdio does not exist in a browser; tokio pulls `mio`, which has no
wasm target — a WebSocket replacement would need a server-side bridge
and is future work, not faked here), no CLI, no `doctor` / `finish` /
`diff`, no headless PNG/hash pipeline (blocking `map_async` poll and
`process::exit` cannot run on the browser event loop). The library
crate (`src/lib.rs`, entry `src/web.rs`) therefore excludes
`mcp`/`finish`/`diff`; `tokio`, `rmcp` and `schemars` are
native-only dependencies in `Cargo.toml`.
## 17. Fixed-timestep game loop, deterministic input, behaviours, level loading (loop 12, Team 1)

Loop 12 turns Director from a renderer into a game engine — in the
narrow, deterministic sense defined below. The offline
`director render` path is unchanged in behaviour; the new mode is
`director run`, a fixed-timestep simulation (input → gameplay logic
→ audio triggers → events) whose entire state at tick N is a pure
function of the scene file, a declared seed, and the input log for
ticks 0..N. Registry kinds: `game-loop`, `input`, `gameplay-script`,
`assets` (verify kinds `run-headless` and `pinned-hash` below).

**The tick contract.** Simulation advances in fixed 60 Hz steps.
`FrameTick` is the ONLY clock: it advances once per fixed step, in
`FixedPreUpdate`, so `director render` and headless `director run`
share one tick counter — a timeline-only scene hashes identically on
both paths (the `game-loop.fixed-timestep` gate renders
`scenes/game-loop-fixed.toml` both ways and compares all 6 frames).
In the windowed run the very first fixed step simulates tick 0
(`TickStarted` guard in `advance_fixed_tick`): without it the
first step would advance 0 -> 1 before anything records tick 0
and the windowed input log would start at tick 1. No gameplay
system may read wall-clock `Time`; fixed systems read
`Time<Fixed>` (constant dt = 1/60 s) and `FrameTick` only. A `Time`
(real/virtual) read in simulation code is a review-blocking defect,
not a style issue. The final fixed step of a run simulates one tick
past the last saved frame (the same invisible extra step the plain
render path has always had); the state trace, the input log, AND
the gameplay trace (`trace.jsonl` / `events.json`) are capped at
the last covered tick so that phantom tick never leaks into an
output file (loop 13, B2 — `trace.jsonl` used to carry a tick-8
line for an 8-frame run; the writer now drops it).

Trace tick alignment (loop 14, A3 — measured values,
`scenes/phys-drop-run.toml`, 60 frames, release binary): trace
line tick N shows the state after max(0, N−1) solver steps. Tick 0
and tick 1 both show the spawn pose (ball y = 2.0 at both ticks on
`scenes/phys-drop-run.toml`); the first solver step's effect is
first visible at tick 2 (y = 1.99841); frame N shows the same state
as trace tick N (frame 0 == frame 1 by hash). The state trace,
input log, `trace.jsonl`, `events.json`, and physics trace all use
the same tick numbering and the same cap (last covered tick, no
phantom tick). Render and headless-run traces are value-identical
at every sampled tick. This is a property of the code (a one-tick
record lag), identical on render and headless-run paths — not a doc
convention, and loop 14 documents it rather than "fixing" it
(fixing it would move every physics pin).

**`director run`.** Windowed by default (winit window, live input;
`--frames N` exits after N fixed ticks and writes `input-log.json`).
`--headless` is the deterministic mode: no window, the same
fixed-step App driven by `ScheduleRunnerPlugin` with
`TimeUpdateStrategy::FixedTimesteps(1)` (exactly one fixed step per
`app.update()`, independent of wall clock), emitting frames plus
`input-log.json`, `state-trace.json`, and `manifest.json`.
`--replay <log>` replaces the scene's own `[input]` events with a
recorded log; `--max-steps N` (windowed only, default 5) is the
spiral-of-death cap, implemented as a `Time::<Virtual>` max delta of
N/60 s — Bevy 0.20 has no max-steps parameter of its own — plus a
lag counter that reports capped frames to stderr. A slow frame drops
RENDERED frames, never simulation ticks. **The windowed path is
never pinned**: its frames depend on wall-clock pacing. The
real-time loop on web is a NO-GO for loop 12:
the loop-11 web target is single-threaded wasm with a
requestAnimationFrame-driven winit loop and no headless readback.

**`director render` hard-errors on game systems.** A scene that
declares `[input]` events, `[[behaviour]]`, `[[zone]]`,
`[character]`, or `[input] mouse_look = true` cannot render under
`director render` — those systems do not exist on the render path,
and rendering them would be a silent no-op (the loop-8 lesson).
The error names the `director run --headless` command to use
instead. Includes, templates, and `seed` are fine in `render`.

### Input (`[input]`, `[[input.event]]`)

One code path, two sources. TOML `[input]` events and live
keyboard/mouse/gamepad are both sampled once per fixed tick, in
`FixedPreUpdate`, into a `SimulatedInput`-shaped buffer; the same
gameplay code runs on live-sampled and TOML-injected input. Live
input is captured in `PreUpdate` (windowed only) and queued, so one
live event is attributed to exactly one fixed tick even when a frame
runs zero or several fixed steps. Live input is wall-clock
event-driven and non-deterministic by nature: it can never be
pinned, and must never be.

```toml
[input]
player = "player"          # entity axis/jump motion drives (optional)
axes = ["move_x", "move_z"]
move_x_axis = "move_x"     # declared axis driving world X (optional)
move_z_axis = "move_z"
move_speed = 6.0           # world units/second (default 2.0)
jump_height = 1.0          # world units (default 1.0)
jump_ticks = 12             # fixed ticks (default 12)
jump_key = "Space"         # default "Space"
jump_button = "South"      # gamepad button that jumps (loop 13; optional)
mouse_look = true          # mouse-position deltas → camera yaw/pitch (loop 13; default false)
mouse_look_sensitivity = 180.0  # degrees per 1.0 normalized delta (default 180.0)
dead_zone = 0.2            # 0..=1 (default 0.2)
axis_curve = "linear"      # "linear" | "smoothstep" (default "linear")
key_repeat = false         # live input only: re-emit a press each tick held

[[input.event]]
tick = 2
key = "Space"              # exactly ONE of key / button / axis /
action = "press"           #   mouse / gamepad_button / gamepad_axis
```

Axis events (loop 14, A1 — same shape as the key example, next to
it): an axis event names a declared `axes` entry and carries
`value`, never `action`.

```toml
[[input.event]]
tick = 2
axis = "move_x"
value = 1.0

[[input.event]]
tick = 9
axis = "move_x"
value = 0.0                # release an axis by setting it to 0.0
                           # (or any value inside the dead zone —
                           # axes have no press/release event)

[[input.event]]
tick = 2
gamepad_axis = "LeftStickX"   # same shape as axis; no gamepad: prefix
value = 1.0                   # on the EVENT (the prefix belongs to
                              # the behaviour condition, Behaviours below)
```

Event forms: `key`/`button`/`gamepad_button` take `action =
"press" | "release"`; `axis`/`gamepad_axis` take `value` (an axis
event must name a declared `axes` entry); `mouse = [x, y]` is a
normalized position in 0..=1, never pixels (mouse position is
window-resolution-dependent — recording pixels would make the log
unreplayable at another resolution). `tick` must be <
`duration_frames`. Dead zones, key repeat, and axis curves are
declared TOML parameters, not runtime state: values inside the dead
zone read as 0, values outside are rescaled to [0, 1] (linear) or
smoothed (smoothstep) before rescaling. Axis motion accumulates
into a player offset (x/z) added to the timeline-sampled base
position; the jump is a parabola over `jump_ticks` computed from the
tick — never from wall-clock time.

Axis release (loop 13, A4): axes have NO release event — only
key / button / gamepad_button have `press` / `release`. An axis
value is held in `SimulatedInput` until a later axis event for the
same axis changes it, so "release" is an axis event with value
0.0 (or any value inside the dead zone, which shapes to 0). The
player offset accumulates the shaped value every tick and never
decays: releasing stops further motion but keeps the displacement
already gained, and an axis set once and never released keeps
moving the player every tick through the end of the run.
Probe-verified loop 13 (probe-a4: `move_x` = 1.0 at tick 1, no
release, 6 frames — player x = 0.0, 0.1, 0.2, 0.3, 0.4, 0.5; and
behaviour-demo: `move_x` = 1.0 at tick 2, 0.0 at tick 9 — x stops
growing after tick 8 and stays 0.7 through tick 11).

The input log (`input-log.json`, format
`director-input-log-v1`) is a first-class headless-run output:
tick → the exact events `SimulatedInput` held for that tick (raw
values, before axis shaping — shaping is a pure function of event +
settings, so replaying the raw events reproduces the run exactly).
Replaying a log must reproduce the run exactly (the
`input.timeline` gate runs `scenes/input-jump.toml`, replays its
log, and requires identical frame hashes and an identical state
trace). Gamepad types are implemented via `bevy_input`, but **no
gamepad hardware exists on this VM — gamepad is implemented, NOT
verified**; it must be tested on a host with a controller before
anyone claims it works. Touch input is a NO-GO for loop 12 (no
Bevy 0.20 touch API was verified in the spike, no touch device in
the test environment).

### Mouse-look (`input.mouse-look`, loop 13 wave)

TOML mouse-position events were parsed, logged, and never consumed
(loop 12 left the position dead authoring: "recorded in the input
log, no gameplay effect"). Loop 13 gives them an effect:
`mouse_look = true` turns per-tick mouse-position DELTAS into
yaw/pitch offsets applied to the camera after `apply_timeline`
(`apply_mouse_look`, in `FixedUpdate`). The first mouse event
establishes the baseline (no movement); each later event adds
`(delta_x, delta_y) * sensitivity` to the accumulated yaw/pitch
(sensitivity default 180.0 degrees per 1.0 of normalized delta).
Pitch is clamped to ±89°; yaw is unbounded. Mouse up (negative
y-delta) pitches up. The camera POSITION stays timeline-driven;
only rotation is offset, composed as `Ry(-yaw) * base * Rx(pitch)`
— yaw about world Y, pitch about the camera's local X. A scene
with `mouse_look = true` but no mouse events renders
bit-identically (zero delta → identity quats, exact in f32). Live
mouse feeds the same `input.mouse` value once per tick, so live
and TOML mouse-look run one code path (live is unpinned like all
live input). Absolute position → yaw was rejected: a position is
not a direction, and the camera would snap back whenever the
mouse stops. Example: `scenes/input-mouse-look.toml` (baseline
tick 1, sweep right ticks 2–3, up tick 4; yaw +72°, pitch +36°;
pinned frame 11).

```toml
[input]
mouse_look = true                  # default false
mouse_look_sensitivity = 180.0     # degrees per 1.0 normalized delta (default 180.0)
```

### Gamepad-driven motion, jump, and conditions (`input.gamepad-timeline`, loop 13 wave)

The TOML-simulated gamepad path (the deterministic half of
`input.gamepad`) can now DRIVE the game. `move_x_axis` /
`move_z_axis` may name `gamepad:<Axis>` directly (validated
against `VALID_GAMEPAD_AXES` — no fake declaration in `[input]
axes` needed); the axis value flows through the same dead-zone +
curve shaping as every other axis (it is already stored shaped
under the `gamepad:<Axis>` key). `jump_button` names a gamepad
button that jumps, exactly like `jump_key` (both the parabola
jump and the controller jump). Behaviour `input_event`
conditions gain two variants: `{ gamepad_button = "South",
action = "press" }` (fires on that press event) and
`{ gamepad_axis = "gamepad:LeftStickX" }` (fires while the shaped
value is non-zero); the existing `{ axis = ... }` condition also
accepts `gamepad:<Axis>` names. Pins cover ONLY the
TOML-simulated path — live gamepad stays implemented, NOT
verified (no hardware on this VM). Example:
`scenes/input-gamepad-timeline.toml` (LeftStickX drives +x,
South jumps at tick 2, two behaviours exercise the new
conditions; pinned frame 8, jump near its peak).

```toml
[input]
move_x_axis = "gamepad:LeftStickX" # gamepad:<Axis> allowed (new)
jump_button = "South"              # gamepad button that jumps (new)
```

### Declared seed (`seed = <u64>`)

The engine has exactly one source of randomness: a SplitMix64 RNG
seeded from the scene's top-level `seed`. `seed` is optional;
`set_state_random` without one is a parse-time error. The seed is
recorded in the manifest (`render.seed` — previously always null).
No system reads unseeded randomness, ever.

### Behaviours (`[[behaviour]]`, `[[zone]]`, `[state]`)

Behaviours are declarative data, not code — called "behaviours" in
all user-facing docs, never "scripting" (an embedded scripting
language is a NO-GO for loop 12: a second runtime plus a sandbox
plus a determinism proof, for a need TOML behaviours already
cover). One `[[behaviour]]` table: one condition, an action list.

```toml
[state.values]
score = 0.0

[[zone]]                   # trigger zone: exactly ONE of size / radius
name = "goal"
entity = "player"          # default: the [input] player
center = [0.35, 1.0, 0.0]
size = [0.3, 2.0, 0.3]     # AABB full extents (or radius = 0.5 for a sphere)

[[behaviour]]
name = "score-on-goal"
condition = { type = "zone", zone = "goal", on = "enter" }
action = [
  { type = "set_state", state = "score", value = 1.0 },
  { type = "fire_audio", clip = "goal", volume = 0.9 },
  { type = "emit_event", event = "goal_reached" },
]
```

Zone boundaries are inclusive — a closed interval (loop 13, A3),
for `[[zone]]` and for `[[gameplay.trigger]]` alike: an AABB
contains a point whose per-axis distance from the centre is exactly
half the size (`|p - center| <= size / 2` on every axis), and a
sphere contains a point at exactly `radius` (`distance(p, center)
<= radius`). Probe-verified loop 13 (probe-a3): an entity at exactly
x = 0.5 on a centre-0.0, size-1.0 box face reads inside, and one at
0.500001 reads outside; same for a radius-0.5 sphere. (The
acceptance report of "exactly-on-boundary reads outside" did not
reproduce: both zone implementations already used `<=`; the
boundary rule was unstated, not wrong.)

> **Float-fragile boundary (loop 14, A4).** Zone boundaries are
> inclusive (`<=`), but the comparison is in f32 on the SIMULATED
> position. Positions built by per-tick accumulation (axis offsets,
> timeline sampling) can land at 0.50000024 for an intended 0.5,
> which reads OUTSIDE. Do not author an entity to rest exactly on a
> zone face via accumulated motion: inset the face by ≥1e-3, or
> drive entry with a track keyframe exactly on the face, or use a
> timer/state condition instead. The probe
> (`check_zone_boundary_float`, loop-14 design doc §5.2) asserts the
> measured outcome per the loop-14 design doc's §7 item-2 decision
> rule; if it reads inside, the warning keeps the mechanism but the
> 0.50000024 example is replaced by the measured value.

Condition vocabulary (capped — exactly these four, anything else
is a parse-time error naming the problem): `state_value` (`{ state,
op = "==" | "!=" | "<" | "<=" | ">" | ">=", value }`), `zone`
(`{ zone, on = "enter" | "exit" }`), `timer` (`{ at = N }` or
`{ every = N }` — exactly one), `input_event` (`{ key, action }` /
`{ button, action }` / `{ axis }` / `{ gamepad_button, action }` /
`{ gamepad_axis }` — loop 13: the gamepad variants fire on a
gamepad press event / while a shaped `gamepad:<Axis>` value is
non-zero; `{ axis }` also accepts `gamepad:<Axis>` names). Action vocabulary (capped —
exactly these eight): `set_state`, `set_state_random` (the ONLY
action that consumes the seed; draws a uniform value in `[min,
max]`), `set_track_value` (overrides a timeline track's sampled
value — the value variant must match the track's kind), `spawn`
(from a `[[template]]`), `despawn`, `fire_audio` (appends to the
deterministic audio trigger log — the trigger is what is pinned;
playback is windowed-only work for a later team), `emit_event`
(appends a named event to the event log / state trace). **If a
behaviour needs a loop or a variable, that is out of scope** — say
so, do not build it.

One full `[[behaviour]]` example per condition form (loop 14 —
the nine spellings below ARE the normative syntax, verified
against `BehaviourConditionDto`, `src/scene_file.rs:3590–3630`;
`scenes/behaviour-demo.toml` models only five of the nine — zone,
state_value, timer at, timer every, input_event key — and is not
normative for the other four; where this document and the demo
disagree, this document wins). Each is a complete table (name +
condition + one action), not shorthand. In the condition, `action`
is required for key / button / gamepad_button and forbidden for
axis / gamepad_axis (same rule as `[[input.event]]`,
`src/scene_file.rs:3545–3548`); `timer at` must be ≥ 1 (tick 0 is
the setup tick, `src/scene_file.rs:3600–3602`).

```toml
[[behaviour]]
name = "score-when-high"
condition = { type = "state_value", state = "score", op = ">=", value = 1.0 }
action = [{ type = "emit_event", event = "score_high" }]
```

```toml
[[behaviour]]
name = "score-on-goal-enter"
condition = { type = "zone", zone = "goal", on = "enter" }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

```toml
[[behaviour]]
name = "score-at-tick-5"
condition = { type = "timer", at = 5 }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

```toml
[[behaviour]]
name = "score-every-4"
condition = { type = "timer", every = 4 }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

```toml
[[behaviour]]
name = "score-on-space"
condition = { type = "input_event", key = "Space", action = "press" }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

```toml
[[behaviour]]
name = "score-on-click"
condition = { type = "input_event", button = "Left", action = "press" }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

```toml
[[behaviour]]
name = "score-while-moving"
condition = { type = "input_event", axis = "move_x" }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

```toml
[[behaviour]]
name = "score-on-south"
condition = { type = "input_event", gamepad_button = "South", action = "press" }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

```toml
[[behaviour]]
name = "score-while-stick"
condition = { type = "input_event", gamepad_axis = "gamepad:LeftStickX" }
action = [{ type = "set_state", state = "score", value = 1.0 }]
```

The axis forms fire while the named axis is outside the dead zone
(`src/scene_file.rs:3610–3611` for `axis`, `:3613–3615` for
`gamepad_axis`); note the `gamepad:` prefix on the gamepad axis
name in the condition (the `[[input.event]]` for the same stick
carries no prefix — see Input above).

Action fields (loop 13, A2 — every field of every action; `type`
is always required and selects the form). `set_track_value`:
`track` (string, required — must name an existing track) and
`value` (required — a single number for a scalar track, `[x, y, z]`
for a Vec3 track; a mismatched variant or a non-finite value is a
hard error). `spawn`: `template` (string, required — must name a
spawnable `[[template]]`: shape only, with size + color and no
`[entity.material]`), `name` (string, required — non-empty, and
unique across the whole scene: authored entities AND every other
spawn action), `position` (`[x, y, z]`, required, finite). No
field of `spawn` has a default. `despawn`: `entity` (string,
required — must name an entity authored in the scene file; a
spawned entity cannot be despawned — that is a parse-time error —
and despawning an already-despawned entity is a silent no-op at
runtime). For reference, the already-specified fields: `set_state`
(`state`, `value`), `set_state_random` (`state`, `min`, `max`),
`fire_audio` (`clip`, required; `volume` default 1.0 in [0, 1],
`pan` default 0.0 in [-1, 1]), `emit_event` (`event`). Spawn is
probe-verified loop 13 (probe-a2: `despawn` at tick 2 removes the
victim from frame 2; `spawn` at tick 3 first renders the crate on
frame 3 — same-tick visibility, NOT next-tick as loop 12 claimed;
and the behaviour-demo frame-9 pin covers the post-spawn state,
while a no-spawn control render proves the beacon is already in
frame 8). `set_track_value` visibility was re-verified the same
way: a no-`light-on-score` control render is identical to the demo
at frame 3 (override not yet visible) and differs at frame 4.

Evaluation: in `FixedUpdate`, in file order, and that order is
part of the manifest (`render.behaviours` lists behaviour names in
evaluation order). Conditions are LEVEL-triggered, not edge-triggered:
a `state_value` condition fires on EVERY tick the state holds, so in
the demo `light-on-score` re-fires on ticks 3..11 once `score`
reaches 1.0 (zone enter/exit and `timer at` are naturally one-shot).
Re-firing is harmless for idempotent actions like `set_track_value`;
a behaviour that must fire once should use a one-shot condition
(zone edge, `timer at`, or an input event). All actions of a firing behaviour run in the
order listed, so a later behaviour in the same tick sees a state
value an earlier one just set (the demo scene pins this: at tick 3
`score-on-goal` sets `score = 1.0` and `light-on-score` fires on
the same tick). Tick 0 is the setup tick: no behaviour evaluates
there. One one-tick delay is a measured property of the design,
not a bug: a `set_track_value` override is visible to the NEXT
tick's `apply_timeline` (the current tick already sampled).
Spawn and despawn have NO such delay: a spawn fired on tick T
renders in frame T and a despawn fired on tick T removes the
entity from frame T (the `Commands` flush lands after `FixedMain`,
before the frame capture in `Update`). The loop-12 note that a
spawn "first renders on the NEXT tick" was wrong, and is corrected
here (loop 13, A2): probe-a2 shows a tick-2 despawn gone from
frame 2 and a tick-3 spawn present in frame 3, and a no-spawn
control render of behaviour-demo differs from the demo at frame 8
(the tick-8 spawn) while frame 7 is identical. Validation is at parse time (the loop-8
lesson): unknown conditions/actions, references to missing
tracks/states/zones/templates, a zone with neither `size` nor
`radius`, and `set_state_random` without a seed are all hard
errors naming the invalid thing. The state trace
(`state-trace.json`, format `director-state-trace-v1`) is the
primary determinism evidence for simulation: per tick, the player
position (6-decimal rounding, -0.0 normalised to 0.0), state
values, zone inside/outside state, input events, behaviours
fired, audio triggers, and emitted events.

### Level loading (`[[include]]`, `[[template]]`)

One TOML scene may reference other scene files. Includes resolve
at parse time, in file order; paths are relative to the INCLUDING
file, never the CWD. Include cycles are a parse-time error naming
the cycle. An included file is a mergeable fragment: entities,
tracks, cuts, lights, decals, behaviours, zones, templates,
includes, `[input]`, and `[state]` only — any scene-level table
(`style`, `duration`, `[environment]`, `[gi]`, `[post]`, …) in a
fragment is a hard error naming the field. Shared entity templates
(`[[template]]`) are collected from all files in two phases and
then expanded, so a template defined in the root file can be used
by an included fragment and vice versa. A spawnable template may
carry exactly these six fields: `shape`, `size`, `color`, `scale`,
`rotation_euler_deg`, `outline`; anything else is a hard error
naming the field. `shape` is required (cube/sphere/disc/plane, else
hard error); `size` is required (cube 3 values, sphere/disc 1,
plane 1–2, all finite and > 0, else hard error); `color` is required
(else hard error). `[entity.material]` on a template is a hard error
naming the field. `outline = true` is allowed only on cube/sphere
— on disc/plane it is a hard error (only cube and sphere are closed
meshes). `scale` defaults `[1, 1, 1]`, `rotation` defaults
`[0, 0, 0]` (finite, scale > 0, else hard error). A template with
`kind`/`model` set, or with no `shape`, is skipped (not spawnable,
not an error). Precedence: the two skip checks run FIRST, in this
order — (1) no `shape` → skip; (2) `kind`/`model` set → skip — and
only a template passing both reaches the required-field hard errors.
So "shape required (else hard error)" never fires for a shape-less
template (it is skipped first), and no size/color/material/outline
error ever fires for a `kind`/`model` template (it is skipped
first). `count` / `placement` / `seed` / `spacing` / `area` are NOT
template fields — they are `[[entity]]` instancing fields, kept on
the `[[entity]]` that references the template; on a `[[template]]`
they are a parse-time hard error (unknown field —
`#[serde(deny_unknown_fields)]` on `TemplateDto`,
`src/scene_file.rs:3432`). The TOML field is `rotation`; the
resolved struct field is `rotation_euler_deg` — same value, two
names, one for the file and one for the struct. The resolved scene (with
every include's hash, in `inputs.includes`) is what the manifest
records. The pin: `scenes/level-two-file.toml` renders identically
to `scenes/level-two-file-inlined.toml` (`assets.level-loading`).

Merged order (WP-G, documented): the root file's own tables come
first, then each `[[include]]` in file order, and a fragment's nested
includes land before the fragment's own tables. So "the first
`[[light]]`" — the one an `[environment]` preset turns into its sun
(no `color`, no `count` on it) — is the root file's first light when
the root declares any, else the first included one. The preset-sun
errors name that light (`name`, kind, position) and say which order
picked it.

Fragments and inert keys (WP-G). The no-silent-no-op rule is kept,
with two fragment-friendly rules:

- `[volumetrics] enabled = false` is the off switch for the whole
  effect, including `volumetric = true` markers on lights and
  `volumetrics = true` on an `[entity.reflector]` (from the root or
  from a fragment): the lights get no `VolumetricLight` and the
  mirrored camera no fog, byte-identical to removing the markers. The
  disabled table's other keys and its `[[volumetrics.volumes]]` are
  inert too. Only an ABSENT table next to a marker is still a hard
  error (the messages name the table).
- `bone_mode` / `morph_mode` written on a model entity in an included
  fragment may go unused: the fragment declares how the shared model
  combines pose tracks, and a scene that includes it without animating
  that model is not writing a dead key. The same key written in the
  root file with no matching track is still a hard error. Why this
  rule rather than a dummy track or a softer global rule: the author
  of the root file sees no key there that does nothing; the fragment's
  key applies the moment a including scene adds a track; and a
  standalone scene keeps the strict check. `describe_scene` still
  reports `bone_mode` / `morph_mode` for the model.
Hot reload is a NO-GO as a core mechanism (inherently
non-deterministic: file mtimes, editor save order, watch events);
it may return only as a dev-only, windowed-only, unpinned opt-in,
and no entry claims it as a mechanism. Streaming is a NO-GO for
loop 12 (no demonstrated need).

### Manifest fix (loop-11 backlog item (f))

`scene_file` used to be stored as-given (relative), so
`verify-manifest` was CWD-sensitive. It is now stored canonicalized
(absolute) when the file exists at render time, and
`verify-manifest` resolves a recorded path as: as-given, then
relative to the manifest directory, then relative to the project
root, then CWD (`inputs.scene_file_resolution` records which rule
fired). New manifest fields (all `#[serde(default)]`, so old
manifests still parse): `inputs.includes`, `inputs.input_log`,
`inputs.input_log_hash`, `render.seed` (the real declared value
now), `render.run_mode` (`"render"` | `"run"`), `render.behaviours`
(behaviour names in evaluation order). This fix blocks level
loading — include paths go through the same resolution — so it
landed first.

### Run output files (loop 14, A7/A8)

A headless run writes the run outputs next to the frames
(`input-log.json` and `state-trace.json` always; `trace.jsonl`
and `events.json` for `[gameplay]` scenes) plus `manifest.json`;
a render writes frames plus `manifest.json` (and the gameplay pair
for `[gameplay]` scenes); a windowed `--frames` run writes the run
outputs but never `manifest.json`. The mode × file table at the
end of this subsection is the authority.

**`input-log.json`**: `{format: string =
"director-input-log-v1", scene: string (path as given on the
command line), seed: u64 | null, ticks: [{tick: u32, events:
InputEventKind[]}]}` (`InputLogFile`, `src/game.rs:739–751`).
`InputEventKind` (`src/scene_file.rs:3753–3761`) is the enum `Key {
key: String, action: PressAction } | Button { button: String,
action: PressAction } | Axis { axis: String, value: f32 } | Mouse {
x: f32, y: f32 } | GamepadButton { button: String, action:
PressAction } | GamepadAxis { axis: String, value: f32 }`, with
`PressAction = Press | Release` (`src/scene_file.rs:3745–3748`).
Serialized externally-tagged, e.g. `{"GamepadButton": {"button":
"South", "action": "Press"}}`. Written by every headless run
(`save_captured_frames`) and every windowed `--frames` run
(`check_run_exit`); never by plain render.

**`state-trace.json`**: `{format: string =
"director-state-trace-v1", scene: string, seed: u64 | null, ticks:
[{tick: u32, player_position: [f32;3] | null, state: {string: f32
(round6)}, zones: {string: bool}, input: InputEventKind[],
behaviours_fired: string[], audio_triggers:
StateTraceAudioTrigger[], events: string[], character_velocity?:
[f32;3], character_grounded?: bool, mouse_look?: [f32;2], health?:
{string: f32}, machine_state?: {string: string}}]}`
(`StateTraceFile`, `src/game.rs:753–760`; `TraceEntry`,
`:357–400`). Field by field:

| Field | Type | Meaning / when absent |
| --- | --- | --- |
| `tick` | u32 | The tick this line records (0..=last covered tick). |
| `player_position` | `[f32;3] \| null` | Player position after simulation for this tick; `null` when the scene has no input player, or it was despawned. Values are 6-decimal `round6`, `-0.0` normalised to `0.0`. |
| `state` | `{string: f32}` | `[state]` values after simulation for this tick (round6). |
| `zones` | `{string: bool}` | The UNION of `[[zone]]` states and `[[gameplay.trigger]]` inside-flags. A zone name present in both systems MUST agree (same bool value on every tick) — disagreement is an agreement panic in `record_tick_trace`, not a setup error. Names present only in `[[zone]]` appear only here. |
| `input` | `InputEventKind[]` | This tick's input events (same list as the input log). |
| `behaviours_fired` | `string[]` | The NAMES of the behaviours that fired on this tick, whatever their actions. |
| `audio_triggers` | `StateTraceAudioTrigger[]` | Audio triggers fired on this tick. `StateTraceAudioTrigger` fields: `{tick: u32, clip: string, volume: f32, pan: f32}` (renamed from `AudioTrigger` in loop 14, `src/game.rs:315–320`). |
| `events` | `string[]` | The `EventLog` strings for that tick — custom event strings emitted by behaviour `EmitEvent` actions (`src/game.rs:1544`). It differs from `behaviours_fired` (the NAMES of the behaviours that fired, whatever their actions) and from `trace.jsonl` `events` (trigger/state-machine strings from `step_gameplay`, `kind:target:detail` — see the `trace.jsonl` entry below). |
| `character_velocity` | `[f32;3]` (optional) | Controller velocity after simulation for this tick; absent without `[character]`. |
| `character_grounded` | `bool` (optional) | Controller grounded flag after simulation for this tick; absent without `[character]`. `character_grounded` is false at tick 0 by definition: tick 0 is the spawn pose before any step, and `grounded` is only set by a Y-push during a step. A hero spawned resting on the floor reads grounded=false at tick 0 and true from tick 1. |
| `mouse_look` | `[f32;2]` (optional) | Mouse-look yaw/pitch in degrees after simulation for this tick; absent unless `[input] mouse_look`. |
| `health` | `{string: f32}` (optional) | Gameplay health by entity name (`BTreeMap<String, f32>`, keys are entity names, values are `Health.current`, round6); absent without `[gameplay]` (skipped when empty). |
| `machine_state` | `{string: string}` (optional) | Game state-machine states by entity name (`BTreeMap<String, String>`, keys are entity names, values are `GameState.state`); absent without `[gameplay]` (skipped when empty). |

The `?` fields are `skip_serializing_if` and absent when
inapplicable (`character_*` absent without `[character]`,
`mouse_look` absent unless `[input] mouse_look`, `health` /
`machine_state` absent without `[gameplay]`).

**`trace.jsonl`**: one JSON object per line: `{tick: u32, health:
{string: f32}, state: {string: string}, inside: {string: bool},
zones: {string: bool}, events: string[]}` (`TraceLine`,
`src/gameplay.rs:308–320`). `zones` mirrors `inside` (trigger
flags only — loop-14 design doc §2.3); `events` entries are
strings `"kind:target:detail"` (measured: e.g.
`"enter:gate:hero:zone gate at Vec3(-0.5, 0.5, 0.0)"`).
`health`/`state` keys are entity names. Written only when the scene
has `[gameplay]`.

**`events.json`**: `{seed: u64 | null, events: [{tick: u32, kind:
string, target: string, detail: string}]}` (measured on
`gameplay-trigger.toml`). Same trigger condition as `trace.jsonl`.

**Physics trace**: first line `# director-physics-trace v1`, then
`tick N <name> pos=<x>,<y>,<z> rot=<x>,<y>,<z>,<w>
vel=<x>,<y>,<z> ang=<x>,<y>,<z> sleep=<0|1>` (6 decimals, `-0.0`
normalised to `0.0`) and `tick N event start|end a=<name> b=<name>
sensor=<0|1>` (`src/physics.rs:64`, `:285–300` `state_line`,
`:343` recorder). Written when `--trace` is given AND the scene
has `[physics]`, on all three modes after loop 14.

**`audio-triggers.json`**: `{format: string =
"director-audio-trigger-log/1", scene: string, frames: {start:
u32, end: u32, stride: u32}, listener: string = "camera", events:
[{tick: u32, clip: string, mode: string ("once" | "loop"), volume:
f32, pan: f32 (-1..=1), distance: f32 | null, source: [f32;3] |
null, listener: [f32;3]}]}` (`AudioTriggerLog` /
`AudioTriggerEvent`, `src/audio.rs:161–210,341–400`;
`TRIGGER_LOG_FILE`, `:52`). Written by headless scene-file
renders/runs only (computed by `trigger_log_for_render`, no device
involved); never by windowed runs (windowed runs PLAY audio
instead). Pointer at §20 for the trigger semantics.

**`manifest.json`**: schema in §15 (Trust mechanisms). Written by
every headless render/run; NEVER by windowed runs.

**Authoritative consumer, per datum:** `[[zone]]` containment →
`state-trace.json`; trigger containment and events → both files
agree, `trace.jsonl` authoritative for events; health/machine
state → the two files agree per-entity-name, `trace.jsonl`
authoritative for the save/load gate (it parses it),
`state-trace.json` authoritative for the state trace.

**Writer functions:** `trace.jsonl`/`events.json` ←
`write_trace_and_events` (`src/gameplay.rs:1283`), called by
`save_captured_frames` (headless) and by `check_run_exit`
(windowed); `state-trace.json` ← `serialize_state_trace`
(`src/game.rs:784`), called by `save_captured_frames` (headless
run only — the `StateTrace` resource exists only in run mode) and
by `check_run_exit` (windowed); `input-log.json` ←
`serialize_input_log` (`:773`), called by both; physics trace ←
the `PhysicsTrace` resource (truncate + version line at App build,
per-tick lines by the recorder).

**Mode × file (the authority):**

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

## 18. Physics — collision + rigid-body dynamics (loop 12, Team 2)

Collision detection and full rigid-body dynamics via **Avian 0.8.0**
(Bevy 0.20), on all three modes — headless render, headless run,
and windowed run — with one clock function per mode: render steps
the solver manually in `Update` (`PhysicsPlugins::new(Update)`,
paused `Time<Physics>`, `advance_physics_clock` writes exactly
`stride * (1/60)` s per rendered frame); headless run steps it
manually in `FixedUpdate` (`advance_physics_clock_fixed` writes
exactly 1/60 s per fixed tick, same `capturing` gate); windowed run
uses Avian's default arrangement (`PhysicsPlugins::new(FixedPostUpdate)`,
clock unpaused, wall-clock accumulation via `RunFixedMainLoop`,
`--max-steps` cap, default 5). Registry entries:
`physics.collision`, `physics.rigid-body`, `physics.triggers`,
`physics.determinism` (kind `physics`; the last is `render-twice`),
plus `physics.character-controller` (status `reserved`, `verify =
"skip"` — an explicit non-landing, see below). Code: `src/physics.rs`
(step clock, state trace, bundle), `src/scene_file.rs` (TOML surface),
`src/headless.rs` (plugin + resource wiring, `--frame-range` guard),
`src/main.rs` (`--trace` flag). Examples: `scenes/phys-drop.toml`
(drop + sensor trigger), `scenes/phys-overlap.toml` (overlap
separation).

**Engine choice.** Avian 0.8.0 is the engine; Rapier was re-verified
and NOT chosen. `bevy_rapier3d 0.37.0` does exist and targets Bevy
0.20 (the spike's search stopped at v0.35.0 → Bevy 0.19), so Rapier
was available — but Avian is ECS-native (no wrapper scheduling layer
between the engine and the solver), and Rapier's documented
cross-platform determinism covers `rapier-core`, not the
`bevy_rapier` wrapper's scheduling and transform syncing. The spike's
caveat stands: switching would need a wrapper-level determinism
verification that was not done. No Rapier code landed.

**The `enhanced-determinism` question, reconciled.** The spike could
not reconcile Avian's `enhanced-determinism` flag against Avian docs
calling "proper cross-platform determinism a future feature". For
0.8.0 the flag IS the cross-platform determinism path: it enables
`libm` + `bevy_math/libm` + `bevy_heavy/libm` +
`parry3d/enhanced-determinism`, and parry 0.31.1 defines that flag as
`simba/libm_force` + `glamx/libm` + `glamx/scalar-math` + `indexmap`
(scalar math, libm transcendentals, deterministic map order); parry
hard-errors if `simd8` is combined with it. The "future feature"
language came from avian2d 0.1.2-era docs and predates the flag.
**Cross-host determinism is still NOT claimed for loop 12** — the
flag is enabled, but the claim is local determinism only (same host,
same binary, same inputs). Pins are lavapipe/AMD only;
`director verify` (SSIM ≥ 0.99) is the cross-host story.

**The parallel solver is NOT relied upon.** The `parallel` feature is
deliberately NOT enabled: Avian's parallel-solver order-independence
was unverified in the spike and stays unverified. The engine runs
single-threaded (Bevy `Main` uses `SingleThreadedExecutor`; Avian's
`PhysicsSchedule` likewise), so solver iteration order is
spawn/insertion order. Also NOT enabled: `debug-plugin`,
`xpbd_joints`, `collider-from-mesh`, `bevy_scene`, `bevy_picking`,
`serialize`, `f64`. Enabled: `3d`, `parry-f32`, `enhanced-determinism`
only, `default-features = false`.

**The fixed-step finding (why the spike's literal contract changed).**
Bevy 0.20 `run_fixed_main_schedule` accumulates wall-clock time and
runs `FixedMain` while overstep ≥ timestep, with NO max-steps cap. On
lavapipe a frame takes far longer than 1/60 s, so the default
Avian-in-`FixedPostUpdate` arrangement would run a variable,
load-dependent number of physics steps per rendered frame — frame↔tick
correspondence broken by construction. So the headless path does NOT
use the spike's literal contract (physics in `FixedPostUpdate`,
forces in `FixedUpdate` with wall-clock accumulation). Instead:

- `PhysicsPlugins::new(Update)` — every Avian system runs exactly
  once per Main frame, in `Update`.
- `Time<Physics>` is inserted PAUSED at App build. Avian's
  `run_physics_schedule` wrapper, when paused, does NOT advance the
  clock by the variable virtual delta; it runs the schedule iff
  `Time<Physics>.delta()` is non-zero, then resets the delta to zero.
- `advance_physics_clock` (in `Update`, after `apply_timeline`,
  before `PhysicsSystems::StepSimulation`) advances `Time<Physics>`
  by exactly `advance * (1/60)` s per rendered frame — one physics
  step per frame, fixed dt, sim-time == `FrameTick / 60` always.
  The advance is 1 on every render that saves frames (WP-G: a strided
  or sharded render of a physics scene renders every frame from 0 and
  saves the sampled ones), so a preview or shard frame equals the full
  render's.
- The step is gated on `RenderJob.capturing`: during pre-roll (and
  while the glTF gate is pending) the tick is frozen and physics does
  NOT step, so saved frame N shows exactly N steps (frame 0 = spawn
  pose).

The spike's literal contract (physics in `FixedPostUpdate`, forces in
`FixedUpdate`) is now USED by the windowed run path (loop 14): the
windowed App adds
`PhysicsPlugins::new(FixedPostUpdate)` with the physics clock
unpaused, so wall-clock accumulation drives the solver there — see
§17 for the loop contract. The manual step in this module is the
headless-render path (and, via `advance_physics_clock_fixed`, the
headless-run path) only.

**TOML surface.** A `[physics]` table declares the solver parameters;
shape entities get `[entity.collider]` + `[entity.rigid-body]`
subtables (always as a pair — one without the other is a hard error;
a `[physics]` table with no physics entity is a hard error, a solver
simulating nothing would be a silent no-op). The reverse holds too
(loop 13, A1): a collider / rigid-body without a `[physics]` table
is a hard error — the solver parameters (gravity, substeps, sleep
thresholds) are scene-level declared values and there is no solver
to own the body without them; give both or neither. Colliders and rigid
bodies are shape entities only in this round (kit/model have no
physics surface yet). Timeline tracks targeting a physics entity are
hard errors — the solver owns those transforms.

```toml
[physics]
gravity = [0.0, -9.81, 0.0]    # default [0,-9.81,0]
substeps = 6                   # XPBD constraint passes per step — this
                               # IS the solver iteration count, 1..=64
restitution_iterations = 1     # 1..=8
sleep_threshold_linear = 0.15  # m/s; sleep_threshold_angular 0.15 rad/s
time_to_sleep = 0.5            # seconds below both thresholds to sleep
sleeping = true                # master switch; false disables sleeping
                               # for every body
[entity.collider]
shape = "ball"                 # cuboid | ball | capsule | cylinder;
                               # defaults to the entity shape's natural
                               # collider (cube -> cuboid, sphere ->
                               # ball); disc/plane MUST declare one
size = [1.0]                   # full extents: cuboid [x,y,z], ball
                               # [radius], capsule [radius, length],
                               # cylinder [radius, height]; defaults to
                               # the entity size when the collider shape
                               # is the entity shape's natural one
sensor = false                 # true: reports overlaps, never pushes
friction = 0.5                 # >= 0; restitution = 0.0, 0..=1
[entity.rigid-body]
kind = "dynamic"               # dynamic | static | kinematic
mass = 2.0                     # mutually exclusive with density;
                               # default: density 1.0 (Avian default)
gravity_scale = 1.0            # velocity / angular_velocity initial
linear_damping = 0.0           # angular_damping 0.0; sleeping true
                               # (ANDed with the scene master switch)
```

`Collider::cuboid` takes FULL extents; `capsule` length is the
cylinder section between the hemispheres. Collider `size`
semantics (loop 14, A2 — same rule as §7.2.1): ball `size =
[radius]`, capsule `[radius, length]`, cylinder `[radius, height]`;
cuboid `[x, y, z]` is FULL extents. `RigidBody` components are
built explicitly at spawn (`Position`/`Rotation` from the spawn
transform, never placeholder-dependent).

**Triggers.** A sensor collider reports overlaps as `CollisionStart` /
`CollisionEnd` messages but never pushes a body. Events fire only for
entities with `CollisionEventsEnabled` (the physics bundle inserts it
on every body). The trace records them as canonical event lines (see
below). In `phys-drop.toml` the ball enters the sensor slab at tick 2
(the tick-2 step is the first whose starting pose already overlaps —
collision detection reads the positions at the START of a step). No
end line ever appears: the ball settles at y ≈ 1.0 with its top still
inside the zone, so the sensor stays triggered (verified to tick 29
in a 30-frame run). The 6-frame horizon shows only the start line.

**Default-gravity landing time (loop 14, A6 — measured).** On
`scenes/phys-drop-run.toml` (ball y=2.0, radius 0.5, gravity
[0,−9.81,0], substeps 6): first tick y ≤ 0.51 is tick 34 (y =
0.508743); tick 35 y = 0.499991; tick 45 y = 0.499970 with velocity
0.000000; tick 59 y = 0.499969. The ball never reports `sleep=1`
within 60 ticks — say "settled", never "asleep". Landing time is a
measured property of (gravity, drop height, radius, substeps), not
a constant — authors must measure their own scene, never assume a
tick count.

**Determinism — the hard part, read this first.** A rigid-body
solver amplifies ±1 LSB differences across ticks, so **long-horizon
pixel pins are FORBIDDEN for physics scenes**. The verification design
is three layers:

1. **Short horizons only** — 6-frame (max 12-tick) pixel pins.
   `physics.collision` pins frame 5 of `phys-overlap.toml`;
   `physics.rigid-body` pins frame 5 of `phys-drop.toml`.
2. **State-trace hashes as the primary gate** —
   `director render <scene> --frames 6 --trace <file>` writes one line
   per body per tick plus collision event lines, 6 decimal places,
   `-0.0` normalised to `0.0`:
   ```
   # director-physics-trace v1
   tick 0 ball pos=0.000000,3.300000,0.000000 rot=0.000000,0.000000,0.000000,1.000000 vel=0.000000,-12.000000,0.000000 ang=0.000000,0.000000,0.000000 sleep=0
   tick 2 event start a=ball b=zone sensor=1
   ```
   State lines are sorted by spawn order (Bevy query order is NOT
   spawn order, so the bundle carries an explicit `order` counter);
   event lines are canonicalised (the two body names sorted
   alphabetically, `sensor=1` iff either endpoint is a sensor), so the
   trace hash is order-independent. Hash the file:
   `sha256sum <trace>`. `physics.triggers` is verified by
   `trace-hash` (new verify kind in `scripts/check-mechanisms.py`).
   Tick 0 is the spawn pose (recorded in `PostStartup`); tick 1
   also shows the spawn pose. Trace tick alignment (loop 14, A3 —
   measured values, `scenes/phys-drop-run.toml`, 60 frames, release
   binary): trace line tick N shows the state after max(0, N−1)
   solver steps. Tick 0 and tick 1 both show the spawn pose (ball y
   = 2.0 at both ticks); the first solver step's effect is first
   visible at tick 2 (y = 1.99841); frame N shows the same state as
   trace tick N (frame 0 == frame 1 by hash). The state trace, input
   log, `trace.jsonl`, `events.json`, and physics trace all use the
   same tick numbering and the same cap (last covered tick, no
   phantom tick). Render and headless-run traces are value-identical
   at every sampled tick. This is a property of the code (a one-tick
   record lag), identical on render and headless-run paths — not a
   doc convention, and loop 14 documents it rather than "fixing" it
   (fixing it would move every physics pin). The trace covers exactly the SAVED ticks
   (0, stride, 2*stride, …, end_frame): the render exits in
   `PostUpdate` after the final `Update` has already stepped once
   past the last saved frame, and `record_physics_trace` skips that
   tick, so the trace never pins the render loop's exit timing — only
   the physics. Events from an unsaved step are drained and dropped,
   never stamped with the next saved tick's number.
3. **`director verify` (SSIM ≥ 0.99) for longer runs** — the
   perceptual comparison is the cross-host story; exact hashes are
   local only.

Other rules: `--frame-range S E` and `--stride N` on a physics scene
simulate from tick 0: state at tick S depends on steps 0..S, so the
render plan (`RenderJob::plan` in `src/headless.rs`, the same plan
that renders motion-blur prelude frames) renders every frame from 0
to the last saved one, one 1/60 s step each (`advance_physics_clock`,
`src/physics.rs`), and saves only the sampled frames (the capture
loop drops the other readbacks). So a shard or a strided preview
saves exactly the full stride-1 render's frames, at any start (no
start is refused). The cost is every frame up to the last saved one
(the main-world schedule and the render run each tick; only the PNG
encode is skipped). A `--trace` writes lines only for the saved
ticks, identical to the full run's lines for those ticks. Gates:
`tests/physics_shard.rs` (phys-drop, frames 3-5 of a 6-frame run, a
stride-2 shard, an off-stride shard) and `tests/preview_identity.rs`
(physics + motion blur + grain with `--stride`, `--preview` and
`--frame-range`). Not combined with `--load-snapshot` (the snapshot
is the start state; a restore run still steps dt = stride/60) or
`--bake` (bakes render one frame).
`--trace` on a scene without `[physics]` warns and writes nothing.
No randomness in the physics path, so no TOML `seed` is needed.
Sleeping bodies are a determinism-relevant parameter and are declared
in TOML (thresholds, time-to-sleep, per-body and scene-level switches),
never left at machine defaults.

**What is NOT landed (by verdict, not by omission).** Character
controller: RESERVED (`physics.character-controller`, `verify =
"skip"`). Neither engine ships a ready-made controller for Bevy 0.20,
and a controller is gameplay logic (input-driven kinematic movement),
not a physics mechanism — it belongs to a later gameplay team.
Kinematic bodies exist (`kind = "kinematic"`) but nothing drives them
yet. Also not landed: colliders on kit/model entities, joint
constraints (`xpbd_joints` not enabled), and mesh colliders
(`collider-from-mesh` not enabled).

## 19. Animation: skeletal playback, blending, IK (loop 12, team 3)

Registry entries: `animation.skeletal`, `animation.blending`,
`animation.ik-two-bone`, `animation.ik-fabrik` (kind `animation`,
`verify = "pinned-hash"`). One determinism contract covers all four:
**everything is a pure function of `FrameTick` + declared TOML
parameters** — no wall-clock time, no unseeded randomness. The
systems are Bevy `Update` systems driven by `FrameTick`, chained
after `apply_timeline` and after both animation drivers
(`headless.rs`), so team 1's fixed loop can re-schedule them into
`FixedUpdate` without changing what they compute.

**Skeletal playback (`[[animation]]`).** A model entity's clips are
played from TOML, not from the legacy single `animation = "..."`
key (a model with both is a hard error — one driver per player).
Each entry names a clip on a model entity and declares its playback:

```toml
[[animation]]
target = "fox"      # a [[entity]] with model = "models/Fox.glb"
clip = "Walk"       # must exist in the .glb; unknown names are a hard
                    # error naming the available clips (Fox: Survey,
                    # Walk, Run). A model with no clips errors the same way.
mode = "loop"       # loop | once | pingpong (default loop)
speed = 1.0         # finite and > 0 (default 1.0)
weight = 1.0        # finite and in [0, 1] (default 1.0)
start_frame = 0     # first frame the clip starts at; must be <
                    # duration_frames (default 0)
```

Clip time is `clip_time(tick, spec, duration)` (`src/animation.rs`):
elapsed seconds are `(tick - start_frame) / 24 * speed` (24 fps is
the film rate the loop-4 clock uses; frames before `start_frame`
show time 0), then `loop` wraps (`elapsed mod duration`), `once`
clamps at `duration` (freezes on the last pose), `pingpong`
triangle-waves over `2 * duration`. The `AnimationPlayer` is kept
PAUSED and re-seeked every frame — a playing player would advance
on wall-clock `Time` between seeks, which is non-deterministic
under lavapipe (the loop-4 rule, unchanged). All of a model's
directed clips load at Startup (the gate waits for every one) and
share one graph, built from the entries in file order. A duplicate
(target, clip) is a hard error; entries on one target must not all
have weight 0. Example: `scenes/anim-fox-walk.toml` (Fox `Walk`,
6 frames, pin frame 5, hash
`76a078024e78ed8dea3ab086897e836cffbef86c9bea924f20004d98107eb105`).

**Blending.** Two or more `[[animation]]` entries on one target
play simultaneously on that one player. Weights are declared
parameters; the graph is built from the entries in file order.
Blending semantics, read from `bevy_animation` 0.20.1
(`animation_curves.rs` `AnimationCurveEvaluator::blend`, doc comment
at line ~663; `lib.rs` `animate_targets` ~1228-1268) and verified by
rendering: each `ActiveAnimation`'s weight (times the graph node's
1.0) is pushed onto a stack and the stack is folded as
`interpolate(acc, v, w / (w_acc + w))` — a **normalized weighted mix**,
not a lerp from the bind pose. `Walk` 0.7 + `Run` 0.3 is the 70/30 mix
of the two poses; `Walk` 0.35 + `Run` 0.15 renders byte-identical to
0.7 / 0.3, and a lone clip at weight 0.3 renders identical to weight
1.0 (measured in WP-E1). Only the ratio matters while at least one
weight is > 0. A weight of exactly 0 skips the clip; a property no
active clip animates keeps the value it had (WP-E restores the rest
pose first when weights vary — see below). The loop-12 text that
described this as "sequential interpolation from the bind pose" was
wrong; the hashes were always of the normalized mix. Example:
`scenes/anim-fox-blend.toml` (Fox `Walk` 0.7 + `Run` 0.3, 6 frames,
pin frame 5, hash
`f9733b82b3d4148a290fc3a508260a3388051717a33ca23cfe2a851c18c75670` —
and the frame-5 hash must differ
from `animation.skeletal`'s frame 5; that difference IS the blend
proof).

### 19.1 Cross-fades, clip offsets, masks and clip tracks (WP-E1)

All new keys default off: an `[[animation]]` entry without them takes
the loop-12 code path unchanged (byte-identical renders).

```toml
[[animation]]
target = "fox"
clip = "Survey"
stop_frame = 6     # frame the fade-out starts at; < duration_frames,
                   # >= start_frame + fade_in (default: never stops)
fade_out = 6       # frames from 1.0 to 0.0 (needs stop_frame; 0 = cut)
time_offset = 0.0  # seconds of clip time added to the clock, in
                   # [0, clip duration] (default 0)

[[animation]]
target = "fox"
clip = "Walk"
start_frame = 6    # the clip's clock starts here (as before)
fade_in = 6        # frames from 0.0 to 1.0 after start_frame (0 = cut)
bones = ["b_Spine02_03"]          # optional mask: only these subtrees
exclude_bones = ["b_Head_05"]     # optional: minus these subtrees
clip = "#0"        # (alternative) a clip by index, for unnamed clips
```

* **Envelope.** `weight_at(frame) = weight * window(frame)`: 0 before
  `start_frame`, a linear rise over `fade_in` frames, 1 until
  `stop_frame`, a linear fall over `fade_out` frames, then 0. Two
  entries whose envelopes overlap with complementary ramps (Survey
  `stop_frame = 6, fade_out = 6`, Walk `start_frame = 6, fade_in = 6`)
  sum to 1 on every frame: a cross-fade. Bevy's
  `AnimationTransitions` is NOT used — it advances with `Time` deltas
  and keeps state between frames, so a shard would not equal a full
  render. The weight and the seek time are recomputed from the frame
  index each frame (`AnimSpec::weight_at` / `seek_at`,
  `src/animation.rs`) and written with `ActiveAnimation::set_weight` /
  `seek_to`.
* **Masks.** `bones` / `exclude_bones` name glTF nodes (the glTF node
  name, or `GltfNode<i>` for an unnamed node; names may contain dots).
  The subtree of each listed node is in; excluded subtrees are cut out
  of it. Implemented with Bevy's own mask groups
  (`AnimationGraph::add_target_to_mask_group`, `add_clip_with_mask`):
  each masked entry gets one group, so at most 64 masked entries per
  model. Hard errors: an unknown node (lists the node names), a node
  twice, a node in both lists, an exclusion outside every included
  subtree, `bones = []`.
* **Clip tracks.** A `kind = "param"` track can drive a clip:
  `entity.<model>.clip.<clip>.weight` ([0, 1]),
  `.speed` ((0, 100]) or `.time` (seconds, [0, clip duration]). The
  clip needs an `[[animation]]` entry. A speed track is integrated
  over the frames at parse time (f64 sum of `speed(f) / fps`), so the
  clip time at frame N is a table look-up of N. A time track replaces
  the clock (the pose is the clip at that time; `mode` and
  `time_offset` would do nothing and are refused). One driver per
  value: a weight track with a static `weight` or with fade keys, a
  speed track with a static `speed` or a time track, are hard errors.
* **Rest-pose reset.** When any weight of a model varies over the
  shot (envelope or weight track), properties the active clips do not
  write would keep last frame's value. `rig::reset_rest_pose`
  (PostUpdate, before `AnimationSystems`) restores the captured rest
  pose of every node first, so frame N is a pure function of N.

Examples: `scenes/anim-fox-crossfade.toml` (18 frames; a shard
`--frame-range 8..10` equals frames 8-10 of the full render),
`scenes/anim-fox-mask.toml`, `scenes/anim-fox-clip-tracks.toml`.

### 19.2 Morph weight tracks and bone pose tracks (WP-E2)

```toml
[[entity]]
name = "fox"
model = "models/Fox.glb"
bone_mode = "add"      # override (default) | add; only with a bone track
morph_mode = "override" # override (default) | add; only with a morph track

[[track]]
kind = "param"
target = "entity.cube.morph.Key 1"            # target name (any node)
# target = "entity.cube.morph.Main/Key 5"     # node-scoped name
# target = "entity.cube.morph.7"              # target index
# target = "entity.fox.bone.b_Neck_04.rotation"     # [x, y, z] degrees, Euler XYZ
# target = "entity.fox.bone.b_Neck_04.translation"  # [x, y, z] node units
# target = "entity.fox.bone.b_Neck_04.scale"        # [x, y, z] > 0
```

* Morph names come from the mesh's `extras.targetNames`; a name that
  appears on several meshes addresses all of them; unknown names list
  the valid targets. Values in [-1, 1].
* Tracks are written by `rig::apply_pose_tracks` after Bevy's
  `AnimationSystems` and before `TransformSystems::Propagate`, so they
  win over a clip on the same property (`override`) or compose with
  it (`add`: rotation multiplies after the clip's, translation adds,
  scale multiplies; morph weights add). `add` turns the rest-pose
  reset on, so a property a track leaves behind never leaks into the
  next frame. Both systems are ordered before `save_captured_frames`
  (PostUpdate), which advances `FrameTick`: they sample the same frame
  as the clips and the timeline (Update). Unordered, they sampled the
  next frame (a step keyed at frame 4 showed in image 3); checked by
  the step scene `scenes/gltf/gltf-rig-probe-reflector.toml`.
* Warning: in the default `override` mode a bone `rotation` track
  REPLACES the node's local rotation — the clip's when a clip plays,
  and the glTF rest (bind) rotation when none does. On models whose
  joints have non-identity rest rotations (CesiumMan) a small
  "turn the head" value like `[0, 0, -12]` therefore folds the joint
  to that absolute angle, not by 12 degrees. For an offset from the
  rest or clip pose use `bone_mode = "add"` (the track's rotation is
  composed after the existing one).
* Any node can be addressed, joints included; skinned meshes follow
  the joints. Styles: pbr, toon (the outline shell is the same skinned
  / morphed mesh) and flat — tested with
  `scenes/gltf/gltf-morph-tracks{,-toon,-flat}.toml`,
  `scenes/anim-fox-bone-track.toml`,
  `scenes/gltf/gltf-rigged-bone-track-toon.toml`.
* Known gap: the toon outline shell offsets along the normal by a
  constant, so on a strongly morphed mesh the outline width is not
  scaled by the morph delta (cosmetic).

### 19.3 Attaching objects to glTF nodes (WP-E3)

`parent = "<model>/<node>"` on a shape `[[entity]]` or on a model
entity hangs it from a node (a bone) of a model entity. The child's
`position` / `rotation` / `scale` are local to the node and inherit
the node's global transform, the model's own scale included (Fox is
0.01, so local units are centimetres). `rig::resolve_rigs` finds the
node by name under the model's scene root and inserts `ChildOf`; the
load gate holds the tick until every attachment is verified, then
Bevy's transform propagation (after the animation pass, same frame)
moves the child — no one-frame lag. Measured on
`scenes/anim-fox-attach.toml`: the marker centre is within 0.06 mm of
the independently evaluated `b_Head_05` world position over frames
0-11 (the bone moves 2-10 mm per frame).

Refused: an unknown node (lists the node names), a model hanging from
its own skeleton, cycles across models, a shape name that is also
`model/node`-ambiguous, physics on an attached entity, an `[[ik]]`
joint or emitter follow chain that hangs from a node, a light parent
(follow-up).

### 19.4 Rigs with baked probes and planar reflectors

Clips, clip tracks, morph / bone tracks and attachments are pure
functions of `FrameTick`, so the other passes that render the scene see
the same pose:

* **Baked probes** (`[[probe]] source = "bake"`). The capture run holds
  the frame clock at `bake_frame`, so the probe sees the pose of that
  frame: in `scenes/gltf/gltf-rig-probe-reflector.toml` (every rig track
  steps at frame 4) the probe texels baked at `bake_frame` 0 and 3 are
  equal, those at 4 and 7 are equal, and 3 differs from 4. The bake
  cache key hashes the scene text, so editing any rig track (or a clip
  entry, or an attachment) changes the key and re-bakes; measured for a
  bone, a morph and a clip-time track edit (key and texels both change),
  and an unchanged scene is a cache hit.
* **Planar reflectors** (`[entity.reflector]`). The mirrored camera
  renders the same world in the same frame, after transform
  propagation, so the mirror image of a skinned, morphed or attached
  object matches its direct pose: in the step scene frames 0-3 are
  byte-identical and frames 4-7 are byte-identical (a mirror one frame
  late would make frame 4 differ from frame 5).
* `scripts/check-models.py` checks both on the step scene (frames and
  bake frames), and `describe_scene` lists the probes and the models of
  such a scene together.

**IK (`[[ik]]`).** Bevy has no built-in IK. The spike verdict's
third-party candidates were spiked and rejected: `bevy_fabrik`
0.2.1's own compatibility table lists Bevy 0.15 only (docs.rs,
2026-11-11) — no Bevy 0.20 support, so it is NOT adopted;
`bevy_2d_inverse_kinematics` is 2D-only. The solvers are owned
(`src/animation.rs`, ~100 lines) and deterministic by construction:

```toml
[[ik]]
name = "arm"                 # unique in the scene
kind = "two-bone"            # two-bone | fabrik
joints = ["j0", "j1", "j2"]  # shape-entity names, root first;
                             # two-bone needs exactly 3, fabrik 2..=16
target_entity = "target"     # exactly one of target / target_entity
# target = [1.5, 2.0, 0.5]   # ...or a fixed position
pole = [0.0, 0.0, 1.0]       # two-bone only: elbow bends toward this
                             # direction (default [0, 0, 1], normalized)
iterations = 10              # fabrik only: cap, 1..=64 (default 10);
                             # on a two-bone entry it is a hard error
epsilon = 0.001              # fabrik only: metres (default 0.001)
```

* Two-bone is closed-form: law of cosines for the root angle,
  elbow placed by a Rodrigues rotation toward the pole.
  Transcendentals go through `libm` (`acosf`/`sinf`/`cosf`) — the
  same cross-platform-trig condition as the physics verdict.
  Unreachable targets clamp to full extension; targets inside the
  inner circle (`|l1 - l2|`) clamp to the folded limit. The root
  never moves.
* FABRIK runs at most `iterations` forward/backward passes and
  stops early only when the end effector is within `epsilon` of the
  target — a state-only condition, never a wall-clock budget.
  Unreachable targets stretch the chain straight toward the target.
  The iteration cap is pinned in the scene file because convergence
  depends on it.
* Bone lengths are computed at parse time from the joints' authored
  positions and never change during the run (IK never stretches a
  bone); a zero-length bone is a hard error. Joint names must be
  declared entities; `target_entity` must be a declared entity and
  not one of the chain's own joints. A joint in two chains is a hard
  error. `epsilon` on a two-bone entry and `pole` on a fabrik entry
  are hard errors — each would be silently ignored on the wrong kind
  (the same rule as `iterations` on two-bone).
* IK runs after `apply_timeline`, so a track on a chain ROOT joint
  or on a `target_entity` moves it first and IK solves from the
  tick-determined positions. A track on a non-root joint is a hard
  error (IK would overwrite it every frame). All chains solve from
  the same tick-start snapshot of those positions: IK outputs never
  feed another chain in the same tick (a `target_entity` that is a
  joint of another chain is read at its pre-IK position). Only joint
  translations are written (joints render as spheres); rotations
  and scales are untouched.
* Verification is short-horizon (6 frames) plus `render-twice`:
  FABRIK pins must pass render-twice, because convergence depends
  on the iteration count. Unit tests for both solvers live in
  `src/animation.rs` (`#[cfg(test)]`): reach, bone-length
  preservation, pole side, unreachable clamps, and FABRIK
  bit-identity for identical inputs.

Examples: `scenes/anim-ik-two-bone.toml` (3-sphere chain, target
track-driven, pin frame 5, hash
`2c70d0c0d5aa757dcd239642e077586a7e54282a0edf09027de19f5648428c44`),
`scenes/anim-ik-fabrik.toml` (5-joint
chain, `iterations = 10`, target track-driven, pin frame 5, hash
`28357711d5e279b00ffcb4d931633e8753608289ce9a5b81b5cefc7a99b6e5e4`).

**What is NOT here.** No `director run` wiring (team 1 owns the
fixed loop — these systems are `FrameTick`-driven so the merge is a
re-schedule). No live-input IK targets (targets come from TOML or
timeline-driven entities, never from a mouse position in a pinned
run). No IK on glTF bones (the IK solvers drive shape entities; bones
take pose tracks). Secondary motion on glTF bone chains is §19.5
(`[[spring]]`); there is no cloth. No third-party IK crate is adopted.

### 19.5 Spring-bone chains: secondary motion (`[[spring]]`, WP-J1)

Registry entry: `animation.spring` (`verify = "render-twice"`). Bevy
0.20.1 has no spring bones, cloth or secondary motion (no hit in
`bevy_animation-0.20.1/src`). The engine follows the VRM 1.0 spring
bone (`VRMC_springBone`, the joint update of three-vrm's
`VRMSpringBoneJoint`; bevy_vrm1's `spring_bone.rs` was read as a
reference, no dependency): every joint of a chain has a tail (the next
joint); each step the tail keeps part of its last displacement
(inertia, `1 - dragForce`), is pushed toward the animated rest
direction (`stiffness`), along `gravityDir` (`gravityPower`) and by the
wind, is put back at bone length from the head, pushed out of sphere /
capsule colliders (`hitRadius` + collider radius) and back to bone
length, and the joint's local rotation becomes `animated local rotation
* fromTo(bone axis, new tail direction)`.

```toml
[[spring]]
model = "fox"                 # a [[entity]] with model = "..."
chain = "b_Tail01_012"        # root node: the chain follows single children
                              # to the leaf ...
# chain = ["Bone", "Bone.001"] # ... or an explicit list, each the child of
                              # the previous. 2..=32 nodes; the last is the
                              # tip (not rotated).
stiffness = 1.0               # [0, 32], default 1 (VRM stiffness)
damping = 0.4                 # [0.01, 1], default 0.4 (VRM dragForce:
                              # share of the motion lost per 1/60 s)
gravity = 0.0                 # [0, 32], default 0 (VRM gravityPower)
gravity_dir = [0, -1, 0]      # world axes, non-zero, normalized; needs gravity > 0
radius = 0.0                  # joints' hit radius in metres, [0, 1]; needs colliders
colliders = [                 # at most 16
  { node = "b_Spine01_02", offset = [0, 0, 0], radius = 0.1 },            # sphere
  { node = "other/b_Head_05", radius = 0.05, tail = [10, 0, 0] },         # capsule
]                             # node: this model's node or "<model>/<node>";
                              # offset / tail in node units, radius (0, 4] metres
wind = [1.5, 0, 0]            # world axes, gravity units, each in [-32, 32]
wind_turbulence = 0.6         # [0, 1], default 0: gusts; needs wind
wind_frequency = 1.5          # (0, 10] Hz of scene time, default 0.5; needs turbulence
wind_seed = 7                 # u32, default 0; needs turbulence
```

**Determinism and frame rate.** VRM steps once per rendered frame,
so its result depends on the frame rate and on which frames were
rendered. Here:

* Each frame interval `1/fps` is split into `ceil(240 / fps)` equal
  sub-steps (exactly 1/240 s at 24, 30, 48, 60, 120 fps). The animated
  pose (the chain's parent world transform, the joints' animated local
  transforms, the collider nodes) is interpolated across the interval
  (linear translation / scale, normalized-lerp rotation: no
  transcendental functions). VRM's per-step terms are rescaled so a
  1/60 s step is exactly VRM's rule: inertia keeps `(1 - damping)^(60 h)`
  per step of `h` seconds (`libm::powf`), and the push is the
  acceleration `60 * (stiffness * rest_dir + gravity * gravity_dir +
  wind)` applied as `a h^2` (VRM's `F * delta` at `delta = 1/60`). The
  result is a Verlet integration of a damped, length-constrained chain:
  the same motion at every frame rate that divides 240. Measured on
  `spring-fox-step` and its `-30fps` / `-60fps` copies (same step time):
  at 0.5 s the frames differ from the 24 fps frame by mean abs 0.08
  (30 fps) / 0.30 (60 fps) on the 0-255 scale while the tail's own lag
  is 1.03 against the no-spring scene; at 0.83 s 0.001 / 0.005; settled
  frames are identical. The residue is the hip step itself, which a
  frame grid samples over one frame interval (1/24 vs 1/60 s).
* The state after frame N is a pure function of the animated poses of
  frames 0..=N. Frame 0 starts at rest in the animated pose (tails at
  their animated positions, no velocity). When a render skips frames
  (`--frame-range`, `--stride`, `--preview`, a probe bake capture),
  `spring::spring_catch_up` (Update, after `rig::resolve_rigs`, before
  the timeline) re-simulates every skipped frame on the CPU without
  rendering: for each frame it runs the frame-pure pose drivers in the
  engine's own `SpringPoseEval` schedule (`apply_timeline`,
  `apply_param_tracks`, both clip seek systems, `rig::reset_rest_pose`,
  Bevy's `animate_targets`, `rig::apply_pose_tracks`), reads the
  local transforms and steps the chain; the regular pass then
  evaluates the current frame. A tick that repeats (pre-roll, the load
  gate) re-simulates from frame 0 again, because the first passes can
  run before Bevy's animation graphs are live. Measured:
  `--frame-range 9 14`, `--stride 5`, `--preview` and a second full
  render of `spring-fox-step` are byte-identical to the full render;
  so are a shard of `spring-fox-walk` (with a planar reflector and a
  probe baked at frame 12) and `--stride 7` of `spring-rod-collider`
  (`tests/spring_shard.rs`). Cost: CPU only, a few milliseconds per
  skipped frame for a Fox.
* With the render plan (WP-G). A strided or sharded render of a
  motion-blur scene renders an unsaved frame N - 1 before each saved
  frame N, and a physics scene renders every frame from 0. The spring
  does not take part in the plan; it keys on the tick only. A plan
  frame that follows the previous one is one regular step; a gap in
  the plan is re-simulated on the CPU as above; nothing is stepped
  twice. Gate: `spring-fox-blur-grain` (motion blur + film grain) and
  `spring-fox-tip-light` (an `[entity.light]` carried by the tail's
  tip marker, motion blur): `--stride 5`, `--preview`,
  `--frame-range 7 9` and `--frame-range 3 11 --stride 4` equal the
  full render (`tests/spring_shard.rs`).
* `[[spring]]` is a root-file table: an `[[include]]` fragment cannot
  carry it (fragments merge entities, tracks, lights and the other
  listed rows only), so the fragment rule for unused `bone_mode` /
  `morph_mode` has no spring counterpart.
* World space. World transforms are composed from the local
  `Transform`s up the `ChildOf` chain (the products Bevy's propagation
  computes), so a model moved by a translation track, or hanging from
  another model's joint, swings its chains.
* Order. `spring::spring_step` runs in PostUpdate after
  `rig::apply_pose_tracks` (clips and bone tracks are final) and before
  `TransformSystems::Propagate` and `save_captured_frames`: skins, the
  toon outline shell (the same skinned mesh), objects attached to a
  chain joint (`parent = "fox/b_Tail03_014"` follows with no lag), the
  planar reflector's mirrored camera and probe captures all see the
  simulated pose of the same frame. Morph weights are untouched. The
  spring's model restores its rest pose before every animation pass
  (`rig::reset_rest_pose`), so the spring's own rotation never feeds
  into the next frame's "animated" pose.

**The gate (`scenes/gltf/spring-fox-step.toml`).** The Fox's clip is
frozen by a clip time track; a bone track yaws `b_Hip_01` by 40 degrees
between frames 7 and 8. Against `spring-fox-step-off` (no `[[spring]]`):
frames 0-7 are byte-identical (the chain is exactly at rest), frames
8-26 differ (mean abs 1.93 at frame 8, 0.95 at 10, 0.44 at 16, 0.09 at
20, 0.01 at 25), and frames 27-47 are byte-identical again (settled to
the animated pose). At the extremes of the legal ranges
(`spring-fox-step-extreme`: stiffness 32, damping 0.01;
`spring-fox-step-heavy`: stiffness 0, damping 1, gravity 32) the
frame-to-frame change decays to zero within 11 and 6 frames of the
step, no frame is non-finite. The solver's unit tests
(`src/spring.rs`) cover rest stability, lag and settle, 24 / 30 / 60
fps agreement (tip within 5 mm at common times), bounded motion at
every extreme with gusty wind, sphere collision and the wind noise.

**Refused (hard errors naming the rule).** An unknown model (lists the
models); an unknown node (lists the nodes); a chain root with several
child nodes (lists them: write the chain as a list); a listed node that
is not the child of the previous one; fewer than 2 or more than 32
nodes; a chain root that is a scene root; a joint simulated by two
springs; a `rotation` bone track on a simulated joint (one driver per
value; tracks on the chain's parent are how you move it, translation /
scale tracks on chain nodes are allowed); a chain that hangs below
another spring's joint (nested chains); a collider on a simulated joint
or below one; a spring or collider model that hangs from an `[[ik]]`
joint or from another spring's joint; `[physics]`, `[gameplay]`,
`[[behaviour]]` or `[character]` in the same scene (their state is not
reproduced by the frame-pure re-simulation, so a shard would not equal
the full render); every range above; `gravity_dir` with gravity 0,
`radius` without colliders, `colliders = []`, `wind = [0, 0, 0]`,
turbulence / frequency / seed without wind or without turbulence; more
than 16 colliders or 64 springs; unknown keys. `[[spring]]` is
root-only (a fragment cannot declare one, like `[[animation]]`).

**Known limits.** No angle limits, no per-joint parameters (one set
per chain: split a chain into springs on separate branches instead),
no collision between chains or with the chain's own body unless a
collider is declared, no cloth (a cape is a few parallel chains on a
model that has them). The pose interpolation inside a frame is linear,
so a pose that jumps between two frames is spread over that interval.
Colliders push the tail out, then the bone-length constraint moves it
back by up to about 1 mm (measured 0.2297 against 0.23 in
`spring-rod-collider`), as in VRM.

Examples: `spring-fox-step` (+ `-off`, `-toon`, `-30fps`, `-60fps`,
`-extreme`, `-heavy`), `spring-fox-walk` (Walk clip on a translation
track, gravity, gusty wind, a marker on the tip node, a planar
reflector, a probe baked at frame 12), `spring-rod-collider`
(RiggedSimple with its own clip, a shaken base, wind and a sphere
collider: the tail stays 0.2297-0.5455 m from the sphere centre, never
inside 0.23), and the negatives `spring-bone-track-neg`,
`spring-branch-neg`, `spring-radius-nocollider-neg`,
`spring-damping-range-neg`, `spring-collider-on-joint-neg`. MCP
`describe_scene` lists each model's `springs` (joints, simulated
joints, tip, every resolved parameter and collider, `substep_hz`).

## 20. Audio (`[audio]`, loop 12, Team 4)

Two halves with opposite determinism contracts, kept strictly apart.
Registry entries: `audio.playback`, `audio.spatial`,
`audio.trigger-log` (kind `audio`).

**Live playback is windowed `director run` only, and non-deterministic
by construction.** Bevy's `AudioPlugin` (`bevy_audio` 0.20.1, rodio
0.22.2 / cpal 0.17.3) mixes on the audio device's clock, so a live
playback can never be pinned: it is excluded from every pinned gate,
every manifest hash, and every `director verify` comparison (video
frames only). The plugin is **gated, not default-on**: `headless.rs`
disables `AudioPlugin` on the headless render App (`DefaultPlugins`
includes it whenever the `bevy_audio` feature is on, so the disable
is load-bearing — removing it silently reintroduces device access
into `director render`). The web App disables it too (preview-only,
no `director run`). Team 1's windowed `director run` adds it back
via `audio::DirectorAudioPlugin` — that plugin is the only place
`AudioPlugin` is constructed, and it is never added to a headless App.

**The trigger log is the pinnable piece.** Which sound, at which tick,
at which volume/pan, as a pure function of simulation state. Every
headless render of a scene with an `[audio]` table writes
`audio-triggers.json` next to the frames and the manifest. If a
trigger fires at a different tick in two runs, that is a simulation
nondeterminism bug, not an audio bug — the log is the test
(`render-twice` gate, extended in `check-mechanisms.py` to compare
the log byte-for-byte whenever a render-twice scene emits one).

### TOML grammar

```toml
[audio]
global_volume = 0.9   # linear 0..=1, default 1.0 (windowed playback only)
listener_gap = 4.0    # SpatialListener ear gap, metres, default 4.0 (Bevy's own)

[[audio.clip]]
name = "chime"
file = "audio/chime.wav"  # asset-relative path (assets/audio/chime.wav)
mode = "once"             # "once" | "loop", default "once"
volume = 0.8              # linear 0..=1, default 1.0

[[audio.clip]]
name = "drone"
file = "audio/drone.ogg"
mode = "loop"
volume = 0.5

[[audio.trigger]]
clip = "drone"
tick = 0

[[audio.trigger]]
clip = "chime"
tick = 2
at = [3.0, 1.0, 0.0]     # fixed world position (spatial)

[[audio.trigger]]
clip = "chime"
tick = 6
entity = "bell"           # follow a named [[entity]] / model (spatial)

[[audio.trigger]]
clip = "chime"
tick = 9
volume = 0.6              # override: effective volume = clip x override
pan = -0.5                # declared stereo pan, -1..=1 (non-spatial)
```

**Validation (all hard errors naming the problem, loop-8 lesson):**
unknown trigger clip; `tick >= duration_frames`; unknown `mode`
(valid: `once, loop`); a clip file not ending in `.wav` or `.ogg`;
a clip file missing under `assets/` (the glTF `.glb` precedent —
clips are never downloaded at render time); volume outside [0, 1];
pan outside [-1, 1]; `at` + `entity` together; `pan` + a spatial
source together (declared vs computed ambiguity); an `entity` that
is not an `[[entity]]` or model in the scene; a clip no trigger ever
fires (dead authoring); an `[audio]` table with no clips; unknown
keys anywhere in the table (`deny_unknown_fields`). There is no
clip-level `spatial` flag on purpose: spatialness lives on the
trigger, so one clip can fire spatially once and plainly another
time.

**Decoders: `wav` + `vorbis` only** (Bevy features on the pinned
Bevy 0.20 — `wav` = rodio/hound, `vorbis` = rodio/lewton). No
mp3/flac/aac/mp4 unless a scene demonstrably needs one.

### The trigger log

Format `director-audio-trigger-log/1`, pretty JSON:

```json
{
  "format": "director-audio-trigger-log/1",
  "scene": "audio-trigger-log",
  "frames": { "start": 0, "end": 11, "stride": 1 },
  "listener": "camera",
  "events": [
    { "tick": 0, "clip": "drone", "mode": "loop", "volume": 0.5,
      "pan": 0.0, "distance": null, "source": null,
      "listener": [-6.0, 3.0, 6.0] },
    { "tick": 2, "clip": "chime", "mode": "once", "volume": 0.8,
      "pan": 0.227642, "distance": 10.162127,
      "source": [3.0, 1.0, 0.0], "listener": [-4.95417, 3.0, 6.0] },
    { "tick": 6, "clip": "chime", "mode": "once", "volume": 0.8,
      "pan": 0.028344, "distance": 6.356264,
      "source": [0.181818, 1.0, 0.0], "listener": [0.815928, 3.0, 6.0] },
    { "tick": 9, "clip": "chime", "mode": "once", "volume": 0.48,
      "pan": -0.5, "distance": null, "source": null,
      "listener": [4.95417, 3.0, 6.0] }
  ]
}
```

One event per trigger whose tick is in the **saved frame set**
(`start..=end` step `stride`), in (tick, file-order) order — so a
frame-range shard's log covers exactly its shard, never the whole
scene. `volume` is the effective volume (clip × override). `pan`
is the declared pan for a non-spatial trigger, or the
geometry-computed pan for a spatial one. `distance` / `source` are
null for non-spatial triggers. Floats are rounded to 6 decimals on
output (the physics state-trace precedent).

**How the geometry is computed (pure function of timeline state).**
The listener is the scene camera at the trigger tick: its position
comes from the camera position track active at that tick (first
track by default, latest cut at-or-before the tick once one fires)
and its look-at from the paired look-at track — the same samplers
`apply_timeline` uses (`Track::sample_vec3`,
`Timeline::active_camera_track_name`, `look_at_track_for`). With no
camera tracks at all, the pose is the spawn-site default
([-2.5, 4.5, 9.0], looking at the origin). A trigger's source
position is its fixed `at`, or the named entity's position at that
tick (its `translation` track sample when a track targets it, else
its base position — the same rule `apply_timeline` applies: a track
replaces the base translation). Then, with
`forward = normalize(look-at target - camera position)`:

```
right    = normalize(cross(forward, +Y))   (world +X when looking straight down)
pan      = clamp(dot(normalize(source - listener), right), -1, 1)
distance = |source - listener|
```

A source dead ahead pans 0, due right pans +1. When the source
coincides with the listener (distance ~ 0) the pan is 0. The
example scene's values are re-derived independently from the scene
TOML in `check_audio()` — they are pins, not illustrations.

**What the log is not.** It is not a recording of what rodio
played (headless runs play nothing), and its pan is a prediction
from scene geometry, not a measurement of rodio's output. The
windowed run plays the same triggers from the same ticks; the log
is the check that the ticks (and the geometry behind them) agree.
The log is **not** bound into `manifest.json` (schema v1 untouched
on purpose — a v2 trust pass can add the log hash;
`check-mechanisms.py` compares the file byte-for-byte instead).

### Spatial audio

`SpatialListener` sits on the scene camera (ear gap =
`listener_gap`). A spatial trigger's source position is the fixed
`at` or the entity's live position at the trigger tick. Windowed
playback uses rodio's spatial player, which pans by ear distance —
simple L/R stereo panning (Bevy's own doc note), no HRTF. A
**declared pan** has no knob on Bevy's `PlaybackSettings`, so
windowed playback realises it as a spatial player at a fixed
offset on the listener's right axis (2 m per unit pan); the log's
`pan` value — not that position — is the authoritative record. A
spatial **loop** clip spawns its player at the source position at
its start tick and stays there (it is not tracked as the entity
moves); a second trigger for the same loop clip is a playback
no-op, while the log still records both triggers.

### Windowed playback contract (for team 1's `director run`)

```rust
// in the windowed `director run` App builder, after the scene file
// is parsed and the scene setup is registered:
if let Some(audio) = parsed.audio.clone() {
    app.add_plugins(DirectorAudioPlugin::new(audio));
}
```

`DirectorAudioPlugin` adds `AudioPlugin` (with the scene's global
volume) and a tick-driven trigger system. The system reads
`FrameTick` (advanced once per fixed step by the run loop) and fires
every trigger with tick in `(fired_through, current]` — a slow
frame that advances several fixed steps fires each missed trigger
once (late, never skipped), and a trigger never fires twice. It may
run in `Update` (default) or `FixedUpdate`; the watermark makes both
correct and the difference is only latency, never which triggers
fire. The `SpatialListener` is attached to the camera on the first
trigger-system run (Startup ordering against the scene setup is not
guaranteed, so the attach happens there, not in Startup).

### No-audio-device behaviour (spike result)

This VM has **no audio device**: `/dev/snd` and `/proc/asound` do
not exist. The spike read the vendored `bevy_audio` 0.20.1 source
(`audio_output.rs`): `AudioOutput::default()` calls
`DeviceSinkBuilder::open_default_sink()`, warns "No audio device
found." on error, and stores `None`; the play system early-returns
when the stream is `None`. So bevy_audio **silently no-ops**
without a device — no panic, no hang — and a probe verified
that empirically on 2026-11-11
with a minimal Bevy app (`AudioPlugin` + one looping `AudioPlayer`,
30 `App::update()`s, exit 0 in ~2 ms; cpal/ALSA failed to open the
default device on stderr — "cannot find card '0'" / "Unknown PCM
default" — and nothing hung or panicked). (The probe's first version
panicked on `IoTaskPool has not been initialized yet` — a probe bug:
it omitted `TaskPoolPlugin`, which `AssetPlugin` needs. The
"No audio device found." warn itself goes through the `log` crate
and is not visible without a logger; the observable outcome — exit 0
with the ALSA open failure on stderr — is the verification.) But that
is only a fallback property:
`director render` never initialises the plugin at all, so the
no-device behaviour is never exercised by a render. **Live playback
+ spatial hearing on a host WITH an audio device is still an open
item**: a device host must run a windowed `director run` with
`scenes/audio-trigger-log.toml` and confirm sound, and that the
trigger ticks match the log. No fake sink was built, and none will
be — the plugin is gated out of headless, never stubbed.

### Explicitly out of scope

- **Deterministic offline audio render / offline mixer: NO-GO**.
  `bevy_audio`/rodio has no offline sample
  path; rendering audio deterministically would mean writing a
  separate offline mixer — a different tool, not a use of
  `bevy_audio`. Do not build one in a later loop without a new
  verdict.
- **The film's audio is untouched.** `finish.rs` muxes an ffmpeg
  lavfi bed after render; nothing in loop 12 disturbs it, and the
  trigger log never feeds into it.

## 21. Gameplay logic, HUD, and game state (loop 12, Team 5)

Loop 12 turns Director from a renderer into a game engine. This
section is Team 5's scope: the gameplay
primitives (health/damage, triggers, state machines, events), the
headless HUD, and declared-state save/load. Team 1 owns the
fixed-timestep loop and `director run`; `step_gameplay` runs in
`FixedUpdate` in run mode AND in `Update` in render mode (loop 13).
Registry kinds: `gameplay`, `ui`, `game-state`.

**The tick contract (read before touching any of this).** The only
clock is `FrameTick`. No gameplay or HUD system reads wall-clock
time or `Time` (virtual or real) — a `Time` read in a gameplay
system is a review-blocking defect. `step_gameplay` is tick-driven:
on each invocation it processes ticks `last_processed + 1 ..=
FrameTick`, each tick exactly once, so the same code is correct in
headless `Update` (one invocation per rendered frame) and in team
1's `FixedUpdate` (one tick per fixed step; a duplicate invocation
with no new tick is a no-op). The system set must be added to
exactly ONE schedule per `App` — never both. Ordering inside one
tick: damage → triggers → state transitions → trace line; animation
runs after gameplay (`step_gameplay` sits before
`drive_gltf_animation` in the chain), so the spike's "damage before
state transitions before animation" order holds in both modes.
Events are collected in a `Vec` in emission order and consumed in
that order — there is NO `HashMap` iteration anywhere in the event
path. All randomness would come from the declared scene `seed`
(top-level `seed = 42`); nothing in loop 12 consumes randomness
yet, so the seed is recorded (trace, event log, save file, render
manifest `render.seed`) and reserved for future RNG use.

**Health / damage (`gameplay.health-damage`).** `[entity.gameplay]
health = 100.0` gives a plain shape entity a health pool (current
starts at max; only shapes — a kit expands into parts, a model /
heightmap / particles entity has no single body to damage, so the
table on one of those is a hard error). `[[gameplay.damage]]`
(`tick`, `target`, `amount`) subtracts at the tick boundary;
damage clamps at 0, so `current == 0.0` IS the dead test, and
reaching 0 emits a `died` event after the `damaged` event. Parse
time proves the tick is inside the scene, the target exists AND
has health, and the amount is finite and > 0 — a damage entry for
an entity without health is a hard error naming the target, never
a silent no-op. Example: `scenes/gameplay-damage.toml` (damage at
tick 3, 25 off 100 HP); the pinned frame 5 shows the HUD reading
"HP 75 / 100".

**Triggers (`gameplay.triggers`).** `[[gameplay.trigger]]` (`name`,
`shape = "aabb" | "sphere"`, `center`, `size` for AABB full
extents / `radius` for sphere, `target`) tests the target
entity's `Transform` against the zone every tick and emits
`enter:<name>` / `exit:<name>` on change. Containment is a closed
interval (loop 13, A3 — same rule as `[[zone]]` above):
`|p - center| <= size / 2` per axis for an AABB,
`distance(p, center) <= radius` for a sphere; exactly on the
boundary reads inside. This is the AABB/sphere
containment fallback the spike orders first — it does not block on
the physics team; sensor colliders from physics are the later
upgrade path and emit the same event names into the same log.
Shape/key mismatches (a `radius` on an AABB, a missing `size`,
a non-positive radius) are hard errors, as are duplicate zone
names and unknown targets. Example: `scenes/gameplay-trigger.toml`
(hero slides through the "gate" AABB; enter at tick 2, exit at
tick 4; pinned frame 3 reads "STATE inside").

> **Float-fragile boundary (loop 14, A4).** Zone boundaries are
> inclusive (`<=`), but the comparison is in f32 on the SIMULATED
> position. Positions built by per-tick accumulation (axis offsets,
> timeline sampling) can land at 0.50000024 for an intended 0.5,
> which reads OUTSIDE. Do not author an entity to rest exactly on a
> zone face via accumulated motion: inset the face by ≥1e-3, or
> drive entry with a track keyframe exactly on the face, or use a
> timer/state condition instead. The probe
> (`check_zone_boundary_float`, loop-14 design doc §5.2) asserts the
> measured outcome per the loop-14 design doc's §7 item-2 decision
> rule; if it reads inside, the warning keeps the mechanism but the
> 0.50000024 example is replaced by the measured value.

**State machines (`gameplay.state-machine`).**
`[[gameplay.state-machine]]` (`entity`, `initial`) plus
`[[gameplay.state-machine.transition]]` (`on`, `from`, `to`) is
an enum component (the current state, a plain string) plus a TOML
transition table — a generalization of the timeline `Cut` concept.
The event vocabulary is closed: `damaged`, `died`,
`enter:<zone>`, `exit:<zone>` for a declared zone; any other `on`
is a hard error naming the value, as is a duplicate (`on`, `from`)
pair (one pair maps to exactly one `to`). Transitions run in one
pass over the tick's causal events, in emission order; a
transition's own `state` event does NOT feed back into the same
pass (no chaining within a tick). A machine with no transitions is
a hard error (it can never change state). Example: the damage
scene's idle → hurt on `damaged`; the trigger scene's idle →
inside on `enter:gate`.

**Events (`gameplay.events`).** Events are Bevy messages
(`GameEvent`: tick, kind, target, detail) AND a serializable log:
every headless run of a gameplay scene writes `events.json` next
to the frames (`{seed, events: [...]}`), plus a per-tick state
trace `trace.jsonl` (health / states / trigger inside-flags /
events, one JSON object per tick). Both files are capped at the
last covered tick (loop 13, B2): the final fixed step simulates
one tick past the last saved frame, and its trace line — and any
event it fired — is dropped on write, so `trace.jsonl` for an
N-frame run holds ticks 0..=N-1 only. This is the same rule as the
team-1 state trace / input log (`TraceCap`) and the physics trace. Kinds: `damaged`, `died`,
`enter:<zone>`, `exit:<zone>`, `state`, `button:<id>`
(windowed-only). A restore run's log covers only the events that
process emitted (post-restore ticks); the full run's log is the
complete record. The gate is `render-twice` on the damage scene
(frame hashes identical AND `events.json` byte-identical —
`check-mechanisms.py` compares the log files when both renders
wrote them).

**Kinematic character controller (`gameplay.character-controller`,
`gameplay.character-slide`, `gameplay.character-jump` — loop 13
wave).** The loop-12 verdict RESERVED this as §7 gameplay logic,
not physics — and loop 13 lands it that way: a `[character]`
table plus one `FixedUpdate` system that REPLACES
`apply_input_motion` when present (never both — the two would
fight over the player transform). No Avian rigid body owns the
player, no shape casts, no dependence on the physics clock (the
run-mode physics-stepping fix, landing in parallel, is irrelevant
to this system). Per tick, in order: horizontal velocity from the
shaped axes (`move_x_axis` / `move_z_axis` × `move_speed`, same
sources as the parabola path, including `gamepad:<Axis>` axes);
vertical velocity under gravity (`vy -= g * dt`, `g` from
`[character] gravity`, default 20.0); jump sets `vy = sqrt(2 * g
* jump_height)` — the velocity that reaches exactly
`jump_height` — and only when grounded (jump key is `[input]
jump_key`, plus `[input] jump_button`); integrate per axis with
collision resolution after each axis (X, then Z, then Y).
Resolution pushes the player AABB out along the moved axis
(minimum penetration on that axis); **sliding falls out of
per-axis resolution for free**: walking diagonally into a wall,
the X step is blocked while the Z step still moves. Grounded is
set when the Y step pushes the AABB UP (it landed on a top face);
gravity re-applies every tick, so flat ground re-grounds every
tick and walking off a ledge starts a fall. `character_grounded`
is false at tick 0 by definition: tick 0 is the spawn pose before
any step, and `grounded` is only set by a Y-push during a step. A
hero spawned resting on the floor reads grounded=false at tick 0
and true from tick 1. No step-up: a step face blocks horizontal
motion like any wall (documented limitation).

```toml
[character]
player = "hero"                    # default: [input] player; error if neither
half_extents = [0.5, 0.5, 0.5]    # player AABB half extents (default [0.5, 0.5, 0.5])
gravity = 20.0                     # world units/s^2 downward (default 20.0)
```

Collision set: static, non-sensor colliders only — entities with
`[entity.collider]` + `[entity.rigid-body] kind = "static"`.
Cuboid is exact (AABB vs AABB); ball is sphere-vs-AABB via the
closest point on the AABB; capsule and cylinder are bounding-AABB
approximations (capsule half extents `[r, length/2 + r, r]`,
cylinder `[r, height/2, r]`). Sensors never push; dynamic /
kinematic bodies are ignored by the controller. The collider list
is built once at setup from the resolved scene into a
`StaticColliders` resource — pure data, no Avian query at
runtime, so the controller runs identically in headless run mode
and in windowed `director run`. **Static colliders do not need a
`[physics]` table** (loop-13 change to the loop-12 rule): a
static, non-sensor collider without `[physics]` resolves as pure
scene data for the controller and spawns no Avian components
(no plugin is inserted, so nothing simulates); dynamic /
kinematic bodies and sensors still require `[physics]` — a
sensor with no solver would never report, and a dynamic body
with no solver would never move, so those stay hard errors.
Loud errors (loop-8 lesson): `[character]` with no player; a
`[character] player` that disagrees with `[input] player`; a
translation track on the controller player (the controller owns
the player position); `jump_ticks` set together with
`[character]` (the jump is velocity-based; the parabola model
does not apply); a static collider entity with non-zero rotation
(the controller's colliders are axis-aligned); a ball collider
with non-uniform entity scale (the radius is only well-defined
for uniform scale). Determinism: a pure function of (scene file,
input log) — f32 arithmetic, fixed dt, no wall clock, no RNG, no
iteration-order dependence (colliders resolve in scene-file
order; fixed axis passes, never "until converged"). Unlike a
rigid-body solver, AABB resolution is NOT chaotic (no solver
state, no contact caching), so a ±1 LSB input difference stays a
±1 LSB position difference — but verification still follows the
simulation rule: short-horizon pixel pins (12 frames) + the
per-tick state trace as the primary gate (the trace carries
`character_velocity` and `character_grounded` alongside the
player position, all at 6 decimal places). Examples:
`scenes/character-fall.toml` (gravity 40, lands ~tick 10, pinned
frame 11), `scenes/character-slide.toml` (diagonal walk into a
wall, slides along it, pinned frame 11),
`scenes/character-jump.toml` (grounded jump, pinned frame 11
near the apex). Save/load DOES snapshot character state since loop
14 (`GameSnapshot` v2 carries the typed character state —
position / velocity / grounded — see the save/load paragraph
below); a save/load round-trip of a character scene is covered by
the v2 gate (`save-load-check --mode run`).

**HUD — text (`ui.hud-text`) and layout (`ui.hud-layout`).** The
`[hud]` table (`enabled = true` by default; `enabled = false`
resolves to no HUD at all) declares text elements, bars, and
buttons. `[[hud.text]]` renders a template every frame from game
state: `{health:<entity>}`, `{max_health:<entity>}`,
`{state:<entity>}`, `{tick}` — any other placeholder is a hard
error naming it, as is a placeholder naming an unknown entity.
Full `[[hud.text]]` grammar (loop 13, B1 — every field is
required, none has a default): `id` (string, non-empty, unique
across ALL HUD elements — text, bar, and button share one id
namespace), `template` (string — the field is `template`, not
`text`; a `text = ...` field is an unknown-field hard error),
`position` (`[x, y]` in pixels from the top-left corner, finite
and >= 0), `font_size` (number, finite and > 0), `color` (`[r, g, b]`,
each 0–255 — required; omitting it is a missing-field parse error,
not a default colour). `[[hud.bar]]` is a background panel + a fill whose width is the
entity's health fraction (the entity must have health, or the bar
is a hard error). Layout is a pure function of the declared
`position` / `size` / `font_size` + the resolution; no animated UI
element reads wall-clock time (a pulsing element would read
`FrameTick`). HUD updates in `Update`, last in the chain, after
`step_gameplay` — so the HUD in frame N shows the state at tick N.
The font is Bevy's `default_font` feature (embedded FiraMono
subset — the zero-asset path; no font file is vendored, so there
is no licence question), and HUD nodes are spawned at scene setup,
never mid-run (font loading is async; the pre-roll frames settle
the atlas). The camera gets the `IsDefaultUiCamera` marker so the
UI renders into the headless offscreen target. HEADLESS HUD IS
VERIFIED, not assumed: the damage scene's frame 0 (full bar, "HP
100 / 100") and frame 5 (3/4 bar, "HP 75 / 100") are both pinned,
and the two frames differ — the spike's first-gate test, passed.
Example scenes: `scenes/gameplay-damage.toml` (text pin frame 5,
layout pin frame 0), `scenes/gameplay-trigger.toml` (state text).

**Interactive UI (`ui.interactive`) — windowed-only, NOT landed
headless.** `[[hud.button]]` (`id`, `label`, `position`, `size`)
is parsed and validated (duplicate ids across text/bar/button are
hard errors), but `director render` NEVER spawns buttons: they
consume live input and can never be pinned. The spawn +
`Interaction` handling lives in `gameplay::spawn_interactive_hud`
/ `gameplay::handle_button_interactions`, which team 1 calls from
the windowed `director run` path only (a press emits
`button:<id>` as a `GameEvent`). There is no windowed run in loop
12 to verify against, so the entry is `verify = "skip"` with this
note as its evidence — it records the scope decision, not a
mechanism. The damage scene carries one button ("start") to prove
the grammar parses.

**Save / load (`game-state.snapshot`, `game-state.save-load`,
`game-state.snapshot-v2`).**
Declared-state snapshots ONLY, as JSON (`GameSnapshot`, version 2
since loop 14): tick, seed, health (entity/current/max),
state-machine states, trigger inside-flags plus explicit delivered
flags (`SnapshotInside.delivered` per trigger, `zones_delivered`
per `[[zone]]`), the runtime `[state]` values
(`state_values`: the full `GameStateValues` map at the save tick —
loop 14 fix-up, acceptance B; `None` for v1 files and render-mode
saves, which restore from the scene declarations exactly as
before), events-emitted count, scene hash — plus a typed
`character` field (entity, position, velocity, grounded) and a
typed `physics` field (one `SnapshotBody` per Avian body: name,
position, rotation xyzw, linear/angular velocity, sleeping).
Versions 1..=2 are accepted on restore, routed through
`validate_snapshot_for_scene` BEFORE anything is applied: a version
outside 1..=2 is a hard error naming the version; a snapshot that
lacks character/physics state for a scene that HAS the table is a
hard error naming the missing fields — never a silent reset to the
spawn pose; when `state_values` is present, its key set must match
the scene's declared `[state.values]` exactly, both directions —
an unknown key, or a declared key missing from the snapshot, is a
hard error naming the key. v1 files still parse (serde defaults) and restore into
plain scenes; for v1, trigger `delivered` is derived as `inside`
and `[[zone]]` delivered stays false (a documented v1 limitation).
Render-mode saves carry version 2 with the v2 fields null/empty by
construction (`character: null`, `physics: null`,
`zones_delivered: []`, `state_values: null`) — they are NOT version-1 files, but they
validate exactly like a v1 file against a `[character]`/`[physics]`
scene (hard error at restore). Mode table: render mode covers
declared-state snapshots only (no character/physics/state-values —
the render path has no `GameStateValues` resource and no behaviour
system, so runtime state values always equal the declared values);
run mode covers v2 snapshots (character + physics + state values). Restore rebuilds the
scene and re-applies the state, then continues the fixed-step
simulation; a save from a different scene version is a HARD ERROR
(hash mismatch panics at setup, never a silent load). The gate is a
TRACE comparison, not a pixel comparison:
`director save-load-check <scene> --tick T` renders full / part
(snapshot at T) / restore (resume at T) and compares the per-tick
traces — exit 0 iff the part run matches over 0..=T and the
restore run matches over T+1..=frames-1. The v2 gate is
`director save-load-check --mode run` (four legs: character,
physics, tick-0 zone, state-values — `check_save_load_v2`), which additionally
compares `state-trace.json` on every leg and the physics trace
`trace.txt` on the legs whose scene has a `[physics]` table (the
physics and state-values legs). The restore run's trace carries a
seam marker line at tick T (state as restored, no events) so the
seam is visible instead of silent. NO full-World snapshot: a
`World` contains GPU/asset handles and non-deterministic orders;
`bevy_scene` is for authored scenes, not runtime state — a "full
snapshot" that silently drops those is a lie, and this engine does
not ship one. No cloud saves, no multiple slots, no save UI in
loop 12.

**Sharding limit.** A gameplay
scene cannot be frame-range sharded or strided — state is
history-dependent (damage at tick 3 is missed if the run jumps to
tick 5). `run_unified` hard-errors on gameplay + (`--frame-range`
| `--stride` > 1) without a restore snapshot. A restore run is the
exception: it starts at the snapshot tick WITH the snapshot's
state.

**What is NOT in this section (by verdict, not by omission).** No
inventories, quests, or dialogue trees — the spike's genre-system
cut, enforced at review: the primitives compose; the genres do
not land here. No embedded scripting language (TOML behaviours
are team 1's scope; Lua/Rhai is a NO-GO for loop 12). No
deterministic offline audio render. No touch input.

## Simulated particle emitters (`[entity.emitter]`)

Registry entries `particles.emitter` and `particles.emitter-ribbon`.
The CPU particle presets of section 13 are closed-form (each preset
particle's transform is a formula of the frame). The simulated
emitter is the open model next to them: one `[[entity]] kind =
"particles"` with an `[entity.emitter]` table (never together with
`[entity.particles]` — two different emitters, a hard error) is one
emitter whose particles are integrated step by step. Names describe
the mechanism: there is no "sparks" or "trail" switch, only rate,
shape, velocity, forces, curves, collision and render knobs.

```toml
[[entity]]
name = "burst"
kind = "particles"
position = [0.0, 2.5, 0.0]   # emitter position (offset when following)
rotation = [0.0, 0.0, 0.0]   # rotates direction + shape
size = [0.14]                # billboard width / ribbon width scale (m)
color = [255, 255, 255]      # constant colour (or color_over_life)
seed = 11                    # the random stream
[entity.emitter]
max_particles = 256          # 1..=4096 live particles; spawns past it are dropped
rate = 0.0                   # particles per second (continuous)
rate_frames = [0, 24]        # optional [start, end) window for `rate`
prewarm_frames = 0           # 0..=2400 steps simulated before frame 0
substeps = 1                 # 1..=16 integration substeps per frame
shape = "sphere"             # point | box | sphere | cone
shape_size = [0.2]           # box [x,y,z] full extents; sphere [r]; cone [base r]
direction = [0.0, 1.0, 0.0]  # initial velocity axis (normalized)
spread = 70.0                # cone half-angle, degrees, 0..=180
speed = [2.0, 4.5]           # [min, max] m/s
gravity = [0.0, -9.81, 0.0]  # m/s^2, default [0, 0, 0]
drag = 0.1                   # 1/s: v *= exp(-drag * dt)
lifetime = [2.5, 3.0]        # [min, max] seconds
size_over_life = [[0.0, 1.0], [1.0, 0.4]]          # [t, multiplier]
color_over_life = [[0.0, 120, 200, 255], [1.0, 60, 90, 255]]  # [t, r, g, b] sRGB
alpha_over_life = [[0.0, 1.0], [1.0, 0.0]]         # [t, alpha 0..1]
emissive = 2.0               # unlit radiance multiplier (> 1 feeds bloom)
lit = false                  # true = PBR-shaded albedo (pbr only)
blend = "alpha"              # opaque | alpha | additive
sprite = "soft"              # square | disc | soft (generated alpha masks)
render = "billboard"         # billboard | ribbon
follow = "mover"             # optional: ride this shape entity's path
collide_ground = true        # ground plane at ground_height (default 0)
bounce = 0.55                # restitution 0..=1 (default 0.5)
friction = 0.2               # tangential velocity loss per hit 0..=1
kill_on_hit = false
[[entity.emitter.burst]]
frame = 0                    # or: on_event = "died", event_target = "boss"
count = 60
[[entity.emitter.collider]]
shape = "box"                # plane (center + normal) | box (center + size) | sphere (center + radius)
center = [1.0, 0.5, 0.0]
size = [1.0, 1.0, 1.0]
[[entity.emitter.sub_emitter]]
on = "collision"             # collision | death
emitter = "sparks"           # another simulated emitter
count = 3                    # 1..=256 per event
inherit_velocity = 0.3       # 0..=1 of the parent's velocity
```

**Curves.** Every `*_over_life`, `ribbon_width` and `ribbon_fade` is a
keyframe list `[[t, value...], ...]`: at least one key, t in [0, 1]
strictly increasing, piecewise-linear between keys, held outside.
Colour keys are sRGB 0..255 and interpolate in linear space. For
particles t is age / lifetime; along a ribbon t is the position on the
strip (head = 0, tail = 1).

**One step per frame.** The world steps one frame (1/fps s — 1/24 s
at the default 24 fps; `convert` sets the step from the scene's `fps`, so
rates, lifetimes, speeds and gravity keep their meaning — split into
`substeps`) at a time, in this order: (1) integrate every live
particle (gravity, drag, move, age, collide) in emitter then spawn
order, collecting collision and death events; (2) spawn the
sub-emitter children of those events at the event positions
(children of step N first move in step N+1); (3) emit: `rate`
particles for the interval (N-1, N] — the k-th of n is born at
fraction (k+1)/n of the interval, at the emitter position then, and
integrated for the rest of it — then frame bursts and gameplay-event
bursts at N, at the emitter position. Frame N shows the state after
step N. A burst on frame 0 therefore shows its particles at the
emitter on frame 0.

**Collision.** Colliders are world-space: the ground plane
(`collide_ground`), and declared planes, axis-aligned boxes and
spheres. A particle found inside a collider is pushed out along the
surface normal; if it was moving into the surface its normal velocity
is reflected and scaled by `bounce`, its tangential velocity scaled by
`1 - friction`, and one collision event fires (at most one per
substep). `kill_on_hit` kills the particle on that event (the death
sub-emitters fire too). The particle system does not read physics
colliders or terrain heights: declare the surfaces it should hit.
`bounce` / `friction` / `kill_on_hit` without any collider are a hard
error.

**Sub-emitters and events.** A sub-emitter names another simulated
emitter; an emitter that is not fed by anything and has no `rate` or
burst is a hard error (it would never emit), as is a sub-emitter
cycle (unbounded recursion) or an unknown emitter name.
`on_event` bursts read the gameplay event stream (section 21: `died`,
`damaged`, `enter:<zone>`, `exit:<zone>`, `state`) — a hard error
without a `[gameplay]` table. Gameplay scenes cannot be sharded
anyway (section 21), so event bursts are deterministic per run.

**Ribbons.** `render = "ribbon"` draws triangle strips instead of
billboards. `ribbon_source = "particles"` (default): each particle
keeps a position history (a sample per step when it has moved at
least `ribbon_min_distance`), capped at `ribbon_segments` points and
`ribbon_history` frames; the strip runs from the live position back
through it. `ribbon_source = "emitter"`: ONE strip along the
followed emitter's own path — sampled from the follow target's
translation track at `substeps` samples per frame, back over
`ribbon_history` frames — and no particles (rate / bursts are a hard
error; `follow` is required). `ribbon_facing = "camera"` turns the
strip's width toward the camera; `"axis"` + `ribbon_axis` keeps the
width along a fixed world axis (projected off the strip tangent).
Width = entity `size` x size-over-life (particle strips) x
`ribbon_width(t)`; alpha x `ribbon_fade(t)`.

**Follow.** `follow` names a plain shape entity: the emitter position
is that entity's position (or its `translation` track, sampled and
linearly interpolated between frames for substeps) plus the
emitter's own `position`. A physics-driven target is a hard error
(follow reads the timeline path, which a solver-owned body does not
have).

**Determinism.** State at frame N is a pure function of the scene and
N: a jump forward steps from the last state; a jump backward rebuilds
the world from step `-prewarm_frames`. Every random draw is a
SplitMix64 stream keyed on (seed, emitter index, spawn serial); a
spawn dropped at `max_particles` still consumes its serial, so a
particle's draws never depend on pool occupancy. No wall clock, no
RNG crate, no hash-map iteration. `--frame-range 30 30` of
`scenes/particles-burst-bounce.toml` reproduces frame 30 of the full
render bit-for-bit (verified on this host).

**Rendering.** One dynamic mesh per emitter, rebuilt on the CPU every
frame (positions, normals, UVs, linear RGBA vertex colours), drawn with
a `StandardMaterial`: unlit by default (`base_color` = `emissive`, so
colour x emissive is the output radiance), `lit = true` for PBR
shading (then `emissive` is a hard error — it has nothing to scale).
`blend = "alpha"` sorts quads back to front (stable, index tie-break);
`additive` uses `AlphaMode::Add`; `opaque` with a disc/soft sprite
alpha-masks at 0.5 (`alpha_over_life` / `ribbon_fade` with opaque are
hard errors). The sprite masks are generated in code (64x64), no image
files. The mesh carries `NoFrustumCulling` and `NotShadowCaster`.

**Styles.** pbr, toon and flat render unlit emitters identically (the
mesh is a StandardMaterial in every style). `lit = true` needs pbr;
style `wire` is a hard error.

**Known limits.** No per-particle rotation (billboards face the
camera; there is no spin). No shipped art assets: soft-particle depth
fade (`soft_distance`), particle textures and flipbook sprite sheets
(`texture`, `flipbook`) and `follow_rotation` / `follow_scale` exist
(see the agent guide's particle sections), but the images are the
author's. Box colliders are axis-aligned. Collision against declared
primitives only (no physics-collider or heightmap import). One mesh
per emitter means Bevy sorts emitters against other transparent
objects per emitter, not per particle.

## Many point lights (`count` / `placement`, `[lighting]`)

Registry entries `light.many`, `light.shadow-budget` and
`light.clustering`. Bevy's clustered forward renderer assigns every
point light to the view-space clusters its `range` sphere touches, and
each fragment loops over only its cluster's lights, so hundreds of
short-range lights are cheap; on the native (Vulkan) path the cluster
buffers are storage buffers and there is no fixed light cap (the
204-light / 16384-index caps apply only to the uniform-buffer path).
What does not scale is shadows: every shadow-casting point light renders
a 6-face depth cubemap each frame. The engine therefore exposes three
independent layers, each off by default (a scene using none of them
renders byte-identically to before).

### Per-light knobs

```toml
[[light]]
kind = "point"
position = [0.0, 0.25, 0.0]
intensity = 400.0
color = [255, 90, 60]        # sRGB; default white (also valid on directional lights)
range = 1.6                  # m, > 0; Bevy default 20. Light reaches 0 here
radius = 0.03                # m, >= 0; spherical light size (soft highlights)
```

### Compact declaration

`count` (1..=4096) + `placement` expands one row into `count` point
lights. Every layout is centred on `position`; each placement's own
keys are required by it and a hard error on any other placement.

| placement | keys | instance `i` offset |
|---|---|---|
| `line` | `step = [x, y, z]` | `(i - (count-1)/2) * step` |
| `grid` | `columns` (1..=count), `grid_spacing = [x, z]` | column `i % columns`, row `i / columns`, both centred, in XZ |
| `ring` | `ring_radius` (> 0), `ring_start_deg` (default 0) | angle `start + 360 * i / count` from +X towards +Z, in XZ |
| `scatter` | `scatter_size = [x, y, z]` (full extents, >= 0, one > 0) | uniform in the box, from `seed` |

Variation: `intensity_variation = v` (0..=1) multiplies each instance's
intensity by a uniform draw in `[1 - v, 1 + v]`; `hue_variation = h`
(0..=180 degrees) rotates the instance's HSV hue by a uniform draw in
`[-h, +h]` (saturation and value kept; needs a saturated `color` — a
grey light has no hue, so that is a hard error). The stream is one
SplitMix64 sequence from `seed` (default 0); each instance draws five
values in a fixed order (scatter x, y, z, intensity, hue) whether or
not each knob is on, so enabling one knob never moves another's draws.
`seed` with nothing random in use is a hard error, as are `count > 1`
without `placement` and `placement` with `count = 1`.

### Shadow budget

```toml
[lighting]
max_shadowed_point_lights = 4   # point lights that keep a shadow cubemap
point_shadow_map_size = 512     # Bevy PointLightShadowMap, power of two 64..=4096 (default 1024)
```

Rule: without a budget every point light keeps its shadow map (the old
behaviour) and more than 16 point lights is a hard error asking for a
budget. With `max_shadowed_point_lights = N`, point lights (after
`count` expansion, in declaration order, including the preset sun) are
ranked by `shadow_priority` (integer, default 0, higher first), ties by
declaration order (earlier first); the first N keep their shadow
cubemap and the rest render with `shadow_maps_enabled = false`. When
any light is dropped the renderer prints one stderr line with the
count, and `describe_scene` reports each light's verdict
(`extras.shadow_maps`) and `lighting.shadows_dropped`.
`shadow_priority` without a budget is a hard error (it would rank
nothing). Bevy itself can hold at most `max_texture_array_layers / 6`
point shadow cubemaps (device-dependent); a budget above that leaves
the extra lights to Bevy's own order (shadow-enabled, then entity).

### Static ambient light

```toml
[lighting]
ambient_color = [90, 110, 170]  # sRGB 0..255; default white
ambient_brightness = 12.0       # cd/m², finite and >= 0; 0 = no flat ambient
```

Bevy adds a flat ambient term to every PBR fragment. Without these keys
the term is Bevy's `GlobalAmbientLight` default (white × 80) when there
is no `[environment]` preset, and the preset's `AmbientLight` (its own
colour and brightness) when there is one — unchanged, byte-identical.
Either key puts an `AmbientLight` on the camera, which overrides both:
the colour defaults to white, the brightness to the value the scene had
before (80 without a preset, the preset's own brightness with one). No
preset is needed. Under `[gi]` the preset adds no camera ambient light,
so Bevy's global default (white × 80) still lights every fragment on
top of the environment map; setting `ambient_brightness = 0` there
removes it (verified: frame changes), `80` reproduces it. Toon and flat
sample the ambient term only when it is set (by a preset or by these
keys). `wire` has no lighting: the keys are a hard error there.

One driver per value: the `environment.ambient_brightness` param track
animates the same camera `AmbientLight`. With `[lighting]
ambient_brightness` set the track is a hard error (two drivers);
`ambient_color` alone is fine and gives the track a light to drive
without a preset. With no preset and no `[lighting]` ambient the track
is a hard error (nothing to drive). Example: `scenes/ambient-light.toml`
(control: `scenes/ambient-light-off.toml`).

### Clustering

```toml
[lighting]
clustering = "cpu"              # "cpu" | "gpu"; absent = device default (GPU when compute is available)
gpu_index_list_capacity = 65536 # GPU only: Bevy GlobalClusterGpuSettings initial capacities
gpu_z_slice_list_capacity = 1024
cluster_mode = "fixed_z"        # camera ClusterConfig: fixed_z | xyz | single | none
cluster_total = 4096            # fixed_z: total clusters (default 4096)
cluster_z_slices = 24           # fixed_z: depth slices (default 24)
cluster_dimensions = [16, 9, 24] # xyz: explicit grid
cluster_first_slice_depth = 2.0 # fixed_z / xyz: far plane of slice 0 (default 5)
cluster_far_z = 40.0            # fixed_z / xyz: constant far Z; absent = farthest light's range
cluster_dynamic_resizing = true # fixed_z / xyz (default true)
```

`clustering = "cpu"` sets `GlobalClusterSettings::gpu_clustering =
None` so lights are assigned on the CPU; `"gpu"` keeps the compute
path and applies the capacities (a GPU list that overflows is resized
by Bevy after a readback, which can corrupt a few frames — raise the
capacity instead). The `cluster_*` keys need `cluster_mode`, belong to
their mode only, and `none` / `single` take none of them. On this host
both clustering paths render the example identically across runs; the
two paths differ from each other in the last bits.

### Style rule and the preset sun

Toon and flat take every per-light key through the light loop (see
"Style parity" at the end of this file); wire's faces are unlit, so
a per-light key there is a hard error; `[lighting]` is valid
on every style. With an `[environment]` preset the first `[[light]]`
is the preset sun (moved and tinted): `color` or a `count` row there
is a hard error. A `key_light` scalar track writes one intensity to
every light, so it is a hard error together with
`intensity_variation`. Unknown `[[light]]` keys are hard errors.

Example: `scenes/many-lights.toml` — 237 point lights (the night sun,
a 16 x 14 grid of 224 hue-varied short-range lights, and a ring of 12)
over a floor with a sphere and blocks, budgeted to 4 shadow cubemaps
(the sun at priority 2 and the first three ring lights at priority 1).
Control: `scenes/many-lights-off.toml` (the sun alone).

### 9.8 Long-range march aliasing and `jitter` (WP-J3)

**Symptom** (gap 12 of `docs/acceptance/phase2-reference-gap.md`): a
volumetric spot seen from 15 to 30 m shows blotchy, jagged dark holes
in its haze, with edges that step along pixel rows and jump wherever
the surface behind the haze changes.

**Reproduction:** `scenes/volumetric-spot-far.toml`. A spot 16.5 m up
shines down a 44 m box, six thin bars 2 m below the light cut its cone
into shadow sheets, a row of piers gives the rays different lengths,
and the camera looks across the cone from about 20 m.

**Cause: the step size of the march, not the shadow map.** Bevy's fog
pass (`volumetric_fog.wesl`, `fragment`) marches `step_count` equal
steps from where the view ray enters the box to the first opaque
surface (`step_size_world = ray_length_view / step_count`). At each
step it samples the spot's shadow map (`fetch_spot_shadow_without_normal`,
one perspective map with no cascades and no cube faces, filtered by
the camera's `[shadows] filter`). With 48 steps over rays up to ~40 m
long a step is close to 1 m, wider than the shadow sheets. Every pixel
starts at the same point (`jitter` was pinned to 0), so neighbouring
pixels sample the sheets at nearly the same depths, and the in/out
decisions form contours: wood grain in a dim shaft, and blotchy holes
where the shaft is bright enough to saturate. The ray length also
changes at every silhouette behind the haze, which moves every step at
once; that is why the hole edges follow pixel rows and geometry edges.

Measured on the acceptance cathedral (shot 3 with a volumetric copy
of the rose spot, frame 0). The error is the mean abs difference,
after a 5 x 5 box blur, against a 256-step render:

| Variant | Error |
|---|---|
| 48 steps (as authored) | 2.57 |
| 48 steps, directional `shadow_map_size = 8192` (Bevy sizes spot maps by that resource) | 2.76, no better |
| 48 steps + `jitter = 1.0` | 1.23 |
| 96 steps + `jitter = 1.0` | 0.50 |

On `volumetric-spot-far` the same measure is 0.252 for the undithered
march and 0.081 with `jitter = 1.0`.

**What is not the cause:**
- The shadow map resolution: 8192 did not help.
- Cascade or cube-face selection: a spot has neither.
- The depth bias was not varied, because the engine does not expose
  the spot `shadow_depth_bias`. A wrong bias would show acne near the
  occluders, not holes that move with the step size.

**The knob:** `[volumetrics] jitter`, a value in (0, 1], absent by
default. The fork (`vendor/bevy_pbr/FORK.md` F5) offsets each pixel's
march start by `jitter x one step x interleaved_gradient_noise(pixel,
frame 0)`. This turns the contours into fine, static per-pixel noise
that averages to the many-step result. Upstream Bevy behaves
differently in two ways: it reads `jitter` as a world distance, and
its noise changes with the frame count, so a shard or stride render
would differ from the full one. The fork does neither. A dithered
frame is therefore still a function of the pixel and the frame index
alone: shard == full and stride == full hold
(`volumetric-spot-far-jitter`, frames 0 to 2).

The dither is visible as a fine pattern when the shaft is magnified;
`step_count` is the other knob, and both together (96 + jitter) come
closest to the reference.

`jitter` is shared by every box of the view (Bevy's `VolumetricFog`
is per camera) and is not animatable. Hard errors:
- `jitter = 0`: the default, which would change nothing;
- a value outside (0, 1].

Scenes without the key render byte-identically (the shader adds
`Rd_world * 0.0`).

## Volumetric point lights and density noise

Registry entries `volumetrics.point-light` and
`volumetrics.density-noise`.

### Volumetric point lights

```toml
[volumetrics]                # required: an enabled table (section 9)
density = 0.35
step_count = 96              # raymarch steps per pixel (VolumetricFog.step_count)
ambient_intensity = 0.0      # VolumetricFog ambient term

[[light]]
kind = "point"
position = [0.0, 1.1, 0.0]
intensity = 60000.0
volumetric = true            # Bevy VolumetricLight on this point light
```

Bevy's fog raymarch loops over the clustered point lights carrying the
`VolumetricLight` flag at every step and multiplies each one's
in-scattered light by its distance attenuation and by its own shadow
cubemap (when the light has one), so occluders carve shafts out of the
fog in every direction around the light. The light needs no `shadows`
key (point lights are shadowed by default); a light the `[lighting]`
shadow budget left unshadowed still scatters, without shafts. Every
`count` instance of a `volumetric = true` row is volumetric. The cross
rules of section 9.2 apply to every kind: an enabled `[volumetrics]`
table needs at least one volumetric light, and a volumetric light needs
an enabled table.

What Bevy 0.20.1 does not provide, so the engine does not expose:

- **No per-light scattering intensity.** The fog term uses the light's
  own colour x intensity; the only scales are the volume-wide
  `light_intensity` / `light_tint` / `scattering`. A dimmer shaft means
  a dimmer light.
- **No anisotropy for point lights.** The Henyey-Greenstein phase
  (`scattering_asymmetry`) is applied only to directional lights;
  point-light in-scattering is isotropic. `scattering_asymmetry` in a
  scene with no volumetric directional light is therefore a hard error
  (it would change nothing).
- Absorption / scattering are the volume's `absorption` and
  `scattering` (section 9.3); colour is `color` (fog) and `light_tint`.

### Density noise

```toml
[volumetrics.density_noise]
seed = 9                     # SplitMix64 lattice hash seed (default 0)
resolution = 32              # texture edge, 8..=128 (resolution^3 texels)
frequency = 3                # octave-0 lattice cells across the box, 1..=resolution
octaves = 2                  # fBm octaves 1..=6, lacunarity fixed at 2
persistence = 0.5            # amplitude per octave, (0, 1] (not with octaves = 1)
contrast = 3.0               # n' = clamp((n - 0.5) * contrast + 0.5), > 0
amount = 1.0                 # texel = 1 - amount + amount * n', (0, 1]
scroll = [0.25, 0.0, 0.12]   # UVW units per second (1.0 = one box per second)
```

The table bakes a periodic fBm value-noise field into an R8 3D texture
(`FogVolume::density_texture`, linear filtering, `Repeat` addressing)
that multiplies `density` at every raymarch step; the texture spans the
fog box once (`frequency` sets the feature size). The top octave's
lattice (`frequency * 2^(octaves-1)`) must not exceed `resolution`.
With a non-zero `scroll`, `FogVolume::density_texture_offset` is set
each frame to `fract(scroll * frame / 24)` (computed in f64 from the
frame index, never accumulated), so the fog drifts like wind and any
frame — including a `--frame-range` shard — renders identically to the
full render's frame. Unknown keys are hard errors.

Example: `scenes/volumetric-point-slats.toml` — a volumetric point
light inside a closed box of slats (0.12 m bars, 0.18 m gaps on four
sides and the top) in noisy, scrolling fog: fans of shafts leave
through the gaps and the fog patches drift between frame 0 and 12.
Control: `scenes/volumetric-point-slats-off.toml` (no `[volumetrics]`,
the light not volumetric).

## Texture maps (`material.texture-maps`)

`[entity.material.maps.<slot>]` points one material slot at an
external image file. It is a subtable of `[entity.material]`, so it
sits next to the noise knobs of §10 and works on every entity form
that takes a material (shapes, kit parts, heightmaps; glTF models
and wire scenes reject the table as in §10.4/§10.5).

```toml
[[entity]]
name = "wall"
shape = "cube"
size = [2.0, 2.0, 0.2]
position = [0.0, 1.0, 0.0]
color = [255, 255, 255]       # multiplies the base_color map

[entity.material.maps.base_color]
path = "../assets/textures/test-tiles.png"   # relative to THIS scene file
uv_scale = [2.0, 2.0]         # repeats per axis, finite, non-zero
uv_offset = [0.0, 0.0]        # uv' = offset + rotate(rot) * (scale * uv)
uv_rotation = 0.0             # degrees, about UV (0, 0)
wrap = "repeat"               # repeat | clamp | mirror
filter = "linear"             # linear | nearest
strength = 1.0                # slot-specific, see the table
color_space = "srgb"          # srgb | linear (default per slot)

[entity.material.maps.height]
path = "../assets/textures/test-bumps.png"
uv_scale = [2.0, 2.0]         # every map on a material shares ONE placement
channel = "r"                 # scalar slots: r | g | b | a | luma
strength = 0.05               # relief depth, fraction of one texture repeat
```

### Slots

| Slot | GPU texture | Default colour space | `strength` (range, default) |
| --- | --- | --- | --- |
| `base_color` | `base_color_texture`, sRGB | srgb | 0..=1, 1 — lerp from white to the texel, in linear space (0 = the entity colour alone) |
| `normal` | `normal_map_texture`, linear | linear (srgb is a hard error) | 0..=4, 1 — scales tangent-space XY, renormalised. `flip_y = true` flips green (DirectX maps) |
| `height` | a bump normal map derived on the CPU (central differences, neighbours wrapped like the sampler) | linear | 0..=1, 0.05 — relief depth as a fraction of one texture repeat. White = high |
| `roughness` | G of `metallic_roughness_texture` | linear | 0..=1, 1 — texel remapped to `1 - s + s*v` |
| `metallic` | B of `metallic_roughness_texture` | linear | 0..=1, 1 — same remap |
| `emissive` | `emissive_texture`, sRGB; `emissive = white * strength` | srgb | 0..=100000, 1 — radiance multiplier (exposure weight 0, so 1 = the texel as displayed) |
| `occlusion` | `occlusion_texture` (R) | linear | 0..=1, 1 — same remap (Bevy applies it to indirect light only) |

`channel` (default `r`) picks the value of a scalar slot (height,
roughness, metallic, occlusion) — e.g. `g` / `b` of a packed ORM
texture; `luma` is Rec.709 luma of the decoded linear values; `a`
is read as linear coverage. Alpha of colour maps is ignored (the
engine renders opaque materials only).

### Rules (hard errors, never silent no-ops)

- **Paths** resolve relative to the scene file's directory — also
  for entities that come from an `[[include]]` fragment (the root
  scene's directory, not the fragment's). Inline scenes (MCP
  `scene_toml`, `parse_scene_text`) resolve against the process
  working directory. The file is read and decoded at PARSE time
  (`image` crate, format sniffed from content): a missing file, an
  undecodable file, a 0-pixel image or an edge over 4096 px fails
  `validate_scene` exactly like a render. No asset server is
  involved, so there is no asynchronous load: frame 0 already shows
  every map.
- **One UV placement per material.** Bevy's `StandardMaterial` has a
  single `uv_transform` for every texture it samples, so every map on
  a material must give the same `uv_scale` / `uv_offset` /
  `uv_rotation`; a mismatch names both slots. The placement also
  moves that material's §10 noise textures.
- **One source per slot.** `albedo_noise` + `maps.base_color`,
  `normal_strength` + `maps.normal` or `maps.height`,
  `roughness_map` / `metalness_map` (noise) + `maps.roughness` /
  `maps.metallic`, and `maps.height` + `maps.normal` (the height's
  only effect would be the normal it derives) are contradictions.
  Different slots coexist (noise albedo + a file height map is fine).
- **Packed roughness/metallic.** Both live in one GPU texture, so when
  both are given they must have the same image size, wrap and filter.
- **Knob/slot mismatches:** `channel` on a non-scalar slot, `flip_y`
  off the normal slot, an empty `[entity.material.maps]` table, a map
  without `path`, an unknown key / slot / enum value.
- **Scalars:** the §10.4 rule carries over — when a roughness or
  metallic map is present and the scalar is unset, the scalar is 1.0
  so the map is not halved / zeroed; a set scalar multiplies the map.

### Styles

| Style | What it takes |
| --- | --- |
| `pbr` | every slot, every knob |
| `toon` / `flat` | `base_color` only, at the raw mesh UV ("sample then quantize", like §10's albedo noise). Any other slot, or a non-identity `uv_*`, is a hard error — the custom shaders have no normal / roughness / metallic / emissive / occlusion model and no UV transform |
| `wire` | hard error (§10.4) |

### Determinism

Decoding is a pure function of the file bytes; every conversion
(sRGB <-> linear, strength remaps, normal renormalisation, the bump
derivation) is integer or `libm` float math. No mipmaps are generated
(Bevy does not build them for code-made images), so minification is a
single-level filter — deterministic, but a large texture minified
heavily can alias. Textures are built once per `[[entity]]` and shared
by its instances / kit parts.

### Proof

`scenes/texture-maps.toml` (cube: base_color tiles, nearest, 2x
repeats; sphere: height-derived bumps + roughness stripes; ground:
base_color at strength 0.5, 4x repeats) against
`scenes/texture-maps-off.toml` (same scene, no maps): different
hashes, and two renders of each are byte-identical. The test images
are tiny procedural patterns in `assets/textures/`, regenerated by
`scripts/gen-test-textures.py`. The bump orientation WAS checked
against a known light: a lit plane of round height domes shows each
dome bright on the side facing the light, on both the U and the V
axis.

### Known limits

- Texture files are not hashed into `manifest.json` (it binds the
  scene file and its includes only): editing an image changes pixels
  without changing the manifest's scene hash.
- No per-map UV placement (one per material, see above), no mipmaps,
  no texture arrays, no alpha cut-out / blend from a map's alpha.

## Procedural patterns (`material.pattern`)

`[entity.material.pattern]` describes one 2D cell pattern over ONE
texture repeat (UV [0, 1]^2). It is baked on the CPU at parse time
into four images, and material slots read them with
`pattern = "<output>"` in place of `path` — the same slots, knobs and
rules as the texture maps above, so a pattern is just another image
source. No named materials: every geometric and variation parameter
is a knob, and the kinds name the cell geometry, not a look.

```toml
[entity.material.pattern]
kind = "offset_rows"     # grid | offset_rows | checker | stripes | hex | voronoi | polar
seed = 3                 # per-cell random values
resolution = 512         # texels per edge, 16..=2048 (2x2 supersampled)
cells = [4, 8]           # cells per axis per texture repeat (integers -> tiles)
row_offset = 0.5         # offset_rows: row r shifted r * row_offset cells
jitter = 0.0             # offset_rows: random row shift; voronoi: site jitter
gap_width = 0.08         # gap band, fraction of a cell (not on checker)
gap_depth = 1.0          # gap floor = 1 - gap_depth
gap_color = [180, 175, 165]
cell_color = [255, 255, 255]   # multiplies the entity colour on base_color
bevel = 0.06             # smoothstep ramp gap -> top, fraction of a cell
roundness = 0.0          # grid / offset_rows: corner radius (fraction of half a cell)
color_variation = 0.35   # per-cell brightness: colour * (1 - v * r)
height_variation = 0.3   # per-cell top: 1 - v * r
roughness = 0.55         # cell roughness
roughness_variation = 0.2
gap_roughness = 0.95
rotation = 0.0           # degrees, inside the bake (tiles only at 90-degree steps)
# twist = 0.0            # polar only: turns across the radius, -4..=4, default 0

[entity.material.maps.base_color]
pattern = "color"
uv_scale = [2.0, 2.0]

[entity.material.maps.height]
pattern = "height"       # -> derived bump normal (and parallax / displacement)
strength = 0.02
uv_scale = [2.0, 2.0]

[entity.material.maps.roughness]
pattern = "roughness"
uv_scale = [2.0, 2.0]
```

### Outputs

| Output | Content | Encoding |
| --- | --- | --- |
| `color` | `cell_color` * per-cell brightness, or `gap_color` in the gap | sRGB |
| `height` | cell top (1 - variation), smoothstep bevel ramp, gap floor `1 - gap_depth` | linear [0, 1], white = high |
| `roughness` | per-cell roughness (with variation) or `gap_roughness` | linear |
| `mask` | 1 inside a cell, 0 in the gap (antialiased) | linear |

Any output can feed any slot except `normal` (patterns have no vector
output; feed `height` to the height slot, which derives the normal —
exactly like a height image). `color_space` is a hard error with a
pattern source (the encoding is fixed per output). `channel`
defaults to `r`, which is correct for every output.

### Kinds

- `grid` — rectangular cells; `roundness` rounds their corners.
- `offset_rows` — rectangular cells, row `r` shifted by
  `r * row_offset` cells (+ `jitter` * a per-row random shift).
- `checker` — alternating cells; odd cells take the gap colour,
  height and roughness. `gap_width` / `bevel` are hard errors.
- `stripes` — bands along U; `cells = [n, 1]` (cells[1] != 1 is a hard
  error — rotate for other directions).
- `hex` — Voronoi cells of a half-offset lattice (odd rows shifted half
  a cell); regular-looking hexagons when a cell's on-surface aspect is
  about 1 : 0.87. Tiles seamlessly when `cells[1]` is even.
- `voronoi` — Voronoi cells of a jittered lattice (`jitter` 0..=1,
  default 1); the gap is the exact distance to the Voronoi edge.
- `polar` (WP-I5) — cells in angle x radius about the texture centre:
  `cells[0]` spokes around, `cells[1]` rings from the centre out to the
  inscribed circle (r = 1); everything outside the circle is gap. The
  innermost ring has no inner edge (its cells meet at the centre; one
  spoke gives full discs). `twist` adds `twist * r` turns to the angle,
  so the spokes become spirals (0 = straight; -4..=4, negative turns
  the other way). `gap_width`, `bevel` and `roundness` work as on grid
  (the gap band is measured in the cell's angle/radius units, so it
  narrows toward the centre). The corners outside the circle make the
  texture not tile edge to edge by design: put it on one face with
  `uv_scale = [1, 1]` (a rosette, a wheel, a dial). Proof:
  `scenes/pattern-polar.toml` (12 spokes x 3 rings with a bevel on the left,
  16 x 2 with `twist = 0.3` driving an emissive mask on the right, rendered twice
  identical); negative `scenes/pattern-polar-twist-neg.toml` (twist on
  a grid).

Kind-specific knobs on another kind (`row_offset` off offset_rows,
`roundness` off grid/offset_rows/polar, `jitter` off voronoi/offset_rows,
`twist` off polar)
are hard errors, as is a pattern table no map reads, or a map reading
a pattern the material does not have.

### Determinism

Every per-cell random value is an integer hash of (seed, wrapped cell
index, stream); geometry is f32 arithmetic plus `libm`. Cell indices
wrap modulo `cells`, so the bake tiles across repeats (rotation other
than multiples of 90 degrees excepted). The bake runs at parse time
(about one second per 512^2 pattern in a debug build), so
`validate_scene` bakes too.

### Styles

The outputs are ordinary maps: pbr takes every slot; toon/flat take
the `base_color` slot only (any output, raw mesh UV), as for files.

### Proof

`scenes/pattern-cells.toml` (ground: offset_rows with bevel and
variation -> base_color + height + roughness; back wall: rounded grid;
cube: voronoi; metallic sphere: hex with rough gaps) against
`scenes/pattern-cells-off.toml` (no material tables): different
hashes; two renders of each are byte-identical.

## Height-driven relief (`material.relief`)

Two consumers of a material's height slot
(`[entity.material.maps.height]`, from a file or a pattern's
`height` output). Both are hard errors without a height map.

```toml
[entity.material.maps.height]
pattern = "height"         # or path = "..."
strength = 0.03            # bump depth AND parallax depth scale

[entity.material.parallax]   # Bevy parallax mapping, pbr only
method = "relief"            # occlusion (default) | relief
layers = 32                  # max_parallax_layer_count, 1..=256, default 16
relief_steps = 6             # relief only, 1..=64, default 5

[entity.material.displacement] # real geometry, every style
subdivisions = 7             # 0..=8 midpoint levels (x4 triangles each), default 4
scale = 0.12                 # metres at height 1 above midlevel (non-zero, may be negative)
midlevel = 0.0               # height that stays on the surface, default 0.5
```

### Parallax

Bevy 0.20's own `StandardMaterial` parallax mapping (verified in the
vendored `bevy_pbr-0.20.1` source: `depth_map`,
`parallax_depth_scale`, `parallax_mapping_method`
(`Occlusion` | `Relief { max_steps }`), `max_parallax_layer_count`).
The engine builds `depth_map` as `1 - height` (Bevy reads white as
the deepest point) with the height map's sampler, and uses the
height map's `strength` as `parallax_depth_scale` — both mean "relief
depth relative to one texture repeat", so one knob sets the bump
normal and the parallax depth together. Parallax needs tangents; the
height slot already generates them (it derives the bump normal).

Shading only: the silhouette, the depth buffer, shadows and SSAO see
the flat surface, and it looks wrong on strongly curved surfaces
(Bevy's documented caveat). PBR only: toon/flat have no depth-map path
(hard error there; displacement is the cross-style alternative).

### Displacement

At spawn, the entity's mesh is subdivided `subdivisions` times (each
triangle split into four at its edge midpoints — positions, normals
and UVs averaged, midpoints shared only where two triangles share
an edge; across faces, each face creates its own midpoint at the
same position), then vertices
are grouped by coincident position (a cube corner's three copies, an
edge midpoint's two): each group displaces together, by one averaged
normal and one averaged height, so hard edges stay closed instead of
splitting. A lone vertex moves along its own normal by
`scale * (height(uv) - midlevel)` metres, where `height(uv)` is the
height map sampled on the CPU at the vertex UV after the material's
UV placement, bilinear (or nearest, per the map's `filter`) with the
map's `wrap`. Normals are then recomputed (Bevy's angle-weighted
smooth normals), and tangents generated as for any normal-mapped
mesh. The triangle budget (1,048,576) is checked at parse time.

- **Shape entities only** (`shape = ...`): kits, heightmaps,
  particles and glTF models build their meshes elsewhere — hard error.
- **Every style:** displacement is geometry, so toon/flat accept the
  height slot when a displacement table reads it (they still ignore
  its bump normal — no normal model there).
- **Seams:** vertices that share a position (a cube corner's three
  copies, an edge midpoint's two) displace together, by one averaged
  normal and one averaged height per group, so hard edges stay closed
  instead of splitting. The sphere is an icosphere with no split
  vertices; planes and discs have none either.
- The bump normal derived from the height map still applies on top of
  the displaced geometry; set the height map's `strength = 0` to let
  the geometry carry the relief alone (as the example does).

### Proof

`scenes/relief-height.toml` (floor: offset_rows pattern + relief
parallax; standing panel: rounded-grid pattern + displacement at 7
levels; sphere: test-bumps image + displacement) against
`scenes/relief-height-off.toml` (same maps, no relief tables):
different hashes, two renders of each byte-identical. Looked at: the
panel's raised cells read on its silhouette and in its shadow; the
floor's mortar sinks under the bricks. A displaced cube
(`scenes/relief-cube.toml`, 6 subdivisions) keeps its edges closed:
coincident corners displace together and read as solid raised cells,
not split gaps; `scenes/relief-cube-off.toml` is the control.

## Spot lights and light cookies (`light.cookie`)

### Spot lights

`kind = "spot"` is Bevy's `SpotLight`: a cone from `position` along
`direction` (the way the light points, normalised at parse).
`intensity` uses the point light's units; spot lights always cast
shadows, like point lights. pbr, and toon / flat through the light
loop ("Style parity" at the end of this file); legal in wire, whose
unlit faces no light reaches.

```toml
[[light]]
kind = "spot"
position = [0.0, 5.0, 0.5]     # REQUIRED
direction = [0.0, -1.0, -0.1]  # REQUIRED: cone axis
intensity = 250000.0           # REQUIRED; point-light units
range = 20.0                   # point / spot, metres, default 20 (Bevy default)
inner_angle = 20.0             # degrees, [0, outer_angle], default 0
outer_angle = 28.0             # degrees, (0, 90), default 45
```

Full intensity inside `inner_angle`, smooth falloff to zero at
`outer_angle` (Bevy's spot attenuation). `range` is also accepted on a
point light (absent = Bevy's default 20, so existing scenes are
unchanged); `range` on a directional light, `inner_angle` /
`outer_angle` on any non-spot light, and `shadows` / the CSM keys
on a spot are hard errors; `volumetric = true` is allowed (see "Volumetric spot lights" at the end of this file). The spot's transform is the
minimal rotation from -Z onto `direction`. The environment preset sun
only ever moves a first *point* light; a first spot keeps its
authored position. The `key_light` scalar track animates spot
`intensity` like point intensity.

### Light cookies

`[light.cookie]` gives any light kind a projected greyscale mask that
multiplies the light's contribution. pbr, toon and flat (toon / flat:
"Style parity"); legal and inert on wire's unlit faces.

```toml
[light.cookie]
# source: exactly one of
path = "../assets/textures/test-stripes.png"  # relative to the scene file
# [light.cookie.pattern] ...                  # any procedural pattern
output = "mask"       # pattern source: mask (default) | height | roughness | color (luma)
channel = "luma"      # file source: r | g | b | a | luma (default)
color_space = "linear"  # file source: linear (default) | srgb
# placement and tone
scale = [1.0, 1.0]    # repeats across the projection, non-zero
offset = [0.0, 0.0]   # in mask units
rotation = 0.0        # degrees about the projection centre
wrap = "repeat"       # repeat (default) | clamp | mirror
contrast = 1.0        # 0..=16 about 0.5
invert = false        # 1 - v after contrast
strength = 1.0        # 0..=1: lerp from an open light (0) to the full mask (1)
resolution = 512      # baked texels per edge, 16..=2048; occludes = true also cuts the shaft (needs volumetric = true, see below)
# directional only
size = [8.0, 8.0]     # metres covered by one mask tile, > 0
tiled = true          # false = a single tile, dark outside it
center = [0.0, 0.0, 0.0]  # world point the tile is anchored on
```

**How it works.** The engine bakes the mask on the CPU into one
texture (bilinear source sampling; placement
`m = offset + rotate(rotation) * (scale * (uv - 0.5)) + 0.5`, then
contrast, invert, strength) and hands it to Bevy 0.20's own light
textures (`pbr_light_textures` Cargo feature, now enabled:
`SpotLightTexture`, `DirectionalLightTexture`, `PointLightTexture`).
Bevy's PBR lighting loop multiplies each light's contribution by the
texture's R channel (verified in `bevy_pbr-0.20.1`
`render/pbr_lighting.wesl`). Projection per kind:

- **spot** — perspective from the light; the texture spans the square
  bounding the outer cone (corners fall outside the cone). Mask +U is
  the light's local +X, +V its local -Y.
- **directional** — orthographic along the light. The engine scales the
  light's transform by `size / 2` and moves it to `center` (only when a
  cookie is set; Bevy reads only the rotation for lighting and shadow
  cascades). Bevy's mapping mirrors U (`u = -x / 2 + 0.5` in light
  space).
- **point** — a cubemap: the same mask is baked onto all six faces
  (`SequenceHorizontal`, +x -x +y -y -z +z), so it repeats around the
  light with visible seams at cube edges. Per-face masks are not
  exposed.

**Limits (honest).** Bevy reads only the R channel, so cookies are
greyscale, not coloured gels. The cookie texture has no mipmaps (a
fine mask aliases at a distance). Bevy's light textures sit on the
clustered-decal path: the shader branch exists only where binding
arrays are usable (true on the lavapipe Vulkan this was built on; a
backend without them renders the light uncookied rather than failing —
WebGL2 is such a backend). Without `occludes = true`, volumetric shafts
and shadows do not see the cookie: it masks direct lighting only. Cookie image files are not
hashed into `manifest.json`.

### Proof

`scenes/light-cookie.toml` (spot with a rotated grid pattern cookie
over the floor, a cube and a sphere; directional fill with the
test-stripes image cookie, tiled every 3 m at half strength) against
`scenes/light-cookie-off.toml` (same lights, no cookies): different
hashes, two renders of each byte-identical. Looked at: the grille of
light falls across the floor and over the cube top and sphere; the
stripes read as soft bands. Also looked at, as scratch scenes: an
untiled directional hex cookie (one 4 m tile, dark outside) and a
point-light stripes cookie (stripes fan out across the floor below
the light). Every
pre-existing scene checked renders byte-identically with the feature
enabled.

## Volumetric spot lights (`light.volumetric` on kind = "spot")

`volumetric = true` on a `kind = "spot"` light adds Bevy's
`VolumetricLight` to it, so the fog raymarch scatters the light
inside the `[volumetrics]` box and the light's own shadow map carves
a cone (Bevy 0.20.1 `volumetric_fog.wesl` spot attenuation and
`fetch_spot_shadow_without_normal`). A spot needs an enabled
`[volumetrics]` table (hard error otherwise, same as point and
directional) and no `shadows` key: spot lights always cast shadows
in this engine. `scattering_asymmetry` still requires a volumetric
directional light — spot scattering is isotropic, like point
scattering. Every style accepts a volumetric spot (see "Style parity").

### Example

`scenes/volumetric-spot.toml`: a spot 5.5 m above the floor points
straight down through a slatted grille at y = 2.5 into the fog box
(y 0..6, so the whole cone including the light is inside it). The
cone is cut into striped shafts below the grille, and a cube inside
the cone leaves a dark gap in the shafts and on the floor ellipse.
`scenes/volumetric-spot-off.toml` is the control (table deleted,
flag removed).

### Proof

Frame 0 hashes (raw-pixel SHA-256, `director render --hash`):
`volumetric-spot` 71a2e2bbc95b451b99149fc4207f402bd2abe781a5b2ebcce59a2621a730ff1c (rendered twice, identical);
`volumetric-spot-off` 2b311c391f44ebe27cd0abfb9a104362315799c736accca3cd0d2df039e00ab0 (rendered twice, identical).
Same-intensity on/off differential (§6 step 4): `director diff`
reports 16.98% differing pixels, all inside the cone.

## Cookie occlusion (`[light.cookie] occludes = true`)

`occludes = true` on a `[light.cookie]` also builds the mask as
shadow-only geometry, so the volumetric shaft is cut by the pattern
instead of staying one solid block. The knob is a plain bool, default
false; it needs `volumetric = true` on the same light (hard error
otherwise — without fog there is no shaft to cut, and the cookie
already patterns direct light). Any style, like every cookie.

### How it works

For each occluding light the engine spawns one or more quads that
only the light's shadow map sees: the quad carries the mask as an
alpha texture (`AlphaMode::Mask`, cutoff 0.5), so the shadow pass
discards the open texels and writes depth for the blocked ones, and
the fog raymarch — which already reads the shadow map — scatters
only where the mask is open. The quads are invisible to the camera:
each occluding light gets its own render layer (the light on layers
{0, 1+k}, its quads on layer 1+k, the camera on layer 0), so a mask
never shadows another light. Placement: a spot light gets one quad
spanning the cone cross-section at distance `d` from the light
(`d = clamp(0.1 * range, 0.25, 1.0)`); a point light gets six quads,
a cube shell at the same distance; a directional light gets one
tile-sized quad on the light axis through the cookie `center`, at
the fog-box boundary depth. The mask is thresholded at 0.5 — binary
patterns only, no grey gradients — and `strength` below 1 pulls the mask toward open, so a binary mask needs strength above 0.5 to cut at all. The same shadow map also
feeds the surfaces, so `occludes = true` thresholds the surface
cookie too (a grey mask's floor pattern hardens to the thresholded mask; a binary mask's floor pattern is unchanged — the threshold is the identity on {0,1}). A directional
light needs `tiled = false` and a tile that covers the fog box as
seen along the light (hard errors otherwise, naming the required
size).

### Example

`scenes/light-cookie-occlusion.toml`: a spot straight down through
a rotated grid cookie and a slanted directional through a grid
cookie, both `occludes = true`, into the same fog box. The cone is
cut into a grille of shafts and the directional shaft is striped;
the floor shows the same patterns in both (a binary mask is unchanged by the 0.5 threshold). `scenes/light-cookie-occlusion-off.toml`
is the control (same lights and cookies, `occludes` removed).

### Proof

Frame 0 hashes (raw-pixel SHA-256, `director render --hash`):
`light-cookie-occlusion` cf4700a4cdca7d692647e0a46579eae73cfe37cbd96484d2d3d9c517998a70e8 (rendered twice, identical);
`light-cookie-occlusion-off` 3d23346f4699d6504461fa36c548e27111ca2083fd989a15578c3d11c9ac88f3 (rendered twice, identical).
Same-intensity on/off differential (§6 step 4): `director diff`
reports 90.56% differing pixels, in the shafts (the floor pattern is identical on/off for a binary mask).

## Displacement seals split-vertex edges (`material.displacement-sealed-edges`)

`displace_mesh` groups an entity's vertices by coincident position
after subdivision and before displacement: each group displaces
together, by one averaged normal and one averaged height, so a cube's
edges stay closed instead of splitting open. A lone vertex displaces
along its own normal, exactly as before, so meshes with no split
vertices (plane, disc, the icosphere sphere) render bit-identical to
before the fix. The averaged normal is the normalized sum of the
members' normals (a zero sum falls back to the first member's
normal); the averaged height is the arithmetic mean of the members'
sampled heights. Corners move along the body diagonal, so edges
round slightly — the corner point leaves the original corner — but
they never gap.

### How it works

After the subdivision loop, the mesh's positions are grouped by a
sorted sweep (see `src/relief.rs`, `group_coincident`): vertex
indices are sorted by position, then swept in that order, each vertex
joining the earliest open group whose anchor (its first member) is
within `tol` in every component, where `tol` is 1e-6 times the mesh's
AABB diagonal. A group closes once the sweep's x has passed its
anchor's x by more than `tol`. No hash map is involved, so the
grouping is deterministic by construction. Per group the code
averages the members' normals (summed in member order, normalized;
the 1e-6 zero-sum fallback takes the first member's normal) and
their sampled heights (arithmetic mean, each sampled at its own UV),
then adds the same displacement vector to every member — so members
that started bit-identical stay bit-identical, and members that
started within `tol` stay within `tol`.

### Example

`scenes/relief-cube.toml`: a cube of raised grid cells (4x4 grid
pattern, 6 subdivisions, scale 0.15, midlevel 0.5) on a ground plane,
camera close enough to read the edges. Before the fix the same scene
opened the corners by 0.106 m (measured 0.106066 m, mesh level);
after the fix the corners read as solid raised cells.
`scenes/relief-cube-off.toml` is the control (same cube, no
displacement table).

### Proof

Frame 0 hashes (raw-pixel SHA-256, `director render --hash`):
`relief-cube` 6e2deb571f8615832ef5f4174c30b200c0bb9bb330d0336c776e0e5578904ff0 (rendered twice, identical);
`relief-cube-off` 8035b59c3f9be7af9ab218ea14f04226a85b60f37dc4c0d9d9061ab202e061a9 (rendered twice, identical).
Same-intensity on/off differential (§6 step 4): `director diff`
reports 31.01% differing pixels, in the raised cells.

## Colliding with scene entities (`particles.collide-with`)

Registry entry `particles.collide-with`. A simulated emitter's
particles collide with more than the ground plane and hand-written
shapes: `collide_with = ["block", "ball"]` on `[entity.emitter]`
converts each named static scene entity's shape into a `SimCollider`
at parse time, so sizes never have to be copied by hand. Cube
entities become boxes (half extents = size x scale / 2, rotation =
the entity's Euler rotation) and sphere entities become spheres
(radius = size[0] x scale[0], uniform scale only). An explicit
`[entity.collider]` on the target wins over its visual shape
(cuboid -> box, ball -> sphere); capsule, cylinder and sensor
colliders are hard errors. Disc and plane targets have no volume
and are hard errors unless they carry an `[entity.collider]` — the
same rule physics already enforces. Hand-written box colliders take
a `rotation = [x, y, z]` (Euler degrees, XYZ order); omitted is the
old axis-aligned box.

```toml
[[entity]]
name = "block"
position = [0.0, 2.0, 0.0]
rotation = [15.0, 30.0, 0.0]
size = [3.0, 1.5, 2.0]
scale = [1.0, 2.0, 1.0]
shape = "cube"
[[entity]]
name = "rain"
kind = "particles"
position = [0.0, 5.0, 0.0]
size = [0.1]
color = [200, 220, 255]
seed = 11
[entity.emitter]
shape = "point"
direction = [0.0, -1.0, 0.0]
spread = 15.0
speed = [1.5, 2.5]
rate = 40
lifetime = [2.0, 3.0]
max_particles = 200
gravity = [0.0, -9.81, 0.0]
drag = 0.0
bounce = 0.5
friction = 0.1
collide_ground = true
collide_with = ["block"]
```

**Static only.** A target is a hard error if a `Translation` or
`RotationEuler` track targets it (base name or any expanded
instance), if it has a `Dynamic` or `Kinematic` rigid body, if it
is an emitter entity (or one of its particle meshes), a
character-kit entity, a glTF model, or a heightmap (step 3,
not implemented). A `Static` rigid body is allowed: it never moves,
so the shape read at parse time stays true for the whole render.
`count > 1` resolves every expanded instance, and kit parts resolve
like any static shape (`tree#0_trunk` is one collider); naming one
instance (`row#1`) resolves exactly that instance. Overlapping names
deduplicate (first occurrence wins).

**Order.** Colliders resolve in a fixed order: the `collide_ground`
plane first, then hand-written `[[entity.emitter.collider]]` entries
in file order, then `collide_with`-derived colliders in list order
(instances in spawn order). `integrate` resolves multi-collider
penetration in that order, so the order is part of the result. The
emitter's own transform does not apply to targets: they are
converted in world space from their own position, scale and
rotation. `describe_scene` reports the `collide_with` names and the
resolved `colliders` (box rotation back as Euler degrees).

**Proof.** `scenes/particles-collide-entities.toml` vs
`particles-collide-entities-off.toml` at frame 46: 3524
differing pixels (render-twice, identical hashes on re-render).

## File-backed images on the web build (loop 14)

The web build has no filesystem, so anything that reads a file at
parse time fails fast with a pinned error instead of failing
obscurely:

- A file-backed texture map (`[entity.material.maps.<slot>] path`)
  or light cookie (`[light.cookie] path`) fails in `decode_file`
  with the composed error the caller wraps it in — e.g. for a map:
  `web scene: entity "cube" [entity.material.maps path
  "../assets/textures/test-tiles.png": cannot read image
  ../assets/textures/test-tiles.png: the web build has no filesystem
  — file images cannot be read in a browser; use a pattern source
  instead, or render this scene natively (map paths resolve relative
  to the scene file's directory)`. (The trailing parenthetical is
  the pre-existing native resolution hint: on web there is no
  scene-file directory and the path is used verbatim; it describes
  where the path *would* resolve for the native render the message
  offers as a remedy.) Pattern sources bake in memory and work on
  web; they are the file-free way to put an image on a surface or in
  a cookie.
- `[[include]]` is not supported on the web build: `{source}:
  [[include]] is not supported on the web build (no filesystem in a
  browser); inline the fragment into the scene text, or render this
  scene natively`.
- A `.glb` model (`model = "..."`) cannot be checked on the web
  build: `{source}: model {path:?} cannot be checked on the web
  build (no filesystem in a browser); .glb models are not supported
  in the browser preview yet — remove the model, or render this
  scene natively`. The web demo stays procedural-only.
- An `[audio.clip]` file (`[[audio.clip]] file`) cannot be checked
  on the web build: `{source}: [audio.clip] {name:?}: file {file:?}
  cannot be checked on the web build (no filesystem in a browser);
  audio is not supported in the browser preview — remove the
  [audio] table, or render this scene natively`. Audio is already
  preview-disabled on web (`AudioPlugin` is not in the web App).

Two WebGL2 behaviours are degradations, not errors. Cookies need
binding arrays: the wgpu GL backend does not expose them, so on
WebGL2 Bevy does not define `LIGHT_TEXTURES` and a cookie light
renders unpatterned (its `occludes = true` shadow-mask geometry
still cuts the shaft, because that is plain geometry through the
shadow map). This is the mechanism plus the live-browser check, not
a certainty about every WebGL2 implementation: if a browser's
WebGL2 path exposes binding arrays, cookies would work there and
this paragraph must be corrected. GPU clustering needs compute
shaders, which WebGL2 lacks, so the CPU clustering path applies
with its 204-light uniform-buffer cap
(`MAX_UNIFORM_BUFFER_CLUSTERABLE_OBJECTS`): only the first 204
point/spot lights are uploaded and the rest do not light the scene.
The web runner warns in the browser console when a pbr scene exceeds
the cap (`web preview: this scene has {n} point/spot lights; on
WebGL2 only the first 204 are uploaded ...`). Directional lights,
decals, and light probes do not consume the 204 slots. On WebGPU
there is no cap. For manual checks the shipped page exposes
`director_start` on `window` (serve the repo root; see
`docs/agent-guide.md`). None of this changes the native render: the
gates are `cfg(target_arch = "wasm32")`, and native scenes render
byte-identically.

## Coloured cookies and cookies in fog (light.cookie-color, light.cookie-fog)

A `[light.cookie]` can now be baked in RGB: `color = true` bakes
independent R, G and B lanes instead of one greyscale channel, and
the fog and surface shaders sample the cookie's `.rgb`, so a colour
cookie projects in colour on surfaces and, on a volumetric light,
colours its shaft. The knob defaults to `false`; with it off the bake
is byte-identical to the greyscale bake and every existing scene
renders unchanged, except the two scenes named below.

Hard errors (all reported with the `[light.cookie]` context prefix):

- `channel` alongside `color = true` is a hard error: a channel
  selects one channel, which contradicts an RGB bake. `channel`
  stays valid when `color` is absent or false.
- A pattern source with `color = true` requires
  `output = "color"`: the `mask`, `height` and `roughness` outputs
  are scalar by construction (only `color` carries RGB).
- `output` on a file source stays a hard error, as before.
- `color = true` is valid on all three light kinds (point, spot,
  directional). On toon, flat and wire styles it is a hard error,
  as cookies already are there (PBR only).

RGB bake shape: the scalar bake path is untouched. A separate
`value_at_rgb` / `sample_rgb` pair returns `[f32; 3]` (no A lane;
`channel = "a"` stays on the scalar path). Contrast, invert and
strength apply per channel in the same order as the scalar path, and
quantisation applies per lane with the same step. The face buffer is
`Vec<[u16; 3]>`. A file source reads the image's RGB lanes with
`color_space` applied per channel; a pattern source reads the
pattern `color` image's lanes directly, decoded from sRGB per
channel. `describe_scene` reports the `color` flag.

Occlusion with a colour cookie: when `occludes = true` is combined
with `color = true`, the occlusion image is derived from the
cookie's luma (Rec.709 weights 0.2126 / 0.7152 / 0.0722, computed in
the u16 domain and rounded to u8 with the same rounding `image()`
uses). The occlusion geometry cannot colour a shaft; it only blocks
light — so the surface gets the RGB cookie and the shaft gets the
luma cut, the same double modulation real geometry gives. For a
greyscale cookie the luma formula returns the mask value exactly,
so occlusion output is byte-identical with `color` off. The 0.5
shadow-pass threshold is unchanged.

The fork: the fog pass samples cookies through a vendored copy of
Bevy's `bevy_pbr` 0.20.1 (`vendor/bevy_pbr`, path-patched in the
repo `Cargo.toml`; see `vendor/bevy_pbr/FORK.md` for the complete
diff and the upgrade procedure). The tree is kept as the registry
crate plus one patch file, `vendor/bevy_pbr-fork/bevy_pbr.patch`;
`scripts/refresh-bevy-pbr-fork.sh` re-creates it on a new Bevy
version (`rebuild <version>`, failing with the rejected hunks when
the patch does not apply) and checks it for drift (`check`, and
`check --offline`, which `cargo test` runs). WP-A4 (2026-11-22)
found no way to drop the fork: no Bevy release or `main` samples
light textures in fog or `.rgb` cookies yet, and the fog pass cannot
be given the decal bind group from outside the crate (FORK.md
section 4). The fog shader gains the
fork-local `FOG_LIGHT_TEXTURES` def, emitted exactly when clustered
decals are usable on the device and the `pbr_light_textures`
feature is on — the same condition the mesh pipeline uses for
`LIGHT_TEXTURES`. The shader binds Bevy's clustered-decal data at
group 2 (its own `fog_clustered_*` names) and samples the cookie
per raymarch step: directional and spot from the decal's local
transform, point through `cubemap_uv`. The surface shaders change
only in that `pbr_lighting.wesl` samples `.rgb` instead of `.r`
in the three light functions; with `color` off the texture is
R = G = B, so that sample is numerically identical to the old one.

Off-case identity: the scalar bake is the same code, the occlusion
formula is exact on greyscale, and `.rgb` of an R = G = B texture
equals the old `.r` sample — so the only scenes whose renders
change are the two that combine a cookie with a volumetric light:
`light-cookie-occlusion` and `light-cookie-occlusion-off`. Their
hashes move by design, and the change is confined to the
fog-affected pixels (the density-0 footprint mask). Every other
scene, including `light-cookie` and `light-cookie-off`, renders
bit-identically.

WebGL2 behaviour: binding arrays are unusable there, so the def is
off and cookies render unpatterned in fog, exactly as surfaces do
today — inert, not an error. Route A has no per-scene TOML knob:
once the fork lands, any cookie on a volumetric light patterns its
shaft.

Proof scenes: `light-cookie-fog` (+ `-off`), `light-cookie-color`
(+ `-off`), `light-cookie-color-fog` (+ `-off`) and
`light-cookie-point` (+ `-off`), all frame 0. The point scene is the
only coverage for the fog point branch and the point-light `.rgb`
change.

## Scene schema (`scene.schema`, `mcp.get_scene_schema`)

`director schema` prints a JSON Schema (draft 2020-12) of the scene
file; `director schema --table <name>` prints one top-level table
(`entity`, `light`, `post`, `motion-blur`, ...) with the `$defs` it
uses, and MCP `get_scene_schema {table?}` returns the same bytes. The
schema is derived from the serde structs that parse a scene, so keys,
nesting, types and required keys follow the loader. Every table
rejects unknown keys and carries `additionalProperties: false`, the
top level, `[[entity]]`, `[[track]]` (and its keyframes), `[[cut]]`,
`[outline]` and `[post]` included.
String fields checked against a fixed list carry that list as `enum`,
read from the validator's own constant. Value ranges and cross-field
rules are not in the schema: `validate_scene` enforces them and
`describe_mechanism` documents them. An `[[include]]` fragment file
validates against `$defs/FragmentDto` (named under
`x-director.fragment`). `scripts/check-scene-schema.py` validates
every shipped scene against the schema and checks that misspelled
keys and values fail both the schema and the engine.

## Generic parameter animation (`param.*`, `timeline.easings`, `timeline.interpolation`)

`[[track]] kind = "param"` animates a knob by its address. The address
is a dot path in the style of Godot's `NodePath:property`:

- `entity.<name>.<prop>`
- `entity.<name>.material.<key>`
- `light.<name>.<prop>`, or `light.<name>#<i>.<prop>` for one instance
  of a `count` row
- `camera.fov`
- `<table>.<key>` for `post`, `dof`, `ao`, `motion-blur`, `environment`
  and `volumetrics`

Lights become addressable through the new optional `[[light]] name`.
The name must be non-empty, contain no `#`, and be unique. It has no
effect on the picture: a scene that only adds names renders
byte-identically.

One table in `src/scene_file/params.rs` lists every animatable
address with its value type (`PARAM_ROWS`). It also lists every knob
that is not animatable, with the reason (`FROZEN_ROWS`). The reasons
fall into these groups:

- **Baked at spawn or parse:** textures, meshes, sky, instance
  expansion.
- **Pipeline or shader variants:** tonemapping, AA, AO quality, DoF
  mode, parallax.
- **Owned by another track kind:** position and rotation belong to
  `translation` / `rotation_euler`; the camera pose belongs to the
  camera tracks.
- **Stepped simulations:** emitters, whose state at frame N depends on
  every earlier frame.

That table drives the loader's error messages, `director schema
--animatable` and `x-director.animatable` in the full schema, so the
documentation cannot drift from the code.

**Validation.** All of it happens at load time.

- Every keyframe value and the sampled value at every rendered frame
  pass through the same validator function that the static knob uses
  (`post_finite_unit`, `dof_finite_pos`, `material_roughness_check`,
  `light_range_check`, ...). These were factored out of the static
  resolvers, with their messages unchanged. An overshooting easing or
  spline therefore cannot carry an out-of-range value into a frame.
- Cross-field rules are checked per frame:
  - a spot's `inner_angle <= outer_angle`;
  - `bloom_threshold` stays on one side of 0. Threshold > 0 is a
    separate Bevy prefilter pipeline, so crossing 0 mid-shot would
    compile a new pipeline.
- Hard errors:
  - an unknown or frozen address;
  - two tracks on one knob, including a row-wide light track plus an
    instance track on that row;
  - a conflict with a legacy track: a `scalar` `key_light` track with
    `light.*.intensity`, or a `scalar` `camera` track with
    `camera.fov`;
  - a knob whose feature switch is off;
  - a physics body, a particle or a character part as the target;
  - a style that cannot show the knob: colour, material and light
    colour / position / direction / range / radius are pbr-only;
  - a wrong value type;
  - a bool track with a non-step easing;
  - a `set_track_value` behaviour that names a param track.

**Application.** `scene_file::apply_param_tracks` runs right after
`timeline::apply_timeline`, in the headless chain, the game-mode
FixedUpdate chain and the web chain. It writes each sampled value into
the field that the static knob initialised at spawn:

- Transform scale
- Visibility
- the entity's own `StandardMaterial`; pbr gives every entity its own
  asset, so nothing is shared
- `PointLight` / `SpotLight` / `DirectionalLight` and the light
  transform
- `Projection`
- `DepthOfField`, `Bloom`, `Vignette`, `ChromaticAberration`,
  `DistanceFog`, `AmbientLight`, `VolumetricFog` and `FogVolume`
- the AO and motion-blur components
- the engine's grain, halftone and auto-exposure components

Each write is a pure function of `FrameTick`, so `--frame-range`,
`--stride` and sharded renders equal the full render. A scene with no
param tracks inserts no resource, so the system does nothing.

**Easings** (`timeline.easings`). Every track kind can use them.

- The original `linear` and `smoothstep` stay on their original code
  path, so existing scenes are byte-identical.
- New names:
  - `step`, which holds the start key until the next key;
  - every `bevy_math::curve::EaseFunction` in snake_case
    (`quadratic_in` … `bounce_in_out`, 35 names; Bevy's `SmoothStep`
    is the same curve as `smoothstep` and is not listed twice).
- New table forms:
  - `{ cubic_bezier = [x1, y1, x2, y2] }`, using Bevy's
    `CubicSegment::new_bezier_easing` (x1 and x2 in [0, 1]);
  - `{ steps = N, jump = "start" | "end" | "none" | "both" }`;
  - `{ elastic = omega }`.
- New easings pin the segment ends to exactly 0 and 1.
- Determinism note:
  - Pure arithmetic: the polynomial easings, `smooth*_step*`,
    `back_*`, `bounce_*`, `step`, `smoothstep` and `cubic_bezier`.
    `cubic_bezier` uses a fixed Newton iteration. `steps` adds an
    exact `floor`.
  - `circular_*` uses `sqrt`, which is correctly rounded on every
    platform.
  - `sine_*`, `exponential_*`, `elastic_*` and `{ elastic }` call
    `sin`, `cos`, `exp2` or `powf` through `bevy_math::ops`, which is
    not libstd. That module routes them to the `libm` crate, because
    `bevy_math`'s `libm` feature is enabled through the physics
    dependency (`bevy_heavy`). `cargo tree -e features -i bevy_math`
    shows the feature on for both the native and the
    `wasm32-unknown-unknown` targets.

**Interpolation** (`timeline.interpolation`). `interpolation =
"catmull_rom"` on any track with `[x, y, z]` values runs its keys
through Bevy's `CubicCardinalSpline::new_catmull_rom`:

- the curve has one segment per key gap and passes through every key;
- the endpoints use Bevy's mirrored phantom points;
- the starting key's easing still shapes the segment parameter.

Scalar, colour-as-number and bool tracks refuse it. The default
`"linear"` is the original lerp.

**Colours** are authored in sRGB 0..=255, like every static colour
knob. They are converted to linear RGB at load time, with the same
conversion Bevy applies to `Color::srgb`, and blended there. A start
key equal to the static colour is therefore byte-identical to the
static render.

**Proof scenes:**

- `param-lights`: named light colour and intensity, uniform and
  non-uniform scale, a visibility bool.
- `param-post-dof`: DoF focus pull and aperture, bloom intensity,
  stepped vignette, roughness and metalness, base colour.
- `param-camera-path`: a Catmull-Rom camera path with four easings, a
  fov zoom, and a light moving on its own spline.

Each scene has a `-off` control. In each pair, frame 0 is
byte-identical to the control (the start keys equal the static
values), and the later frames differ.

## Frame rate, output and long renders (`scene.fps`, `output.transparent-background`, `output.format`, `output.video`, `render.multi-call`)

**`fps`** is a top-level scene property: an integer or an exact
`[num, den]` pair (default 24; 1..=1000 frames per second; decimals
are refused because 29.97 is not exactly 30000/1001). The frame index
stays the engine's only clock and timeline keyframes stay frame
numbers. `fps` is the seconds-per-frame for the knobs written in
seconds, and the playback rate `finish` reads from `manifest.json`
(`render.fps = [num, den]`). At the default 24 / 1 every converted
value is bit-identical to the old constants (`den / num` is the
correctly rounded `1.0 / 24.0`; `frame * den / num` is `frame / 24.0`).

Time-dependence audit (what each mechanism assumed before `fps`, and
what it does now):

| Mechanism | Rate assumed | Where | With `fps` |
| --- | --- | --- | --- |
| Simulated emitters: step, `rate` (per s), `lifetime`, `speed`, `gravity`, `drag`, ribbon history age | 24 (`FRAME_DT = 1/24`) | `src/particle_sim.rs` | follows `fps` (`SimEmitter::frame_dt`) |
| Loop-10 particle effects (rain, snow, dust, …) motion | 24 (`FRAME_DT`) | `src/particles.rs` | follows `fps` (`ParticleEmitter::frame_dt`) |
| Fog noise `scroll` (units per s) | 24 (`frame / 24`) | `src/fog_noise.rs` | follows `fps` (`SceneFps` resource) |
| glTF clip time (legacy single clip and `[[animation]]` `speed` / `start_frame`) | 24 (`GLTF_ANIM_FPS`) | `src/gltf_spike.rs`, `src/animation.rs` | follows `fps` |
| Timeline keyframes, cuts, `[[cut]]`, `rate_frames`, bursts, audio trigger ticks, gameplay damage ticks, HUD `{tick}` | frames (no rate) | `src/timeline.rs`, `src/audio.rs`, `src/gameplay.rs` | unchanged (frame numbers) |
| Motion blur `shutter_angle` | fraction of one frame (the "180° at 24 fps" in the docs is an example) | Bevy `MotionBlur` | unchanged; frame-relative |
| `[physics]` step | 60 (`PHYSICS_DT_SECS = 1/60` per frame) | `src/physics.rs` | **unchanged**: one 1/60 s step per frame |
| `[water]` wave time | 60 (`tick / 60`) | `src/water.rs` | **unchanged** |
| `director run` fixed tick, character controller, input `move_speed` | 60 Hz `Time<Fixed>` | `src/game.rs`, `src/headless.rs` | **unchanged**; in run mode a frame is a 60 Hz tick |
| Headless loop pacing | 1/60 s wall clock | `src/headless.rs` | unchanged; paces the loop, never the content |
| `finish` playback rate | 24 (CLI / MCP default) | `src/finish.rs` | the manifest's `fps`; an explicit argument wins with a warning |

The two fixed 1/60 rates (physics, water) were not changed silently:
scaling them by `fps` would change every existing physics / water
scene at 24 fps (they run at 2.5x real time today when played at
24 fps). That is an open decision, not done here.

**`[output]`** — `transparent_background` (straight alpha, see the
agent guide for the measured pass list), `format` (below), and
`[output.video]` (codec / crf / preset / pix_fmt
/ profile / container / audio / audio_bitrate) with per-codec
allowlists: h264 (libx264: yuv420p, yuv422p, yuv444p; mp4 / mov /
mkv; crf 0-51), h265 (libx265: plus 10-bit 4:2:0 / 4:2:2 / 4:4:4;
mp4 / mov / mkv, `hvc1` tag in mp4 / mov), vp9 (libvpx-vp9: yuv420p,
yuva420p, yuv444p; webm / mkv; crf 0-63, default 31), prores
(prores_ks: yuv422p10le, yuv444p10le, yuva444p10le; mov; profile).
The table is recorded in `manifest.json` (`render.output`, plus the
audio file's canonical path and SHA-256, which `verify-manifest`
re-checks like an include). `finish` verifies every codec the same
way (ffprobe frame count and duration), plus the alpha channel for an
alpha encode (prores: a `yuva` pix_fmt; vp9: the `alpha_mode=1` tag —
ffprobe reports VP9 alpha streams as yuv420p, and only the libvpx
decoder reads the alpha plane).

**`[output] format`** (`output.format`; CLI `--format`, MCP
`render_scene format`, which override the key and go through the same
checks):

| format | file | render target | what the samples are |
|---|---|---|---|
| `png8` (default) | `frame_NNNNNN.png`, RGBA8 | `Rgba8UnormSrgb` | display values after tonemapping; the GPU applies the sRGB curve and quantizes. The original frames, untouched. |
| `png16` | `frame_NNNNNN.png`, RGBA16 | `Rgba16Unorm` | the same display values (same tonemapper, same deband dither, same passes) at 16-bit linear precision; the CPU applies the sRGB OETF (IEC 61966-2-1) in f64: `v16 = round(srgb(lin) * 65535)`, alpha `round(a * 65535)`. |
| `exr` | `frame_NNNNNN.exr`, RGBA half | `Rgba16Float` | scene-linear light BEFORE tonemapping: the camera gets `Tonemapping::None` and `DebandDither::Disabled`, everything else is the scene's. Unclamped; premultiplied alpha. |

How the frame is captured. The camera renders into an offscreen
`Image` target and the target is copied to a mapped buffer each frame
(`headless.rs`, `ImageCopier`). In Bevy 0.20 a non-HDR camera's main
texture takes the target's format (`bevy_render/src/camera.rs`), so
changing the target format changes what the main pass writes into; an
HDR camera (bloom, auto-exposure, a non-linear tonemapper) renders
into Bevy's `Rgba16Float` main texture, and the upscaling blit copies
the result into the target. The pre-tonemap HDR texture is therefore
reachable without a new render node: with `Tonemapping::None` the
fullscreen tonemapping node returns early (`!tonemapping.is_enabled()`)
and the LDR in-shader tonemap is not compiled in (`TONEMAP_IN_SHADER`
is set only for an enabled tonemapper, and the deband dither only with
it), so what reaches the `Rgba16Float` target is the main texture
after bloom, the effect stack (vignette, chromatic aberration), the
engine's auto-exposure, DOF and volumetrics. Passes that run after
tonemapping on display values — `[post] film_grain` / `halftone`
(engine pass after upscaling), `[aa] fxaa` / `smaa`, a `post.color`
shader patch — are hard errors with exr rather than silently applied
to scene-linear data. The same holds for `[color-grading]` (Bevy
grades inside the tonemapping pass, which `Tonemapping::None` skips)
and `[aa] sharpening_strength` (contrast adaptive sharpening runs after
tonemapping). `[post] lens_distortion_*` is part of Bevy's effect stack
before tonemapping, so exr frames carry it.

Why `Rgba16Unorm` for png16 and not the float target: a unorm target
clamps every stored sample to [0, 1], exactly as `Rgba8UnormSrgb`
does, so MSAA resolve and blending see the same values on both paths.
With an `Rgba16Float` target (tried first) the resolve averaged
unclamped HDR edge samples: on `output-format-png16` frame 0, 170
edge pixels of the over-exposed cube came out 255 instead of 145
(max difference 110 codes). Why `Rgba16Float` for exr and not
`Rgba32Float`: f32 colour targets are not blendable or multisampled
without optional wgpu features, and `Rgba16Float` is the format of
Bevy's own HDR main texture, so an HDR camera's EXR is that texture
bit for bit.

The png16 / png8 relation, measured on lavapipe against the same
scene rendered with `--format png8` (frame 0; share of colour samples
that differ, max difference in codes):

| scene | differ by 1 | max |
|---|---|---|
| output-format-png16 (opaque, over-exposed cube) | 3.8 % | 1 |
| orbit | 3.1 % | 1 |
| meadow (toon) | 3.8 % | 1 |
| post-bloom (HDR camera, bloom) | 10.6 % | 1 |
| post-auto-exposure | 6.9 % | 1 |
| particles-burst-bounce (alpha-blended sprites) | 2.0 % | 2 (4 samples) |
| output-transparent (straight alpha) | 0.6 % | 2 (29 samples) |

So `round(v16 / 257)` is the png8 sample or one code away; two codes
occur only on a few pixels where png8's own 8-bit rounding is
compounded — between alpha-blended layers (png8 blends onto an 8-bit
destination) or by the straight-alpha un-premultiply at low coverage.
The one-code cases are rounding: the GPU's float-to-sRGB8 conversion
versus the exact curve applied to a 16-bit linear value. Alpha is
identical. Over-exposed values clamp identically on both paths (see
the target choice above).
Precision: 16-bit linear unorm is about 12 bits per channel in the
deepest shadows after the sRGB curve (one linear step is 1/5072 of
the sRGB range near black) and 16 bits towards white. exr is half
float (11 significant bits, range to 65504).

Hashes (`--hash`, manifest `frames[].raw_hash`, MCP `hashes`) are
raw-sample SHA-256 of the file's own samples: png8 RGBA8 bytes (as
before), png16 big-endian u16 RGBA (the PNG sample order), exr
R, G, B, A half floats as little-endian bit patterns, interleaved.
`verify-manifest` decodes by file type. File bytes are deterministic
as well: PNG uses the `image` crate's fixed encoder settings (no time
chunk); EXR is written with the `exr` crate directly — ZIP
compression in 16-scanline blocks, increasing line order,
single-threaded, only the required header attributes (no time, owner,
software or comment). The `image` crate's own EXR writer was not used:
it writes f32 only, RLE tiles with unspecified line order and
parallel compression, so the block order in the file is not pinned.
`exr` 1.74.2 was already in Cargo.lock as `image`'s codec; the direct
dependency adds no crate and no feature.

Older spelling: `bit_depth = 8 | 16` with `format` absent or `"png"`
(16 = png16). `bit_depth` that contradicts `format = "png8"` /
`"png16"`, or any `bit_depth` with `"exr"`, is a hard error.

Tools: `get_frames`, `return_frames`, `director sheet` and probe
statistics show a png16 frame as `round(v / 257)` and an EXR frame as
a preview (un-premultiplied, clamped to [0, 1], sRGB-encoded; no
tonemapping). `director finish` / `finish_video` refuse EXR frames
(scene-linear HDR is not a video signal; render png8 or png16 for
video) and refuse png16 frames when the encode would default to an
8-bit pix_fmt (name `pix_fmt` explicitly: a 10-bit one keeps the
depth, an 8-bit one is then a choice, not a silent downgrade).

**Multi-call renders** — `render_scene {frame_range, stride, resume}`
writes into one `out_dir`; `manifest::merge_with_existing` keeps one
manifest for the directory: union of frames by frame number when the
existing manifest is the same render (`manifest::incompatibility`
lists the compared fields), `render.shards` listing each call;
otherwise the old manifest is replaced. A plain re-render of covered
frames stays a single-call manifest. The manifest schema stays 2: the
new fields are optional (`#[serde(default)]`), so manifests written
before them load and verify unchanged, and an older verifier ignores
them.

Proof scenes: `fps-48` (+ `fps-48-off`: same scene at 24),
`output-transparent` (+ `-off`), `output-video` (29.97 fps, h265,
audio; pixels identical to the same scene without the keys).

Finish precedence: CLI flag / MCP argument > the manifest's
`[output.video]` > default. A `codec` override that differs from the
scene's codec drops the scene's codec-specific fields (crf, preset,
pix_fmt, profile, container), which were chosen for the other codec;
the audio fields carry over.

Cost by resolution (orbit and demo-lighthouse-cove at 640x360,
1920x1080 and 3840x2160; seconds per frame and peak RSS, measured on
lavapipe / 4-core Intel Xeon): see the table under "Long renders over
MCP" in docs/agent-guide.md. 4K renders work; the lighthouse scene
costs about 1 s per frame and 1.3 GiB there.

## Geometry primitives, generators and hierarchy (`geometry.primitives`, `geometry.generators`, `scene.hierarchy`)

Eight more `shape` values for `[[entity]]`, plus `parent`. Nothing
changes for a scene that uses none of them: the four original shapes
build their meshes exactly as before, and a scene without `parent`
keys never touches the hierarchy code.

**Round primitives — Bevy's own builders.** `size` holds the
dimensions; `[entity.geometry]` holds the segment counts.

| shape | size | builder (bevy_mesh) | `segments` (default) | `rings` (default) |
|---|---|---|---|---|
| `cylinder` | `[radius, height]` | `CylinderMeshBuilder` | around, 3..=256 (32) | height segments, 1..=256 (1) |
| `cone` | `[radius, height]` or `[bottom_radius, height, top_radius]` | `ConicalFrustumMeshBuilder` | around, 3..=256 (32) | height segments, 1..=256 (1) |
| `capsule` | `[radius, length]` (straight middle) | `Capsule3dMeshBuilder` | longitudes, 3..=256 (32) | latitudes, even 4..=256 (16) |
| `torus` | `[major_radius, minor_radius]`, minor < major | `TorusMeshBuilder` | main ring, 3..=256 (32) | tube, 3..=256 (24) |

All are centred on the entity position with their axis along Y (the
torus lies in XZ). The cone is a frustum with top radius 0 because
Bevy's `ConeMeshBuilder` writes a zero normal at the tip on purpose
(it relies on the fragment shader not normalising), which breaks
tangent generation, displacement and the toon shaders; the frustum's
tip ring has proper slanted normals (its zero-area cap triangles are
dropped).

**Generators.** Dimensions come from `[entity.geometry]`; `size` is a
hard error (use `scale`).

```toml
[[entity]]
name = "star"
shape = "extrude"            # three.js ExtrudeGeometry
position = [0.0, 1.0, 0.0]
color = [230, 190, 60]
[entity.geometry]
points = [[0.0, 0.8], [0.2, 0.25], [0.75, 0.25], [0.3, -0.1], [0.45, -0.65],
          [0.0, -0.3], [-0.45, -0.65], [-0.3, -0.1], [-0.75, 0.25], [-0.2, 0.25]]
depth = 0.3                  # along Z, centred
bevel = 0.04                 # optional rounded edge radius, default 0
bevel_segments = 3           # optional, 1..=16, needs bevel > 0

[[entity]]
name = "vase"
shape = "lathe"              # three.js LatheGeometry
position = [0.0, 0.0, 0.0]
color = [255, 255, 255]
[entity.geometry]
points = [[0.0, 0.0], [0.45, 0.0], [0.55, 0.35], [0.3, 0.9], [0.0, 1.3]]  # [radius, y]
segments = 48                # optional, 3..=256, default 32
angle = 360.0                # optional degrees, (0, 360], default 360

[[entity]]
name = "pipe"
shape = "tube"               # three.js TubeGeometry
position = [0.0, 0.0, 0.0]
color = [200, 80, 90]
[entity.geometry]
path = [[-0.5, 0.15, 0.0], [0.0, 0.5, 0.5], [0.5, 0.9, 0.0]]
radius = 0.09
segments = 16                # around, 3..=256, default 12
path_segments = 64           # along a catmull_rom path, 1..=1024, default 64
curve = "catmull_rom"        # catmull_rom (default) | polyline
closed = false               # default false: open tubes get flat end caps

[[entity]]
name = "tri"
shape = "mesh"
position = [0.0, 0.0, 0.0]
color = [110, 170, 230]
[entity.geometry]
positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
indices = [0, 1, 2]          # flat triangle list, counter-clockwise = front
# normals = [[0, 0, 1], ...] # optional, one per position
# uvs = [[0, 0], ...]        # optional, one per position
```

- **extrude** — the outline is a simple polygon in XY (either winding;
  it is re-oriented counter-clockwise), extruded along Z between
  -depth/2 and +depth/2 like Bevy's `Extrusion`. Bevy's `Extrusion`
  only extrudes convex primitives, so the caps of an arbitrary
  (concave) outline are triangulated with `spade`'s constrained
  Delaunay triangulation (spade 2.15.1, already in Cargo.lock through
  parry) and the triangles whose centroid is inside the outline are
  kept. The bevel follows `ExtrudeGeometry`: each profile ring is the
  outline offset inward by a mitred distance, on a quarter circle of
  radius `bevel`. Sides have hard edges per outline edge (flat
  normals), smooth along the bevel. UVs: caps are the outline's
  bounding box mapped to [0, 1]; sides run u along the perimeter and
  v along the profile, both by arc length.
- **lathe** — `LatheGeometry`: vertex = (r sin φ, y, r cos φ), φ from
  0 (+Z) to `angle`. The profile is oriented automatically: closed
  against the axis it must run counter-clockwise in the (radius, y)
  plane, otherwise it is reversed, so the surface always faces away
  from the axis. Unlike three.js, a corner sharper than 60 degrees
  splits its vertex, so a flat base or a rim keeps a hard edge. UVs:
  u = φ / angle, v = profile arc length.
- **tube** — `TubeGeometry`: the path is Bevy's Catmull-Rom spline
  (`bevy_curve` `CubicCardinalSpline::new_catmull_rom`, `to_curve` /
  `to_curve_cyclic`) sampled uniformly in its parameter, or the
  polyline itself (one ring per point, tangent = the mean of the two
  segment directions). Frames are three.js `computeFrenetFrames`
  (parallel transport, with the closed-curve twist spread evenly over
  the rings). UVs: u along the path, v around.
- **mesh** — an inline triangle list. Without `normals`, Bevy's
  `Mesh::compute_smooth_normals` (angle-weighted) computes them, so a
  shared vertex is smooth and a per-face vertex is flat. Without `uvs`,
  positions are projected onto the two largest bounding-box axes.

Every mesh is built once at parse time, so every input error is a
validation error naming the entity and the key: non-finite values, a
self-intersecting / zero-area / repeated-point outline, a bevel more
than half the depth or one that collapses an edge, a negative profile
radius, a profile that encloses no area with the axis, repeated
neighbouring path points, a path that turns straight back, a tube
radius larger than the path's tightest bend (the inner faces would
turn inside out — checked on the built mesh), an index out of range,
a triangle that repeats a vertex, a vertex without a defined normal
(unused, or only in zero-area triangles), normals / uvs with the wrong
count, and the caps: 256 outline / profile / path points, 1024 path
samples, 65536 inline vertices and triangles, 262144 vertices per
generated mesh. A key the shape does not take is a hard error naming
the keys it does take; `[entity.geometry]` on cube / sphere / disc /
plane, on a kit, model, heightmap or emitter is a hard error.

**Materials and styles.** Every new mesh carries positions, unit
normals, UVs and u32 indices, so `[entity.material]` (noise, image
maps, patterns, displacement, normal maps via mikktspace tangents,
transmission) and the four styles work unchanged. Displacement checks
its triangle budget against the built mesh. The toon outline default
is on exactly when the mesh is closed (every welded edge shared by two
triangles): always for the four primitives, extrude and tube; for a
lathe when it is a full turn whose profile starts and ends on the
axis; for a mesh when it is watertight. `outline = true` on an open
mesh is a hard error. The shell of a new shape scales about the mesh's
bounding-box centre (registered in the `OutlinePivots` resource), not
the entity origin, so an off-centre lathe or tube keeps an even
outline; the original shapes register nothing and keep their shells.
The inverted hull is still a uniform scale, so a long thin tube gets a
thinner outline along its length than at its ends.

**Physics and spawn.** `cylinder` and `capsule` get their natural
collider (same sizes as Avian's `Collider::cylinder` /
`Collider::capsule`); every other new shape must declare
`[entity.collider]` with a shape and size. Particle `collide_with`
derives analytic colliders for cube / sphere / disc / plane only; a
new shape needs an explicit cuboid or ball collider there. Runtime
`spawn` templates stay cube / sphere / disc / plane (a template with a
new shape is still a valid `[[entity]]` template).

**Hierarchy.** `parent = "<name>"` on a shape entity attaches it to
another plain shape entity with Bevy's `ChildOf`; Bevy's transform
propagation composes the parent's `GlobalTransform` with the child's
local `Transform`. So the child's `position`, `rotation`, `scale`, and
its translation / rotation / param tracks are local to the parent,
and any track on the parent (or an ancestor) moves the whole group.
`setup` attaches children after all entities are spawned, so a parent
may be declared after its child. Rules (hard errors): the parent must
be an expanded plain shape name (`post#2` names one instance of an
instanced `post`; the bare `post` is refused with that hint), not the
entity itself, not a kit part / particle / model / heightmap; a parent
chain must not loop; neither a child nor a parent may carry
`[entity.collider]` / `[entity.rigid-body]` (the solver writes world
transforms and ignores the hierarchy). Systems that read an entity's
`Transform` by name as world space refuse a child: `[[zone]]`
entities, `[gameplay.trigger]` targets, the `[input]` / `[character]`
player, `[[ik]]` joints and `target_entity`, `[audio.trigger]`
sources, and an emitter's `follow` / `collide_with`. A parent is
accepted everywhere (its transform is world space). `describe_scene`
reports `parent` per entity (position stays the local value) and, for
the new shapes, the built mesh's vertex / triangle counts and whether
it is closed.

Proof scenes: `geometry-shapes` (the four primitives, a texture map,
a normal map), `geometry-generators` (bevelled concave extrude,
displaced and textured lathe, Catmull-Rom tube, inline mesh with
computed flat normals), `hierarchy-parent` and its control
`hierarchy-parent-off` (no `parent` keys, children at their frame-0
world transforms; frame 0 renders byte-identical, because the hub has
identity rotation and scale at frame 0 and every offset is exact in
binary floating point).

Not animatable (`FROZEN_ROWS`): `geometry` (built once at parse
time; animate `scale`) and `parent` (built once at spawn).

## Feedback: pixels and numbers (`feedback.passes`, `mcp.get_frames`, `mcp.probe_scene`)

Three ways for an agent to check a render without a filesystem viewer.
All are off by default. A plain render is the same code path as
before, and colour frames are byte-identical with or without any of
them.

**Pixels over MCP.** `render_scene` takes `return_frames` (frame
numbers, or a spec: `N`, `A-B`, `first`, `last`, `all`, `every:N`,
comma-separated) and `max_edge` (default 512, 16..=2048). The
selected frames come back as `image/png` content blocks after the
usual JSON text block, downscaled so the long edge is <= `max_edge`
(Triangle filter, never upscaled). At most 16 frames per call.
`get_frames` does the same for an existing render directory, and with
`contact_sheet: true` returns one sheet of up to 100 frames. The sheet
has `ceil(sqrt(n))` columns, equal tiles in frame order (row-major),
and no drawn labels. The grid comes back as JSON instead: `cols`,
`rows`, `tile_width`, `tile_height`, and `cells`, the frame number in
each cell row by row (null = empty). The tile in row r, column c
starts at pixel (c * tile_width, r * tile_height). `director sheet
<dir>` is the CLI twin; it writes the PNG and prints the grid.

**Auxiliary passes.** `director render <scene> --passes
depth,normal,object_id` (MCP: `passes`) writes
`frame_NNNNNN.<pass>.png` next to each colour frame:

| pass | format | values |
|---|---|---|
| `depth` | 16-bit grey | linear view-space depth, `(d - near) / (far - near)` clamped, times 65535; background 65535. `near` / `far` default to the camera's 0.1 / 1000 m; `--depth-range NEAR FAR` sets them. |
| `normal` | RGB8 | world-space unit normal as `0.5 + 0.5 * n`, flipped to face the camera on back faces; background black. |
| `object_id` | RGB8 | one flat colour per object, background black; `object_id_legend.json` maps id -> name, kind, colour. |

The pass encodings follow `[output] format` (`output.format`):

| pass | png8 | png16 | exr |
|---|---|---|---|
| `depth` | 16-bit grey PNG (above) | the same 16-bit grey PNG | `frame_NNNNNN.depth.exr`, one f32 channel `Z` = linear view-space depth in metres (the same quantity as the PNG, not normalized), background +inf; `--depth-range` is a hard error |
| `normal` | RGB8 PNG | 16-bit RGB PNG, `round(65535 * (0.5 + 0.5 * n))` from an f32 normal | `frame_NNNNNN.normal.exr`, f32 `R`, `G`, `B` = n (unit length), background 0 |
| `object_id` | RGB8 PNG | RGB8 PNG | RGB8 PNG (ids are integers; the legend-colour PNG is exact) |

The f32 depth and normal come from one extra run into an
`Rgba32Float` target (rgb = n, a = depth; the pass material is opaque
and the camera is `Msaa::Off`, so the format's missing blend and
multisample support do not matter). Their hashes are SHA-256 of the
f32 samples, little-endian, interleaved in R, G, B order (depth: `Z`).
The manifest's `passes` block gains `"format"` and per-format
`encoding` / `hash_kind` strings in png16 / exr renders; a png8 block
is unchanged.

The passes render in a second App run. That run uses the same scene,
the same frame clock and the same frame range / stride. Every mesh's
material is swapped for one unlit pass material, and the camera's
post effects, tonemapping, dither and MSAA are off. The target is
`Rgba8Unorm`, so the values reach the CPU exactly. The colour run is
untouched. Geometry, skinning, instancing, visibility and the depth
test are the stock mesh pipeline's. Ids follow scene order: entities
(kit parts, instanced rows, particles included), heightmaps, models,
sim emitters, water. The sky dome, sun disc, decals, outline shells,
light-cookie occluders and UI are not objects and stay background.
The manifest gains a `passes` block: near / far, normal space, the
legend hash, and a raw hash per pass file. `verify-manifest` checks
these when the block is present, and older manifests verify as before.
A `motion` pass is refused with a reason: Bevy's motion vectors are
relative to the previously rendered frame, which breaks "frame N does
not depend on which frames were rendered".

**Probes.** `director probe <scene> --frames <sel>` (MCP:
`probe_scene`) prints JSON per frame:

- the camera and the lights;
- per object: world bounds, distance, depth range, behind-camera,
  screen box unclipped and clipped to the frame, `in_frame`
  none / partial / full, frame fraction, hidden;
- colour-frame statistics: luma histogram, mean, median, clipped
  black / white, channel means.

The geometry is read from the ECS inside the render App after
transform propagation, i.e. the state that is drawn that frame.
`--visibility` adds:

- `coverage_pixels`: a CPU rasterization of the object's front faces
  alone;
- `visible_pixels` and `visible_box` from the object-id pass;
- `occluded_fraction`.

Every convention is spelled out in the JSON's `conventions` block.
`screen_box_clipped` is the screen box intersected with the frame, so
geometry outside the frame can widen it. That geometry lies in the
frame's other axis: a hill whose base runs below the bottom edge
widens the box sideways. `visible_box` is the exact pixel extent.

**With fps, `[output]` and multi-call renders.**

- Passes render the same frames as the colour run of each call,
  including `frame_range` / `stride` / `resume`. A resumed call also
  renders pass images for covered frames that lack a requested pass
  file.
- The manifest's `passes` block is merged across calls: kinds and
  files are united, and the newer entry wins. A colour-only call keeps
  the block when its manifest merge keeps the frames. It drops entries
  of frames whose colour hash changed, and drops the whole block when
  it replaces the manifest (a different render).
- A different `depth_range`, or a different object-id legend, in the
  same directory is a hard error. Use one directory per pass setting.
- `transparent_background` works with passes. Pass images keep their
  own opaque encodings (they are not un-premultiplied), and the
  transparent pixels of the colour frame are exactly the object-id
  background, apart from partially covered edges.
- Probes report the scene's `fps` and each frame's `time_s`, and work
  at any fps. On a transparent frame, `image.alpha` gives the
  transparent and partial-alpha fractions.

## Camera projection, lens, roll, named cameras and track noise (`camera.projection`, `camera.lens`, `camera.roll`, `camera.named`, `timeline.noise`)

The legacy camera is unchanged. Without a `[[camera]]` table the
camera is placed by `camera_position` / `camera_look_at` tracks and
`[[cut]]`s exactly as described above, and no new system touches it
(the `SceneCameras` resource is absent). The one exception is a scene
whose param tracks animate `camera.roll`, `camera.focal_length` or
`camera.ortho_height`: it gets an implicit default camera so those
tracks have something to drive.

### `[[camera]]`

```toml
[[camera]]
projection = "orthographic"   # perspective (default) | orthographic
ortho_height = 7.0            # orthographic only: world units, vertical
near = 0.0                    # default 0.1 perspective, 0.0 orthographic
far = 60.0                    # default 1000
roll = 0.0                    # degrees about the view axis, after look-at
position = [0.0, 5.0, 14.0]   # or a camera_position track
look_at = [0.0, 0.5, 0.0]     # or a camera_look_at track
# perspective: fov = 0.785 (radians), or the lens form
# focal_length = 50.0 + sensor_height = 24.0 (mm)
```

What is reused:

- **Projections** are Bevy's own: `PerspectiveProjection` and
  `OrthographicProjection` with `ScalingMode::FixedVertical`. Under
  perspective Bevy builds an infinite reverse-Z matrix, so `far` only
  bounds frustum culling.
- **The lens form** follows three.js `PerspectiveCamera.setFocalLength`
  / `filmGauge`: vertical fov = `2 atan(sensor_height / (2
  focal_length))`, with a 24 mm full-frame gate by default.
- **Roll** follows Godot `Camera3D`: a rotation about the local view
  axis applied after the look-at. Positive roll turns the camera
  counter-clockwise, so the image turns clockwise.

With `[dof]` and a lens camera, Bevy `DepthOfField.sensor_height` is
set from that camera's `sensor_height`. The circle of confusion and
the field of view then come from the same lens, so a separate
`[dof] sensor_height` is a hard error.

Animatable params:

- `camera[.<name>].fov`
- `camera[.<name>].focal_length`
- `camera[.<name>].roll`
- `camera[.<name>].ortho_height`

These are fixed: `projection`, `near`, `far`, `sensor_height`, `name`.

Refused under orthographic, each with a hard error naming the key:

- (toon / flat were refused here until WP9; their shaders now read
  the orthographic view direction — see "Style parity".)
- **`[dof]`:** Bevy silently skips DoF on orthographic views.
- **`[ao]`, `[ssr]` and decals:** Bevy's passes assume a perspective
  depth.
- **`fov` / `focal_length` / `sensor_height`:** they have no meaning
  under orthographic.

Allowed under orthographic: fog, sky, shadows, motion blur and
volumetrics, whose Bevy passes handle orthographic views. Particle
billboards and ribbons face the view direction instead of the eye
point.

### Named cameras

When every `[[camera]]` has a `name`, `[[cut]] camera = "<name>"`
selects a camera. The first camera is active before the first cut.
Tracks for a camera target `"camera.<name>"`, and params use
`camera.<name>.<prop>`.

A single unnamed `[[camera]]` keeps the legacy convention, where cuts
name position tracks.

Hard errors:

- mixing named and unnamed entries
- duplicate or unknown names
- a named camera no cut reaches
- a legacy `target = "camera"` track, a scalar `camera` fov track or a
  `camera.<prop>` address in named mode
- a static `position` / `look_at` that a track also sets

`describe_scene` reports a `camera` object with:

- the form
- each camera's projection
- the effective vertical fov (radians and degrees)
- the lens and its 24 mm-equivalent focal length
- ortho_height, near, far and roll
- which params are animated
- the active camera per cut

### Track noise

Any number or `[x, y, z]` track takes these keys:

- `noise_amplitude`: a number, or `[x, y, z]` on vector tracks.
- `noise_frequency`: Hz of scene time, default 1, in (0, 1000].
- `noise_seed`: u64, default 0.
- `noise_octaves`: 1..=8, default 1.

The layer is 1D value-noise fBm (lacunarity 2, gain 0.5, normalised
to [-1, 1]) built on the `fog_noise` lattice hash (`mix64`, `smooth`).
It is added to the keyed value inside `Track::sample`, so every
consumer and the per-frame range checks see it.

The offset is a pure function of (seed, frame, component). Shards,
`--frame-range` renders, resumed renders and multi-call renders
therefore match a full render frame for frame. Absent or zero
amplitude means no layer, bit-identical to a scene without the keys.

The noise does not vanish at keyframes: a keyframe is the centre the
value drifts around.

### Feedback tools

`probe_scene` and the feedback passes (`--passes depth,normal,object_id`)
see each frame through the camera that frame is shot through. They use
the active `[[camera]]` per `[[cut]]`, its projection (orthographic
screen boxes, the lens form's fov) and its roll.

For `[[camera]]` scenes, each probe frame's `camera` object also gives:
- `name` (null for an unnamed camera)
- `focal_length_mm` (lens form only)
- `ortho_height` (orthographic only)

The depth pass's default range is the camera's near / far. Without
`[[camera]]` that stays Bevy's 0.1 / 1000. With several cameras it is
the smallest near and the largest far, with near clamped to >= 0.
`scripts/mcp-smoke.py` checks that probe boxes match the object-id pass
on `camera-ortho` and `camera-multi`, and that the active camera
changes per cut.

Proof scenes:

- `camera-ortho` with its control `camera-ortho-off`
- `camera-lens-roll`
- `camera-multi`
- `track-noise` with its control `track-noise-off`

## Resource bounds (WP8)

Inputs that passed validation but could exhaust memory, hang or panic
are now hard errors (or bounded internally). No valid existing scene is
affected; every scene renders as before.

| Key / input | Bound | Error names |
|---|---|---|
| `[lighting] cluster_total` (`cluster_mode = "fixed_z"`) | <= 1048576 (2^20, the same budget as `cluster_dimensions`) | `cluster_total` |
| `[lighting] gpu_z_slice_list_capacity`, `gpu_index_list_capacity` | <= 16777216 (2^24) | the key |
| particle `rate` | <= 1000000 particles per second | `rate` |
| `[[light]]` layouts (`step`, `grid_spacing`, `ring_radius`, `scatter_size`) | every instance position must be finite | the instance and the layout |
| displacement (`[entity.material.displacement]`) | 4194304 (2^22) triangles summed over every displaced instance of the scene, on top of the per-entity 2^20 | `subdivisions` / `count` |
| `[entity.material.pattern]` bakes | sum of `resolution`^2 over entity rows <= 4 x 2048^2 | `resolution` |
| `uv_scale`, `uv_offset`, cookie `scale`, `offset` | each component within +/-10000 | the key |
| image files (maps, cookies) | the 4096 px edge limit is checked from the file header, before the pixels are decoded | the file |

Internal changes with identical output: the particle spawn loops stop
at a full pool (they still consume one spawn serial per would-be spawn,
so later spawns keep their random keys); the CPU bilinear samplers use
saturating texel indices; the coincident-vertex grouping used by
displacement uses a uniform grid instead of an x-sorted sweep (same
groups, checked against the old sweep in a unit test; it was quadratic
on faces normal to X).

## Image paths in included fragments (WP8, `assets.level-loading`)

An image path written inside an `[[include]]` fragment now resolves
against the fragment's own directory, the same rule its nested
`[[include]]` paths already followed. This covers
`[entity.material.maps.<slot>] path` (on entities and on templates)
and `[light.cookie] path`. Before WP8 those paths resolved against the
root scene's directory, which the "Paths" rule of the texture-maps
section above still describes; that sentence is superseded.

- Root-file paths and inline scenes are unchanged (root directory /
  process working directory).
- A template's material paths follow the file that defines the
  template, whichever file uses it.
- Internally the fragment's relative paths are prefixed with the
  fragment directory relative to the root directory (an absolute
  prefix when the fragment lives outside it); a fragment next to the
  root file is untouched. The manifest's `inputs.images` keys are
  canonical paths, so they do not change.
- The missing-file error now ends "(map paths resolve relative to the
  directory of the file that declares them)" (cookies: "cookie
  paths ...").
- Example: `scenes/include-image.toml` pulls
  `scenes/include-image/room.toml`, whose texture and spot-light
  cookie are spelled `../../assets/textures/test-tiles.png`. It renders
  byte-identical frames to `scenes/include-image-inlined.toml`, which
  inlines the same tables with the root-relative spelling. No shipped
  scene relied on the old rule (no fragment carried an image path).

## Correction: clustered decals on lavapipe (WP8, `decal.forward`)

The `decal.forward` "Known limits" bullet above says clustered decals
need bindless textures and the `pbr_clustered_decals` feature,
"neither of which the engine enables on lavapipe". That is out of
date. Since the light-cookie work the engine builds Bevy with
`pbr_light_textures`, which enables `pbr_clustered_decals`, and
Bevy's runtime gate `clustered_decals_are_usable` (binding arrays
usable and the feature compiled in) is true on this lavapipe: the same
gate adds the `LIGHT_TEXTURES` shader def
(`vendor/bevy_pbr/src/render/mesh.rs`), and light cookies render
(`light-cookie` and `light-cookie-off` differ). What remains true:
the engine does not expose `ClusteredDecal`; `[[decal]]` always uses
the forward path. Whether to add a clustered-decal path is an open
question, not a platform limit.

## Noise normal map V orientation (WP8, `material.normal-map`)

The loop-9 noise normal map (`[entity.material] normal_strength`)
bumps the wrong way along V. Bevy reads normal maps in the glTF /
OpenGL convention (green = up in the image = -v), so a height that
rises toward +v must put +dh/dv in green; the noise map puts -dh/dv
there. `[entity.material.maps.height]` (the texture path) already uses
the correct sign.

Measured on a 4 m plane seen from above, noise seed 42, scale 4,
3 octaves, with the noise height exported to a PNG and used as a
displacement map for the reference (slopes matched: normal_strength
0.5 = height-map strength 0.125 = displacement scale 0.5). Correlation
of the high-passed luminance with the displaced reference:

| light along | noise map (legacy) | height-map bump | `noise_normal_v = "height"` |
|---|---|---|---|
| U | +0.80 | +0.80 | +0.80 |
| V | -0.71 | +0.77 | +0.77 |

Fix, opt-in: `noise_normal_v = "height"` writes the green channel from
the noise height's own slope. Absent or `"legacy"` keeps today's map,
so `material-normal`, `geometry-shapes` and `demo-lighthouse-cove`
render unchanged. Setting it without `normal_strength` > 0, or to any
other value, is a hard error naming the key. Example:
`scenes/noise-normal-v.toml` (height) and `scenes/noise-normal-v-off.toml`
(legacy), lit along V.

## Point-cookie layouts and cookie flips (WP8, `light.cookie`)

`[light.cookie] layout` (point lights only) says how the source maps
onto the six cube faces Bevy samples:

- `"repeat"` (default, the old behaviour): the same mask on every face,
  seams at the cube edges. Scale / offset / rotation / wrap apply per
  face as before.
- `"cross"`: the source is a 4:3 horizontal-cross cubemap. Each face is
  cut from its cell, using the cell table of Bevy's own
  `cubemap_uv` (`CUBEMAP_TYPE_CROSS_HORIZONTAL` in
  `pbr_lighting.wesl`): +Y at column 1 row 0; row 1 holds -X, +Z, +X,
  -Z (columns 0 to 3); -Y at column 1 row 2. (The `CubemapLayout`
  enum's doc comment draws -Z and +Z the other way round; the shader
  is what samples.) Each cell reads as seen from inside the cube.
- `"equirect"`: the source is a 2:1 equirectangular image. u = 0.5
  looks down the light's -Z, u grows toward +X, the top row is +Y.
  Each face texel is turned into a direction by inverting Bevy's
  `cubemap_uv` face table exactly (unit-tested against a Rust copy
  of it), then into longitude / latitude.

`cross` / `equirect` take no `scale`, `offset`, `rotation`, `wrap`,
`flip_u` or `flip_v` (hard error naming the key); the wrong aspect
ratio or a non-point light is a hard error. Verified on renders of a
closed room around a point light: a cross image with only the +X cell
white lights only the +X wall (and the floor/ceiling strips inside the
+X face's frustum), only the -Z cell lights only the back wall, an
equirect cap above latitude 45 lights a disc on the ceiling, and an
equirect blob toward (+0.35, +0.25, -1) lands upper right on the back
wall seen from +Z.

`flip_u` / `flip_v` (any light kind, layout `repeat`) mirror the baked
mask. Measured for a straight-down directional light seen from above
with -Z at the top of the frame: the image lands rotated 180 degrees
(both axes mirrored, not only U as earlier notes said); `flip_u` and
`flip_v` together make it read as authored. Both default to false, so
`light-cookie` and every other existing scene is unchanged.

Example: `scenes/light-cookie-point-layout.toml` (equirect, with the
64x32 test image `assets/textures/test-equirect.png`: four slits on
the equator and a polar cap) and `-off` (layout omitted).

## Style parity: spot lights, cookies, many lights and orthographic in toon / flat (WP9)

Before this change toon and flat shaded from one key-light direction
(first directional light, else the direction from the origin to the
first point light, else (4, 8, 4)) with that one light's shadow map,
ignored light colour and intensity, and hard-errored on spot lights,
`[light.cookie]`, the per-light many-lights keys, animated light
colour / position / direction / range / radius / cone, and an
orthographic `[[camera]]`. Wire (dark unlit faces + `WireframePlugin`
lines) hard-errored on the same light features although its faces see
no light at all.

### Two light models, one shader each

Toon and flat now have two light models, picked once per scene:

- **key** (the old model, unchanged): one key-light direction, the key
  light's shadow map. Every scene that was legal before WP9 and does
  not opt in stays here.
- **scene** (the light loop): every light Bevy clusters for the
  fragment — point and spot lights from the fragment's cluster, every
  directional light — each with its own shadow map and light cookie.

The loop is compiled in as a shader def, `DIRECTOR_LIGHT_LOOP`, pushed
by `Material::specialize` from a pipeline key (`style::StyleLightKey`,
the material's `light_loop` flag). A key-model material compiles the
same shader text as before: every loop block is an `@if` that drops
out, so the key-model pipeline is the pre-WP9 pipeline.

A scene selects the light loop when it uses a feature only the loop
can render: a `kind = "spot"` light, a `[light.cookie]`, a per-light
many-lights key (`color`, `range`, `radius`, `count` and the
placement / variation keys, `shadow_priority`), or a param track
animating a light's colour, position, direction, range, radius or cone
(an intensity track does not: the key model never read intensity). It
can also opt in explicitly:

```toml
[style-params]
lights = "scene"   # key (one key-light direction) | scene (every light)
```

Absent = `"key"` unless one of the features above selects `"scene"`.
`lights = "key"` together with such a feature is a hard error naming
the light or track and the fix. Like every `[style-params]` knob it
parses in pbr / wire and changes nothing there.

### What the loop computes (reused from Bevy)

`scene_light_sum` in `assets/shaders/toon.wesl` / `flat.wesl` walks the
cluster exactly as `pbr_functions::apply_pbr_lighting` (vendored
`bevy_pbr` 0.20.1) does — `clustered_forward::view_fragment_cluster_index`,
`unpack_clusterable_object_index_ranges`, `get_clusterable_object_id`,
points then spots then directionals — and for each light calls Bevy's
`pbr_lighting::point_light` / `spot_light` / `directional_light`
(distance attenuation, range falloff, the spot cone's
`light_custom_data` scale / offset, and the light-texture sample, which
the vendored fork reads as `.rgb`) and Bevy's
`shadows::fetch_point_shadow` / `fetch_spot_shadow` /
`fetch_directional_shadow` with PBR's arguments. The surface it lights
is white, non-metallic, perceptual roughness 0.5 (StandardMaterial's
default) with F0 = 0, which makes Bevy's Fresnel term — and so the
specular lobe — exactly zero: each call returns PBR's diffuse radiance
for a white surface. The sum is multiplied by `view.exposure`, as PBR's
output is. Nothing in the loop re-derives light math.

- **Toon** quantises the summed light into its three bands: the level
  is the sum's largest channel, in the units the key model's N·L had
  (a surface PBR shows at full white reads 1.0), against
  `toon_shadow_boundary` / `toon_mid_boundary`. The mid and lit bands
  take the light's hue (the sum divided by its largest channel); the
  shadow band is the unlit floor and keeps the material's own shadow
  colour. The specular band follows the strongest single light at the
  fragment and shows only where that light alone reaches the lit band.
  Rim, emissive, ambient, SSAO and fog are unchanged.
- **Flat** keeps its ambient floor + Lambert form and its faceted
  derivative normal; the Lambert term becomes the summed light, per
  channel (coloured lights tint the facets).

A cookie therefore modulates each light before toon quantises it: the
grille of `style-toon-cookie` lands as lit cells and shadow-band bars.
The point-cookie `layout` (cross / equirect) and `flip_u` / `flip_v`
knobs are baked on the CPU into the same cube texture Bevy's
`point_light` samples, so they work unchanged in toon and flat
(`light-cookie-point-layout` with its style swapped to toon / flat
shows the same slits and polar cap as pbr).
Intensities mean what they mean in pbr, so a scene keeps its look when
its style changes between pbr and toon / flat — light the pbr twin
until it reads well, and the toon bands follow.

### Orthographic camera

Toon and flat accept `projection = "orthographic"`. Under Bevy's
`VIEW_PROJECTION_ORTHOGRAPHIC` view def the view direction is the
camera's forward axis (the orthographic branch of Bevy's
`pbr_functions::calculate_view`, copied as one line because that
module cannot be imported into a custom material: it pulls
StandardMaterial's group-3 bindings), and the cluster lookups pass
`is_orthographic = true`. The rim, the specular band and the flat
normal flip use that direction. Under a perspective camera the code is
the old code (the ortho lines are `@if` blocks that drop out). Fog
keeps Bevy's Euclidean distance to the camera position in both, as
PBR's `apply_fog` does. The outline shell is a scaled mesh and needs
no change.

### Wire

Wire's faces are unlit, so no light shades them. Spot lights and
cookies are now legal there, as point and directional lights always
were; like those, they still reach a wire frame through volumetric
fog. The per-light many-lights keys and animated light colour /
position / direction / range / radius / cone stay hard errors on wire
(nothing on the faces could show them).

### Still refused

- Per-light keys and light-property tracks on wire (above).
- Everything that was refused for other reasons is unchanged (e.g.
  `[dof]`, `[ao]`, `[ssr]` and decals under an orthographic camera,
  `[light.cookie]` geometry following a moving light).

### Limits (honest)

- The two models do not match each other: moving a key-model scene to
  `lights = "scene"` changes its look (light colour and intensity now
  count; a dim light that the key model drew in the lit band can fall
  into the mid or shadow band).
- In the loop, the band hue follows the light mix continuously, so a
  scene with many differently coloured lights shows colour gradients
  inside a band (brightness is quantised, hue is not).
- Rect lights, light probes, environment maps and the lightmap /
  transmission paths of `apply_pbr_lighting` are not in the loop (the
  engine exposes none of them to toon / flat).
- The loop costs one shadow fetch per light per fragment, as in pbr.

### Examples

| scene | style | what to look at |
|---|---|---|
| `scenes/style-toon-spot.toml` | toon | spot sweeping over a floor, cube, sphere: lit / mid / shadow rings, the cube's spot shadow |
| `scenes/style-flat-spot.toml` | flat | the same set, faceted |
| `scenes/style-spot-pbr.toml` | pbr | twin of the two above |
| `scenes/style-toon-cookie.toml` | toon | grid cookie on a spot |
| `scenes/style-toon-cookie-pbr.toml` | pbr | twin |
| `scenes/style-toon-cookie-off.toml` | toon | control: no cookie |
| `scenes/style-toon-many-lights.toml` | toon | 12 hue-varied point lights in a ring, each with its own shadow cubemap |
| `scenes/style-toon-many-lights-pbr.toml` | pbr | twin |
| `scenes/style-toon-ortho.toml` | toon | `camera-ortho` in toon (key model) |

### Proof

Frame 0 hashes (raw-pixel SHA-256, `director render --hash`), each
scene rendered twice with identical hashes for every frame:
`style-toon-spot` f7d2e23c071c7f0d6f1b726e19491805895e1a3e11001df21c1ed7d0564ef95d,
`style-flat-spot` 6f3c7fb806015e555a26d913554750cce4a6e90f6a1c417fd83d3e28a76f9969,
`style-spot-pbr` 54c4beb1eab68194870a3f56ca7b1718757c0d1d4880b8b4e7e2f9e998c27f76,
`style-toon-cookie` 40f0ae1d3e07f3854af8bf8fb5cb5b59ab750df16db12c55427a6ef30d1facf3,
`style-toon-cookie-pbr` 901eb48b88288998472d9b8cfcbf9c304213885f4b883d34affd919a927a53b4,
`style-toon-cookie-off` 4e89fc5cec6ed51434444b11399bdee74966ab556d3b5205edd4cf62ff3a4b63,
`style-toon-many-lights` 5634afcd39a79f292e580cf098abf9e24985a1b061a2c2e3dc5bc9046712e5fb,
`style-toon-many-lights-pbr` 3eb1017f9108d75b924758b5085990b14dd6f8f8eb6fe95d0ee6cfd9ae121200,
`style-toon-ortho` 967ad9d22f431bec8c6c1a57b5238d6e90a3f61c7959aa6f3ee4344231f32e47.

Looked at: the toon spot footprint sits where the pbr twin's pool is
and follows the sweep, with lit / mid / shadow rings and the cube's
and the sphere's spot shadows; the cookie grille matches the pbr
twin's; each of the twelve ring lights paints its own lobe.

Byte identity of the old path: the light switch is a shader def armed
once per render (`style::set_light_loop`), not a material pipeline
key. A `bind_group_data` key on `ToonMaterial` / `FlatMaterial` was
tried first; with the shader text unchanged it moved single pixels in
existing toon scenes (`motion-blur-toon` frame 20,
`film-shot3-meadow` frame 143), so it was dropped. With the switch,
every existing toon / flat / wire scene and 24 pbr scenes rendered as
toon / flat / wire matched the pre-WP9 binary frame for frame.

## Particle follow with rotation and scale (WP8, `particles.follow-transform`)

A simulated emitter's `follow = "<entity>"` used to track the followed
entity's position only. Three default-off keys in `[entity.emitter]`
now let it follow the whole world transform:

- `follow_rotation = true`: the emitter's local placement (its
  `position` offset, its entity `rotation`, the emission `shape`) and
  the initial velocity `direction` are rotated by the followed
  entity's world rotation at the moment each particle is emitted.
- `follow_scale = true`: the offset and the shape are scaled by the
  followed entity's world scale. Particle size and speed are not.
- `follow_space = "world" | "local"` (default `"world"`) says what
  happens to particles that were already emitted:
  - `"world"`: they keep their world position and velocity. A moving
    or turning emitter leaves a trail (a spiral for a spinning one).
  - `"local"`: particles are simulated in the emitter frame (the
    followed entity's translation, plus its rotation / scale when the
    flags above are on; gravity and drag act in that frame too) and
    are mapped to world space when the mesh is built for the frame
    being drawn, so they stay attached and move, turn and scale with
    the entity.

The world transform comes from the target and every parent
(`parent = ...`): each entity's spawn transform (position, the Euler
`rotation` composed with the shape's base rotation, scale), with its
`translation` / `rotation_euler` / `entity.<name>.scale` tracks applied
the way `apply_timeline` and the param system apply them, composed root
to target with Bevy's own `GlobalTransform` (`From<Transform>` for the
root, `mul_transform` per child, the calls Bevy's transform propagation
makes). A unit test checks the result is bit-identical to a Bevy
`TransformPlugin` hierarchy. The runtime `GlobalTransform` component is
not read: a `--frame-range` shard or a backward jump re-steps frames
the process never rendered, so the transform has to be a pure function
of the frame. Between two frames (continuous emission is spread across
a step) translation and scale are lerped and rotation slerped.

Following a child entity is now allowed for every `follow` (it used to
be a hard error from the hierarchy check); its world position comes
from the same composition. A top-level target followed by position
only keeps the exact pre-WP8 code path, so existing scenes are
unchanged.

Hard errors: any of the three keys without `follow`; an unknown
`follow_space`; any of them with `ribbon_source = "emitter"` (that
ribbon emits no particles); `follow_space = "local"` with collisions
(colliders are world space), with `[[entity.emitter.sub_emitter]]`, or
on an emitter fed by another emitter's sub_emitter; a follow that
needs the composed transform (one of the keys, or a child target)
when the target or one of its parents is an `[[ik]]` joint or the
`[character]` player (those are moved at run time, not by tracks).

Limits: sub-emitter children spawn at the event position as before
(the follow keys only affect an emitter's own emission). Non-uniform
scale under a rotated parent is decomposed into scale / rotation /
translation, so shear is dropped. `describe_scene` lists the three
keys only on emitters that set one.

Example: `scenes/particles-follow-rotation.toml` (a spinning table, a
nozzle child, a world-space spray with `follow_rotation` and a
local-space halo) and `-off` (the keys removed: the spray always
leaves along world +X, the halo smears along the nozzle's path).

## Soft particles (WP8, `particles.soft`)

`[entity.emitter] soft_distance = d` (world units, default 0 = off)
fades a particle where it approaches opaque geometry behind it. For
each fragment the shader reads the depth prepass at that pixel, turns
both depths into view-space z, and multiplies the alpha by
`smoothstep(0, 1, (frag_z - scene_z) / d)`: full alpha when the
particle is `d` or more in front of the surface, zero where it touches
it. A billboard that sinks into the ground or crosses a wall therefore
melts into it instead of ending in a hard straight line.

What is reused:

- Bevy's depth prepass (`DepthPrepass` on the camera) and
  `bevy_pbr::prepass::utils::prepass_depth` +
  `view_transformations::depth_ndc_to_view_z`, read the way Bevy's own
  forward decal shader reads them (`decal/forward.wesl`, sample 0 when
  the camera is multisampled). `depth_ndc_to_view_z` has perspective
  and orthographic branches.
- The emitter keeps its `StandardMaterial`, wrapped in an
  `ExtendedMaterial` (`SoftParticleExt`, uniform = 1 / d). The fragment
  shader (`assets/shaders/director_soft_particle.wesl`) is Bevy's
  forward `pbr.wesl` path with one line added: alpha is multiplied
  before lighting, so Bevy's premultiply step fades `additive` emitters
  as well as `alpha` ones. `enable_prepass` and `enable_shadows` are
  off, like `ForwardDecalMaterialExt`.
- The curve is Godot's `BaseMaterial3D` proximity fade
  (`1 - smoothstep(scene_z + d, scene_z, frag_z)`, the same value);
  three.js soft particles use the same depth gap with a linear ramp.

The camera gets a `DepthPrepass` only when some emitter sets
`soft_distance > 0` (the same switch decals and occlusion culling
use), so every scene without the knob renders exactly as before.

Hard errors: `soft_distance` with `blend = "opaque"` (opaque particles
ignore alpha), negative or non-finite values, values above 1000.

Checked by rendering the example frame with the knob on and off: the
default MSAA 4x, `[aa] msaa = 0`, `[ao]`, `[reflections] ssr`, style
toon and flat, and an orthographic `[[camera]]` all show the soft
edge, so none of them is refused. Not checked: the web build (the
material is registered there but no browser run was made). Feedback
passes (`--passes`) replace the material with the pass material, as
for every other mesh.

Example: `scenes/particles-soft.toml` (large disc billboards rising
from the ground through a wall) and `-off` (the knob removed: hard
intersection lines).

## Particle textures and flipbooks (WP8, `particles.flipbook`)

Two new parts of `[entity.emitter]`:

- `texture = "<image path>"`: the particle texture comes from an
  image file instead of the generated `sprite` mask. The path resolves
  against the directory of the file that declares it (include
  fragments are rebased like material map paths), the image is decoded
  by the texture-map loader (same formats, largest edge 4096 px), used
  as sRGB colour with its own alpha, multiplied by the particle colour,
  and listed in the manifest's image inputs. `texture` with `sprite` is
  a hard error (sprite is the mask used when there is no texture).
- `flipbook = [columns, rows]` animates billboards through the cells
  of that texture as a sprite sheet:
  - Cells come from Bevy's `TextureAtlasLayout::from_grid`: numbered
    left to right, top to bottom, UV v = 0 at the top (Bevy's sprite
    atlas convention; Godot's `particles_anim_h_frames` /
    `particles_anim_v_frames` count the same way).
  - `flipbook_mode = "loop"` (default): cell = floor(age_s *
    `flipbook_fps`) mod cells. `"once"`: the same, held on the last
    cell. `"lifetime"`: cell = floor(age / lifetime * cells), held on
    the last cell, so each particle plays the whole sheet once over its
    own life (Godot 4 `ParticleProcessMaterial` with `anim_speed = 1`).
  - `flipbook_fps` is in sheet cells per second and is required for
    loop / once. The age in seconds uses the scene `fps`:
    `age_frames * fps_den * flipbook_fps / fps_num`, numerator first, so
    integer ratios (8 cells per second at 24 fps = one cell every 3
    frames) are exact.
  - The age is taken from the particle's exact birth time in frames
    (rate spawns are born at a fraction of their step) rather than the
    integrated age, so long-lived particles do not drift; 1e-6 of a
    cell is added before flooring so an exact boundary lands on the
    later cell on every host. The cell is a pure function of (frame,
    birth, lifetime): shards and strides show the same cells.

Hard errors: `flipbook` without `texture`; a grid edge outside 1..=64;
`[1, 1]`; a texture whose width / height is not a multiple of
columns / rows; `flipbook` on `render = "ribbon"`;
`flipbook_fps` / `flipbook_mode` without `flipbook`; loop / once
without `flipbook_fps`; `flipbook_fps` with `lifetime`; `flipbook_fps`
not in (0, 1000]; an unknown mode; a missing or undecodable image
(always on the web build, which has no filesystem).

Limits: the sampler is the default linear one, as for the generated
sprite masks, so a cell's edge texels blend a little with the
neighbouring cell when magnified (Bevy sprite atlases behave the same);
give cells a border if that matters. Ribbons may use `texture` (sampled
along the strip like the sprite mask) but not `flipbook`.

Example: `scenes/particles-flipbook.toml` uses the existing
`assets/textures/test-tiles.png` (64x64, four colours per row) as a
4x4 sheet: a burst whose particles turn red, yellow, blue every three
frames, and a continuous emitter in lifetime mode. `-off` removes the
flipbook keys, so every particle shows the whole sheet. No new image
was added.

Note on the soft-particle material plugin (WP8): the plugin that
registers the extended material is added to the render / run / web
App only when the scene sets `soft_distance` on some emitter.
Registering it in every App changed an equal-depth draw-order tie in
an unrelated scene (`level-two-file` frame 5: two coplanar cube faces,
487 pixels), the same class of effect as the build-identity pixel (a
dependency-list change reorders equal-depth draws of this crate's
materials, because their `TypeId` feeds a hash-set drain order in Bevy's
render-asset extraction). With the conditional registration every
existing scene renders byte-identical to master.

## Grading, exposure, lens distortion, sharpening (WP-B1, `grading.color`, `camera.exposure`, `post.lens-distortion`, `aa.sharpening`, `param.grading-lens`)

Four Bevy 0.20.1 components are exposed with Bevy's own field names,
units and defaults. Nothing is inserted unless the scene sets a key,
so every scene without these keys renders exactly as before (checked
against the full scene set, frame 0 and a late frame of each).

### Colour grading (`[color-grading]`)

```toml
[color-grading]
exposure = 0.5           # stops, before tonemapping
temperature = 0.03       # CIE xy white-point shift, + warmer
tint = -0.01             # + magenta, - green
hue = 0.0                # radians, normalised mod 2 pi
post_saturation = 0.9    # after the tonemapper; 0 = grey
midtones_range = [0.2, 0.7]

[color-grading.shadows]  # also .midtones, .highlights
saturation = 1.2         # defaults: saturation, contrast, gamma, gain 1; lift 0
lift = 0.03
```

What is reused: `bevy_render::view::ColorGrading` (`view/mod.rs`,
`ColorGradingGlobal` + three `ColorGradingSection`s) and its uniform
conversion (`ColorGradingUniform::from`, which turns temperature and
tint into an LMS white-balance matrix around D65 xy (0.31272,
0.32903)). It is a required component of `Camera3d`, so the engine
only overwrites the default. Bevy applies it inside `tone_mapping()`
(`bevy_core_pipeline/src/tonemapping/tonemapping.wesl`), for every
tonemapper.

Decisions:

- **Its own table**, not `[post]` keys: the knobs are many and
  sectioned, and the TOML sub-tables map one to one onto Bevy's
  struct.
- **The table implies `Hdr`.** On an LDR camera Bevy grades only
  in-shader in the PBR fragment shader; the toon and flat shaders
  never call `tone_mapping()`. With `Hdr` the fullscreen tonemapping
  node grades the whole image, so pbr, toon, flat and wire are graded
  alike.
- `tonemapping = "none"` with the table is a hard error: Bevy's node
  returns early for `Tonemapping::None` and only logs a warning.
- `hue` is normalised with `rem_euclid(2 pi)` because the shader's
  `%` truncates towards zero.
- The white point is checked with Bevy's own formula: the shifted xy
  must stay inside the chromaticity triangle (x > 0, y > 0,
  x + y < 1) and the LMS response must stay positive. Outside it the
  matrix is not a colour and the error names the rule.
- `enabled = false` turns the table off; together with any other key
  it is a hard error.

Animated grading. Bevy compiles a separate tonemapping pipeline for
three shader defs, chosen per frame from the values
(`prepare_view_tonemapping_pipelines`): `HUE_ROTATE` (hue != 0),
`WHITE_BALANCE` (temperature or tint != 0) and
`SECTIONAL_COLOR_GRADING` (any section value off its default). A
track that crosses one of these boundaries would compile a new
pipeline mid-shot; a frame rendered while it compiles skips
tonemapping, and a `--frame-range` shard would compile it at a
different frame. Every frame is therefore sampled at convert time and
a variant switch is a hard error naming the tracks. Start the track
just off the default (hue 0.01, saturation 0.999) instead.
`midtones_range` and `enabled` are frozen.

### Per-channel lift / gamma / gain (`[color-grading.channels]`, WP-J2)

```toml
[color-grading]

[color-grading.channels]
lift = [0.0, 0.015, 0.06]    # RGB output level of black, each [-0.5, 0.5], default 0
gamma = [1.0, 1.02, 1.05]    # RGB midtone power, each [0.1, 10], default 1
gain = [1.08, 1.0, 0.86]     # RGB output level of white, each [0, 4], default 1
```

Bevy 0.20.1's sections (`ColorGradingSection`: saturation, contrast,
gamma, gain, lift) are scalars applied to all three channels before
the tonemapper, so the shadows and the highlights cannot get
different tints (split toning, teal shadows / warm highlights). This
sub-table is the standard per-channel lift / gamma / gain, as in the
Nuke Grade node or a colourist's three wheels, in sRGB-encoded display
space after the tonemapper:

```
e  = srgb_encode(c)                     per channel, c the tonemapped value
g  = max((gain - lift) * e + lift, 0)   black -> lift, white -> gain
c' = srgb_decode(g ^ (1 / gamma))
```

So `lift` is all of the change at black and none at white (tints and
lifts the shadows; a grey lift raises crushed blacks), `gain` is all of
it at white and none at black (tints the highlights), `gamma` bends the
middle. No LUT files and no presets.

Implementation: `src/channel_grade.rs` + `src/shaders/director_channel_grade.wesl`,
a fullscreen pass in `Core3dSystems::PostProcess` after Bevy's
`tonemapping` and before FXAA / SMAA / the upscaling blit, using the
`post_process_write()` ping-pong with a cleared destination (the
auto-exposure apply pattern of `post.rs`, which does not trip the
sky-crush the grain pass documents). Film grain and the post shader
patch sample the main texture after the blit, so they see the graded
frame. The plugin is added only for scenes with the sub-table.

Rules: the sub-table lives under `[color-grading]` (which implies
`Hdr`; with no other key Bevy's own grading stays neutral). Hard
errors: all three left at identity (the table would do nothing),
any value out of range (names the key and channel), arrays not of
exactly 3 values, unknown keys, `enabled = false` with the sub-table,
`transparent_background` with a non-zero lift. As for the whole table:
exr output and `tonemapping = "none"` are refused. Not animatable.
All styles. Example: `scenes/color-grading-channels.toml` vs
`-off` (mean abs diff 8.59 on 0-255, cooler shadows, warmer
highlights); negatives `color-grading-channels-identity-neg`,
`-range-neg`. Registry: `grading.channels`.

### Camera exposure (`[[camera]] ev100` or the physical form)

```toml
[[camera]]
ev100 = 11.0                # Bevy Exposure; higher = darker
# or, not both:
# aperture_f_stops = 4.0    # Bevy PhysicalCameraParameters
# shutter_speed_s = 0.008
# sensitivity_iso = 100.0
```

What is reused: `bevy_camera::Exposure` (`camera.rs`, default
`EV100_BLENDER` 9.7, a required component of `Camera3d`) and
`PhysicalCameraParameters` with `Exposure::from_physical_camera`
(ev100 = log2(N^2 x 100 / (t x S))). `PhysicalCameraParameters` is a
plain struct in Bevy 0.20.1, not a component; the engine computes the
ev100 from it per frame. Unset physical fields take Bevy's defaults
(f/1, 1/125 s, ISO 100).

Decisions:

- Both forms on one camera, static or animated, is a hard error.
- With `[dof]`, a physical camera's `aperture_f_stops` is written to
  `DepthOfField.aperture_f_stops` every frame (Bevy uses the same
  f-number for exposure and the circle of confusion), so an explicit
  `[dof] aperture_f_stops` or a `dof.aperture_f_stops` track is then a
  hard error. The shutter does NOT drive `[motion-blur]`: Bevy's
  motion blur takes a shutter angle, and coupling them would change
  existing motion-blur scenes.
- The engine's own auto exposure (`[post] auto_exposure`) is a
  separate pass and keeps working on top.
- Toon and flat read `view.exposure` only in their scene light loop
  (lights, ambient, fog inscatter), so an exposure knob switches the
  loop on (`lights = "key"` with it is a hard error). `wire` has no
  lighting and refuses it. The sky is not scaled in any style.

### Lens distortion (`[post] lens_distortion_*`)

`lens_distortion_intensity` (the switch; > 0 barrel, < 0 pincushion),
`lens_distortion_scale` (> 0, default 1; > 1 zooms in to crop the
stretched edges), `lens_distortion_multiplier` ([x, y], default
[1, 1]), `lens_distortion_center` (UV, default [0.5, 0.5]),
`lens_distortion_edge_curvature` (default 0). Bevy's
`bevy_post_process::effect_stack::LensDistortion`
(`effect_stack/lens_distortion.rs` + `.wesl`) runs in the effect
stack before tonemapping. Bevy's own default intensity is 0.5; here
the component exists only when the key is set, so the default is off.
A static intensity of exactly 0 means off; 0 < |intensity| <= 1e-4
is a hard error (Bevy skips the extract there). An animated intensity may cross 0: the effect-stack pipeline
is prepared for every camera, so the frames near 0 render undistorted
without a pipeline switch. Sub-keys without the intensity are a hard
error. `multiplier` and `center` are frozen.

### Sharpening (`[aa] sharpening_strength`)

`sharpening_strength` in (0, 1] and `sharpening_denoise` (bool) are
Bevy's `ContrastAdaptiveSharpening` (`bevy_anti_alias/src/
contrast_adaptive_sharpening/mod.rs`), run after FXAA / SMAA. Bevy's
default strength is 0.6 and it clamps to [0, 1]; here values outside
(0, 1] are hard errors. `sharpening_strength = 0` means off (the same
as leaving it out). `sharpening_denoise` without a strength is a hard
error. Bevy specializes the pipeline when the uniform is added and
skips the extract at strength 0, so an animated strength must stay
> 0 at every frame.

### Interplay

- Transparent background: lens distortion (it moves pixels without
  moving alpha), sharpening and a grading that lifts black (any
  section lift != 0 or contrast != 1, static or animated) are hard
  errors. Other grading keeps the straight-alpha output.
- exr: grading and sharpening are hard errors (see the output format
  section); lens distortion is allowed.

Animatable params: `color-grading.exposure`, `.temperature`, `.tint`,
`.hue`, `.post_saturation`, `color-grading.<shadows|midtones|
highlights>.<saturation|contrast|gamma|gain|lift>`, `camera[.<name>].
ev100`, `.aperture_f_stops`, `.shutter_speed_s`, `.sensitivity_iso`,
`post.lens_distortion_intensity`, `_scale`, `_edge_curvature`,
`aa.sharpening_strength`.

Examples: `scenes/color-grading.toml`, `scenes/camera-exposure.toml`,
`scenes/post-lens-distortion.toml`, `scenes/aa-sharpening.toml`,
`scenes/param-grading.toml` (24 frames: grading exposure 0 -> 1,
midtones desaturate, hue turns, ev100 9.7 -> 11, lens barrel ->
pincushion, sharpening 0.2 -> 1.0).

## Lights and sky (WP-B3: `light.rect`, `shadows.contact`, `light.soft-shadows`, `shadows.filter`, `sky.skybox`, `sky.atmosphere`)

Everything in this section is Bevy 0.20.1 as shipped. The engine only
exposes it: no new crate, no change to `vendor/bevy_pbr`. Every knob
defaults to off. A scene that sets none of them renders byte-identical
to the engine before WP-B3 (full identity check, 220 scenes). The two
new cargo features are compile-time only; see "Area lights" and "Soft
shadows". Nothing new is registered for a scene that does not use the
knob. The one new system, the frame-count pin for contact shadows, is
added only when `[shadows] contact = true`.

One sky per scene: `[environment]` (when combined with a skybox or
atmosphere), `[sky]`, `[skybox]` and `[atmosphere]` each paint the
background. Setting any two of them is a hard error that names both.
Transparent output (`[output] transparent_background`) refuses
`[skybox]` and `[atmosphere]`, because both are an opaque background.

### Area lights

`[[light]] kind = "rect"` spawns Bevy's `RectLight`
(`bevy_light-0.20.1/src/rect_light.rs:21`): a one-sided rectangle in
its local XY plane that emits toward its local -Z. Keys:

- `position` and `direction` are required. The direction is the way
  the lit face points; the rotation is the minimal arc from -Z, the
  same as for spot lights.
- `width` and `height` are in metres, > 0, and default to 1.0.
- `intensity` is in lumens, finite and >= 0.
- `color` and `range` work as on point lights.

Rules:

- pbr only. The toon and flat light loop walks point, spot and
  directional lights only, and Bevy's area-light term lives in the PBR
  lighting function.
- Bevy has no rect-light shadow maps ("Shadow maps are currently
  unsupported", in the struct docs). So `shadows`, `volumetric`, a
  cookie, `contact_shadows`, `soft_shadows`, the cone keys and the
  many-lights keys other than `color` and `range` are hard errors on a
  rect light.
- `width` and `height` on any other kind are a hard error.

A rect light counts toward the clustered-light total like a point or
spot light.

The cargo feature `area_light_luts` embeds Bevy's LTC lookup tables
(`bevy_pbr/src/ltc`). Without it, bevy_pbr warns and drops every rect
light at extract (`render/light.rs:902`). The feature adds the
`AREA_LIGHT_LUTS` shader def and two view bindings to every mesh
pipeline. In place of the placeholder image it adds the real LUT image
at the same point, so asset ids do not shift. The identity run of a
binary with only the two new features (no WP-B3 code) rendered all
220 scenes byte-identical to master.

Param tracks: `light.<name>.width` and `light.<name>.height`, along
with intensity, color, position, direction and range.

Example: `scenes/rect-light.toml`. A 3 m x 0.6 m panel above a small
set; its `width` is animated from 0.4 m to 3 m. The control is
`rect-light-off.toml`.

### Contact shadows

Bevy's `ContactShadows` (`vendor/bevy_pbr/src/contact_shadows.rs:37`)
is a camera component. It ray-marches the depth prepass from each
shaded pixel toward the light, over a short distance. It is enabled
per light (`contact_shadows_enabled` on point, spot and directional
lights).

- `[shadows] contact = true` puts the component on the camera, which
  needs the depth prepass, so the prepass is added too.
- `contact_steps` (1..=128, default 16), `contact_thickness` (metres,
  > 0, default 0.1) and `contact_length` (metres, > 0, default 0.3)
  are Bevy's three fields with Bevy's defaults.
- `[[light]] contact_shadows = true` (point, spot, directional) opts a
  light in.

Hard errors:

- the switch without any opted-in light;
- an opted-in light without the switch;
- the knobs without the switch;
- an empty `[shadows]` table;
- any style other than pbr. Contact shadows are called only from
  `pbr_functions::apply_pbr_lighting`; the toon and flat shaders never
  call them.

Determinism: the march start is jittered with
`interleaved_gradient_noise(frag_coord, globals.frame_count)`
(`render/pbr_functions.wesl:289`, the non-blue-noise branch). Bevy's
`FrameCount` grows with every update, pre-roll included, so a
`--frame-range` shard would see different counts than the full render.
For contact scenes only, `headless.rs` adds `pin_frame_count` in `Last`
after `bevy::diagnostic::update_frame_count`, which holds the count at
0. Measured: `contact-shadows` frames 5..8 rendered as a shard are
byte-identical to the same frames of the full render.

Look: the jitter is meant to be averaged by TAA, which this engine
never enables because TAA needs the previous frame. Without it the
contact shadows are dithered: a stipple pattern in the wedges where
objects meet the ground. Faces lit at grazing angles also show stipple
self-shadowing, because the ray starts on the surface itself.
`contact_thickness` changes how much. The march length stays short
(Bevy's default 0.3 m), so the effect is small: in the example, 0.9 %
of pixels differ at frame 0 and 1.6 % at frame 11, with a mean
absolute difference of 0.39 and 0.67. Param tracks:
`shadows.contact_thickness` and `shadows.contact_length`.
`contact_steps` is a loop bound and stays static.

Example: `scenes/contact-shadows.toml`. The directional light has no
shadow map, so the only shadows are contact shadows; `contact_length`
is animated from 0.1 m to 0.8 m. The control is
`contact-shadows-off.toml`.

### Soft shadows

The cargo feature `experimental_pbr_pcss` compiles Bevy's
percentage-closer soft shadows: `sample_shadow_map_pcss` and
`sample_shadow_cubemap_pcss` in `render/shadow_sampling.wesl`, and the
`PCSS_SAMPLERS_AVAILABLE` def.

- Point and spot lights: `soft_shadows = true` sets
  `soft_shadows_enabled`. Bevy sizes the penumbra by the light
  `radius`, so `radius > 0` is required on the same light.
- Directional lights: `soft_shadow_size = <light size>` (> 0) sets
  `DirectionalLight::soft_shadow_size`. It needs `shadows = true`.
  `soft_shadows` on a directional light is a hard error that names
  `soft_shadow_size`.
- A point light whose shadow map the `[lighting]` shadow budget took
  away cannot have `soft_shadows`.

Bevy's non-temporal PCSS path rotates its samples by
`select(1u, frame_count, temporal)`, so it is constant per pixel. No
frame-count pin is needed.

What it looks like on lavapipe:

- Spot light (radius 1.0, in the example): the shadow starts hard at
  the caster's base and its edge blurs with distance. The effect is
  real but modest: 0.58 % of pixels differ from the control, mean
  absolute difference 0.015, maximum per-channel difference 39.
- Directional light: at scene scale (a 12 m set) Bevy 0.20.1's
  directional PCSS barely changes anything. The blocker distance is a
  fraction of the cascade's depth range, so the computed blur clamps
  to Bevy's 0.5-texel minimum. With sizes around 10 and more, the
  blocker search runs past the cascade and leaves noisy patches; at 50
  and above it found no blockers and fell back to hard shadows. The
  knob is exposed because it is Bevy's, but expect a weak effect.
  Bevy's own `pcss` example uses size 10 on a 60 m scene with a
  higher depth bias.
- Point light (`soft-shadows-point.toml`, radius 0.8, the bulb moves
  over 12 frames): Bevy's cubemap PCSS softens the shadow edges, and
  only the edges change. Against the control, 0.17 % of pixels differ
  at frame 0 and 0.28 % at frame 11, with a maximum
  per-channel difference of 69. Every changed pixel above 10 levels lies on a
  shadow edge. Rendered twice identical; `--frame-range 5 8` equals
  the full render. Flat: 0.16 % of pixels. Toon: always refused for
  point and spot lights, because `radius` (which soft shadows need)
  turns the toon light loop on.

Toon and flat: PCSS runs inside Bevy's `shadows::fetch_*_shadow`,
which both custom shaders call.

- Flat: works. Spot-light PCSS changed 1 252 pixels against the
  control.
- Toon, key-light path: works, because it mixes the shadow factor into
  the shadow colour and keeps the gradient. `soft-shadows-toon.toml`
  differs from its control in 0.98 % of pixels.
- Toon, light loop (a spot light, a cookie, `lights = "scene"` and so
  on): the summed light is quantised into cel bands, and the penumbra
  collapses into the same band edge. Measured: 53 changed pixels in a
  640x360 frame. So soft keys and `[shadows] filter` are a hard error
  in toon whenever the light loop is on, and the error names the
  loop's trigger.
- Wire: refused.

Param track: `light.<name>.soft_shadow_size`, which needs a static
`soft_shadow_size` so the PCSS path is compiled. Example:
`scenes/soft-shadows.toml`; the control is `soft-shadows-off.toml`.

### Shadow filter

`[shadows] filter = "hardware_2x2" | "gaussian"` sets Bevy's camera
`ShadowFilteringMethod` (`bevy_light-0.20.1/src/lib.rs:291`). The
default is Bevy's default, Gaussian (Castano '13); hardware_2x2 is a
single hardware PCF tap. `"temporal"` is a hard error: it rotates
the sample pattern every frame and relies on TAA to average it.

The method is part of the mesh view key, so it applies in pbr, toon
and flat. In toon it is refused under the light loop, as above.
Measured: `shadow-filter` against `soft-shadows-off` differs in 0.62 %
of pixels (the shadow edges). Toon key path: 1 321 pixels.

### Skybox

`[skybox]` loads an image into a cubemap and puts Bevy's `Skybox`
(`bevy_light-0.20.1/src/probe.rs:235`) on the camera. Bevy has no
equirect-to-cubemap conversion, so the engine builds the cubemap at
parse time (`lights_sky::build_sky_cubemap`). It reads PNG, JPEG,
Radiance HDR or OpenEXR through `image`, converts to f32, samples
bilinearly, and stores six Rgba16Float faces.

- `layout = "equirect"` (default): a 2:1 panorama. The centre column
  looks down world -Z, +X is to the right and the top row is straight
  up; this is the same convention as the engine's equirect cookies.
  `face_size` is a power of two in 16..=2048. It defaults to the
  largest power of two <= width / 4, at most 1024.
- `layout = "stack"`: six square faces stacked vertically, +X, -X, +Y,
  -Y, +Z, -Z, as in Bevy's own skybox example images.
- `color_space`: `"srgb"` or `"linear"`. The default is linear for
  .hdr and .exr, srgb otherwise.
- `brightness` (cd/m², default 1000) and `rotation` (Euler XYZ
  degrees) are Bevy's fields. Bevy samples the cubemap at
  `ray * (1, 1, -1)`, so the engine stores world -Z in the +Z layer.
  A unit test checks that the image's +X, -X and +Z markers land on
  the right faces.
- `environment_light = true` (pbr only) adds Bevy's
  `GeneratedEnvironmentMapLight` (`probe.rs:269`), which filters the
  same cubemap on the GPU into diffuse and specular maps. It needs a
  power-of-two face. `environment_intensity` defaults to
  `brightness`. The engine sets the same rotation on both components,
  and the two stay aligned.

The image is hashed into the manifest like every other scene image.
Image size limit: 4096 x 2048 texels.

Param tracks:

- `skybox.brightness`;
- `skybox.rotation` (vec3 degrees);
- `skybox.environment_intensity`.

Bevy copies intensity and rotation from `GeneratedEnvironmentMapLight`
into the `EnvironmentMapLight` it inserts only once
(`light_probe/generate.rs:921`). The track writes both components, so
the reflections turn with the sky. This was verified on the example:
the chrome sphere's reflected markers move with the rotation. Shard
frames 5..8 are byte-identical to the full render.

Styles: the skybox draws in pbr, toon and flat. `environment_light` is
refused outside pbr, since the toon and flat shaders never sample
environment maps. Wire is refused.

Examples:

- `scenes/skybox.toml`: the test equirect `test-sky-equirect.png`, a
  chrome sphere and a matte sphere, with a 90-degree rotation track.
  Its control is `skybox-off.toml`.
- `scenes/skybox-toon.toml`: the stack layout (`test-sky-stack.png`)
  in toon.

### Atmosphere

`[atmosphere]` adds Bevy's `Atmosphere`
(`bevy_light-0.20.1/src/atmosphere.rs:37`; the `AtmospherePlugin` is
already in `PbrPlugin`) together with `AtmosphereSettings`
(`vendor/bevy_pbr/src/atmosphere/mod.rs:297`) on the camera.

- `inner_radius` and `outer_radius`: the planet geometry, in metres.
  The defaults are Earth's.
- `ground_albedo`: linear RGB, each channel in [0, 1].
- `density`: `ScatteringMedium::earth(256, 256)` with
  `with_density_multiplier`.
- `rendering = "lut" | "raymarched"`.
- `sky_samples`: 1..=256.
- `aerial_view_max_distance`.
- On a directional light, `sun_disk_angle` (degrees, [0, 10]) and
  `sun_disk_intensity` (>= 0) set Bevy's `SunDisk`. The defaults are
  0.533 degrees and 1.0, and the keys need `[atmosphere]`.

The sky is lit by the scene's directional lights, so `[atmosphere]`
without one is a hard error.

Background: Bevy composites the sky as
`inscattering * exposure + transmittance * background`
(`atmosphere/render_sky.wesl`). The background is what lies beyond
the atmosphere, so an `[atmosphere]` scene sets the clear colour to
black. With the style's grey-blue clear colour behind it, the sky
picked up a tint that does not follow the camera exposure: one stop
of `ev100` scaled the sky by only 1.94 to 1.97 instead of 2.0, measured
in EXR. With black, it scales by exactly 2.0.

`environment_light = true` (pbr only) adds
`AtmosphereEnvironmentMapLight`; `environment_intensity` and
`environment_size` (a power of two, 16..=512) are Bevy's fields.

Frame purity: Bevy 0.20.1 runs the environment-map filter
(`light_probe/generate.rs`: Render-schedule systems ordered before
`RenderSystems::Render`) before the render-graph pass that draws the
atmosphere into the source cubemap
(`atmosphere/environment.rs:283`). The light the objects receive is
therefore always the previous frame's sky. Measured with a sun track:
shard frame 5 differed from the full render's frame 5 (74 247 pixels),
while frames 6..8 matched. A camera-position track did the same (131
pixels). Without the environment light the same sun track is
shard-exact. So `environment_light = true` is a hard error alongside:

- a param track on a directional light;
- an `atmosphere.ground_albedo` track;
- a `camera_position` track;
- several cameras or `[[cut]]`s.

The error explains the one-frame lag. A static scene is unaffected,
because the previous frame's sky is the same sky.

Next to `environment_light = true`, these tracks were rendered (12
frames, twice, and as a `--frame-range 5 8` shard) and are allowed:

- a `camera_look_at` track (camera rotation);
- `camera.ev100`;
- `camera.fov`;
- an entity translation;
- a point light's intensity.

All were shard-exact, and in each the track visibly changed the frame
(5 % to 99.8 % of pixels between frames 0 and 11). The environment
cubemap is world-aligned and rendered from the camera position;
exposure is applied when it is sampled; and Bevy's atmosphere reads
only directional lights. Spot and rect light tracks were not rendered.
They are allowed on the same reasoning as point lights, but that is
inferred, not measured.

Styles: the sky draws in pbr, toon and flat; wire is refused. Toon's
tonemapping makes the sky paler.

Param track: `atmosphere.ground_albedo`. The planet radii, the medium,
the rendering method, the sample count and the environment-light keys
are frozen, because they are built at spawn. Sun animation goes
through the light itself: `light.<name>.direction`, intensity, color
and `sun_disk_*`.

Examples:

- `scenes/atmosphere.toml`: a sun track from 30 degrees down to about
  4 degrees. The sky turns from blue to a horizon glow and the sun
  disk enters the frame. Its control is `atmosphere-off.toml`.
- `scenes/atmosphere-env.toml`: static, with the environment light.
  The white sphere takes the sky's colour; against the same file
  without `environment_light`, 34.8 % of pixels differ (mean absolute
  difference 6.1).

### With exposure, grading, lens distortion and EXR (WP-B1)

All of these combine, and none needs a refusal. Each combination
below was rendered on lavapipe:

- Camera exposure (`ev100`, or the physical aperture / shutter / ISO
  form) scales the rect light, the skybox, the atmosphere sky and both
  environment lights. Bevy multiplies `Skybox::brightness` by the
  camera exposure (`bevy_core_pipeline` `skybox/mod.rs:79`) and the
  atmosphere's inscattering by `view.exposure` (`render_sky.wesl:72`),
  and the PBR lighting applies it to direct and environment light.
  Measured in EXR: `ev100 = 8.7` against the default 9.7 gives a
  linear ratio of exactly 2.0000 at the 5th, 50th and 95th
  percentiles of rect-light, skybox, atmosphere and atmosphere-env
  frames. So `[skybox] brightness` is in cd/m², exposed like any other
  light. Unlike the plain clear colour (see WP-B1 "Exposure scales
  light, not the sky colour"), a skybox or atmosphere sky follows the
  exposure. The physical form (f/4, 1/125 s, ISO 100, ev100 10.97)
  darkens all four as expected.
- Inside an atmosphere-env scene, `camera.ev100` and skybox tracks
  (`brightness`, `environment_intensity`, `rotation`) are
  shard-exact.
- `[color-grading]` (temperature, post_saturation, shadows lift) and
  `[post] lens_distortion_intensity = 0.6` over a skybox and over an
  atmosphere render, and change the frame (grading: 100 % of pixels;
  lens: 82 to 87 %).
- `[output] format = "exr"` renders with a skybox, an atmosphere, an
  atmosphere environment light and a rect light; the frames are
  scene-linear, as above.

### Frame-count pin (contact shadows) and the other frame-count readers

A contact-shadow scene holds Bevy's `FrameCount` at 0. These are all
the readers in this build.

Shaders (`globals.frame_count`):

- contact shadows (`pbr_functions.wesl`);
- SSAO (`ssao.wesl:43`, noise layer);
- SSR (`ssr.wesl:202/215`, PCG fallback noise);
- motion blur (`motion_blur.wesl:66`, sample jitter);
- volumetric fog (`volumetric_fog.wesl:214`, ray jitter);
- transmission (`transmission.wesl:118/125`);
- temporal PCSS (refused).

Bevy Rust:

- the mesh preprocess timestamp (`mesh_preprocess.wesl:243`, which
  decides whether a mesh's previous transform is read, for motion
  vectors);
- the double-buffered prepass textures (`core_3d/mod.rs:1025`, only
  with `DepthPrepassDoubleBuffer` / `DeferredPrepassDoubleBuffer`,
  which nothing in the engine adds);
- TAA and DLSS (never enabled).

The engine itself has no other reader. Film grain and particles use
the engine's frame index, and auto-exposure meters each frame.

WP-G: outside contact-shadow scenes the count is NOT pinned (that
would move every existing transmission, SSR and motion-blur frame).
Instead, on strided and `--frame-range` renders only, a `Last`
system (`drive_frame_count`, after Bevy's `update_frame_count`) sets
`FrameCount = (count on the update capture armed) + scene frame`.
A full render advances the count by one per frame from that update
on, so the rule is the identity there and full renders do not even
get the system; the pre-roll is the same length in every kind of
render, so the arming count is the same, and frame N of a shard or
a preview gets the count the full render's frame N has. Measured
(lavapipe): `scenes/acceptance/s5-action-ring.toml` stride 6
(frames 0, 6, 12) equals the full render.

Each feature was checked by adding contact shadows to its existing
example scene (c1) and comparing with the same scene without them
(c0). Results:

| Feature | Result |
|---|---|
| film grain | c1 is byte-identical to c0: the grain still changes every frame (98.6 % of pixels from frame 5 to 6). |
| SSAO | byte-identical; the frame-to-frame change is unchanged. |
| auto-exposure | byte-identical. |
| volumetric fog | byte-identical. |
| particles | still animate; the frame-to-frame change is the same. |
| glass / transmission | renders; differs from c0 only in 0.8 % of pixels. |
| motion blur | the blur is intact: blur against no-blur is 34.30 % of pixels with the pin and 34.34 % without. Only the sample-jitter pattern differs. Shards (measured before WP-G): frames 6..8 match, frame 5 does not, because a shard's first frame had no previous frame. Without the pin, frames 5..8 all differed. WP-G removed both causes (prelude frame + driven `FrameCount`, see Motion blur). |
| SSR | with the pin, the noise stops changing between frames, and a shard matches the full render. Without the pin, a static SSR scene flickers between frames (4.7 % of pixels) and a shard does not match. |

Every variant rendered twice identical. The pin breaks no feature, so
it stays scoped to contact-shadow scenes.

### Proof

All of the following was run on lavapipe, release binary:

- Every scene above was rendered twice with identical frames.
- `--frame-range 5 8` was byte-identical to the full render for
  `rect-light`, `contact-shadows`, `skybox`, `atmosphere` and
  `soft-shadows-point`.
- The full identity run over the existing scenes was compared with
  the master results; see the WP-B3 report.

## StandardMaterial scalars (WP-B2, `material.clearcoat`, `material.clearcoat-map`, `material.anisotropy`, `material.specular`, `material.emissive`, `material.flags`, `material.param-tracks`, `gltf.material-extensions`, `gltf.material-override`)

WP-B2 exposes the `StandardMaterial` fields Bevy 0.20.1 already
renders (`vendor/bevy_pbr/src/pbr_material.rs`) under their Bevy
names, on `[entity.material]` of shape entities (pbr only). No
shading model is implemented here: every key is copied onto the
field of the same name. Absent keys leave Bevy's own default, so a
scene without them renders byte-identical to the build before WP-B2.

| key | Bevy field | range | default |
|---|---|---|---|
| `clearcoat` | `clearcoat` | 0..=1 | 0 (no layer) |
| `clearcoat_perceptual_roughness` | same | 0..=1 | 0.5 |
| `anisotropy_strength` | same | 0..=1 | 0 |
| `anisotropy_rotation` | same | RADIANS, -2π..=2π | 0 |
| `emissive = [r, g, b]` | `emissive` (`LinearRgba`) | LINEAR RGB, each 0..=100000 | black |
| `emissive_exposure_weight` | same | 0..=1 | 0 |
| `reflectance` | same | 0..=1 (0.5 = F0 4%) | 0.5 |
| `specular_tint = [r, g, b]` | same | sRGB 0..=255 | white |
| `double_sided` | same | bool | false |
| `cull_mode` | `cull_mode` | `"back"` / `"front"` / `"none"` | `"back"` |
| `unlit` | same | bool | false |
| `fog_enabled` | same | bool | true |

Clear-coat maps (`[entity.material.maps.<slot>]`, path or pattern):
`clearcoat` (Bevy `clearcoat_texture`, red channel, multiplies
`clearcoat`), `clearcoat_roughness` (`clearcoat_roughness_texture`,
green channel), `clearcoat_normal` (`clearcoat_normal_texture`,
tangent-space normal map; tangents are generated like for `normal`).
With a clear-coat map and no `clearcoat` key the scalar is 1.0 (the
map then is the coat).

### Rules (each a hard error naming the rule)

- Out of range, non-finite, unknown `cull_mode`.
- Partner keys need their layer: `clearcoat_perceptual_roughness` or a
  clear-coat map without `clearcoat > 0` (or a `maps.clearcoat`), and
  `anisotropy_rotation` without `anisotropy_strength > 0`, are inert.
- `emissive_exposure_weight` without emission (`emissive` > 0 or an
  emissive map) is inert; `emissive` together with an emissive map is
  a contradiction (the map already sets the emissive colour).
- `double_sided = true` with back-face culling (the default): Bevy's
  `double_sided` only flips the normal of back faces, which are
  culled — use `cull_mode = "none"` with it.
- `reflectance` / `specular_tint` on `metalness = 1` without a
  metallic map (the dielectric specular term is zero there).
- `unlit = true` with any shading key (roughness, metalness, maps
  other than base colour, clear coat, anisotropy, transmission, ...):
  an unlit material ignores them.
- toon / flat: every key above is refused (the toon / flat materials
  copy base colour and emissive only, `style::material_from_standard`).

### Cargo features (one at a time, full identity run each)

| Bevy feature | what it compiles in | 225 existing scenes | shipped |
|---|---|---|---|
| `pbr_multi_layer_material_textures` | clear-coat texture slots, glTF clear-coat textures | 225/225 byte-identical | yes |
| `pbr_anisotropy_texture` | anisotropy texture + THE SCALAR PATH (see below) | 225/225 byte-identical | yes |
| `pbr_specular_textures` | specular / specular tint textures (glTF) | 225/225 byte-identical | yes |
| `pbr_transmission_textures` | transmission / thickness / diffuse transmission textures (glTF) | 225/225 byte-identical | yes |

Anisotropy needs `pbr_anisotropy_texture` even without a texture:
`pbr_fragment.wesl` applies the anisotropy only under
`PBR_ANISOTROPY_TEXTURE_SUPPORTED && VERTEX_TANGENTS &&
STANDARD_MATERIAL_ANISOTROPY`; without the feature a material with
`anisotropy_strength > 0` took the anisotropic lighting path with no
direction and rendered as a blown-out white sphere (verified by
render). Shapes with anisotropy get generated tangents.

### With the WP-B3 lights and sky

Checked by render (one frame each, twice byte-identical): a clear-coat
sphere and an anisotropic metal sphere under a `kind = "rect"` light,
under `[skybox] environment_light = true` and under `[atmosphere]
environment_light = true`. The clear coat reflects the rect panel as a
second, sharp highlight and picks up the sky reflection from both
environment lights; the anisotropic sphere shows a stretched sky
reflection band under both environment lights. Documented limit, read
in `pbr_lighting.wesl` `rect_light`: Bevy 0.20.1's rect lights
integrate a linearly transformed cosine for the base layer and the
clear coat but ignore anisotropy, so a rect light's highlight on an
anisotropic material stays isotropic (point, spot, directional and
environment lights do stretch it).

### Skipped fields (why)

`alpha_mode` and `depth_bias` (exposed since WP-B4, see
`material.alpha-mode`),
`lightmap_exposure` (no lightmaps), `opaque_render_method` /
`deferred_lighting_pass_id` (forward renderer only), `*_channel`
(shapes carry UV0 only), `flip_normal_map_y` (already `maps.normal
flip_y`), `uv_transform` (already `uv_*` on maps), the anisotropy,
specular and transmission texture slots on shapes (the anisotropy map
is direction-encoded and the specular / diffuse-transmission maps use
the ALPHA channel, which the pattern baker does not produce; not
wired this round — glTF files that carry them do load).

### Param tracks

`entity.<name>.material.clearcoat | clearcoat_perceptual_roughness |
anisotropy_strength | anisotropy_rotation | emissive |
emissive_exposure_weight | reflectance | specular_tint`. The layer
switches are pipeline keys (`CLEARCOAT`, `ANISOTROPY` bits of the
material key), so a track never turns a layer on or off: a clear-coat
track needs a static layer, `clearcoat` and `anisotropy_strength`
tracks must stay in (0, 1] on every frame, an `emissive_exposure_weight`
track needs static emission, `emissive` is refused with an emissive
map, `reflectance` / `specular_tint` on pure metal. Frozen (listed in
`director schema --animatable`): `cull_mode` (pipeline), `unlit`
(rules checked once), `double_sided` and `fog_enabled` (uniform flags,
not wired this round).

### glTF models

Bevy 0.20.1's loader (`bevy_gltf` `loader/mod.rs`, `loader/extensions/`,
`vendor/bevy_pbr/src/gltf.rs`) maps these material extensions onto
`StandardMaterial`, and a model may now use them:
`KHR_materials_anisotropy` (strength, rotation, texture),
`KHR_materials_clearcoat` (factors, textures),
`KHR_materials_emissive_strength` (multiplies `emissive`),
`KHR_materials_ior`, `KHR_materials_specular` (`specularFactor` x 0.5
-> `reflectance`, `specularColorFactor` -> `specular_tint`, textures),
`KHR_materials_transmission` and `KHR_materials_volume` (factors and
textures). All four `pbr_*` texture features are on, so every texture
field of these extensions is read. Every other entry
in `extensionsUsed` stays a hard error naming it (for example
`KHR_texture_transform`, `KHR_materials_sheen`, `KHR_materials_iridescence`,
`KHR_materials_variants`, `KHR_xmp`). The allow-list keeps a per-field
feature gate (empty today): should one of the four features be turned
off, a file using a texture it gates becomes a hard error naming the
material, the field and the feature instead of losing the texture. Anisotropy on a primitive with
no tangents (no `TANGENT`, no normal texture, so the loader generates
none) is a hard error naming the primitive. A model with
`transmissionFactor > 0` makes the camera get `ScreenSpaceTransmission`
like a transmissive shape. In toon / flat only
`KHR_materials_emissive_strength` is allowed: the re-materialing keeps
base colour and emission, so any other extension would be dropped
silently.

`[entity.material]` on a model takes `base_color`,
`base_color_texture`, `roughness`, `metalness`,
`metallic_roughness_texture` (WP-I1, owner-approved; pbr, toon, flat
as below), `clearcoat`, `clearcoat_perceptual_roughness`,
`anisotropy_strength`, `anisotropy_rotation`, `emissive_exposure_weight`,
`reflectance`, `specular_tint`, `unlit`, `fog_enabled` (pbr only) and
`per_material`. After the load gate, a separate system
(`apply_gltf_material_overrides`, `src/gltf_spike.rs`) clones each
distinct source `StandardMaterial` once per model root, applies the
keys and swaps the mesh handles; the frame clock stays frozen until
every mesh carries its override, so frame 0 already shows it. Only
materials the glTF loader made are touched (their asset label,
`Material<i>/std` or `DefaultMaterial/std`, `bevy_gltf` `label.rs:78-85`);
shapes attached to the model's joints keep their own material.

**Base colour, roughness, metalness (WP-I1).** No key = the model is
unchanged (the clone is not even made). The values are Bevy's material
FACTORS, and they REPLACE the file's factors (`baseColorFactor`,
`roughnessFactor`, `metallicFactor`):

```toml
[entity.material]
base_color = [70, 74, 82]        # sRGB 0..=255, replaces baseColorFactor.rgb (alpha kept)
roughness = 0.35                 # 0..=1, replaces roughnessFactor
metalness = 1.0                  # 0..=1, replaces metallicFactor
base_color_texture = "drop"      # keep (default) | drop
metallic_roughness_texture = "drop"  # keep (default) | drop

[entity.material.per_material."green rough"]   # a glTF material name ...
base_color = [200, 40, 30]
[entity.material.per_material."#2"]            # ... or "#<index>"
roughness = 0.1
```

* **Textures (Bevy's rule, stated honestly):** Bevy MULTIPLIES
  `base_color` by the base-colour texture
  (`vendor/bevy_pbr/src/render/pbr_fragment.wesl:208-210`) and
  `perceptual_roughness` / `metallic` by the metallic-roughness
  texture's G / B channels (`:337-369`). So with the default `keep`, the
  override tints / scales the texture (a white factor shows the texture
  as authored, a dark one darkens it). `base_color_texture = "drop"`
  removes the base-colour texture from the overridden copy so
  `base_color` is the flat colour; `metallic_roughness_texture = "drop"`
  does the same for roughness and metalness. Other maps (normal,
  occlusion, emissive) always stay. `drop` on materials that have no
  such texture is a hard error (it would do nothing).
* **Targeting:** keys directly in `[entity.material]` apply to every
  material of the model (and to primitives that use the glTF default
  material). `[entity.material.per_material.<key>]` sub-tables target
  one material by its glTF name or by `"#<index>"` (the material's
  index in the file); their keys are laid over the table-wide ones for
  that material. An unknown name is a hard error that lists every
  material as `"name" (#i)` / `#i (unnamed)`; a name shared by several
  materials must be given by index; the same material targeted twice
  (name and index), an empty sub-table, and a nested `per_material`
  are hard errors. `describe_scene` lists each model's materials
  (`index`, `key`, `name`, which textures it has, the resolved
  overrides) so an AI can pick the key.
* **toon / flat:** the re-materialing derives its bands from the base
  colour and the base-colour texture only, so these styles take
  `base_color`, `base_color_texture` and `per_material` (applied before
  the toon / flat material is built). `roughness`, `metalness`,
  `metallic_roughness_texture` and the other scalars are hard errors
  naming the style.
* **unlit:** `unlit = true` with `roughness`, `metalness` or
  `metallic_roughness_texture` (table-wide or for the same material) is
  a hard error (unlit ignores them).
* **Param tracks:** the shape equivalents are animatable, so these are
  too: `entity.<model>.color` (base colour, alpha kept),
  `entity.<model>.material.roughness` and `.material.metalness` write
  the factor of EVERY overridden material of the model each frame (pbr
  only; tracks have no per-material form). A track and a static value
  of the same factor anywhere in the table is a hard error (the static
  value would never show); unlit models refuse roughness / metalness
  tracks. Every other material track on a model stays refused.

The other keys the file owns (`emissive`, maps, transmission,
`cull_mode`, ...) are hard errors. The partner rules use the file:
`clearcoat_perceptual_roughness` needs `clearcoat` or a file
clear coat; `anisotropy_*` needs tangents on every primitive (named
otherwise); `emissive_exposure_weight` needs file emission.

Sample models (pinned in `scripts/fetch-models.sh`, CC0, see
`ATTRIBUTION.md`): CompareClearcoat, CompareEmissiveStrength,
IORTestGrid, AnisotropyStrengthTest.

### Examples

Shapes (each with a `-off` control without the keys):
`scenes/material-clearcoat.toml`, `scenes/material-clearcoat-map.toml`,
`scenes/material-anisotropy.toml`, `scenes/material-specular.toml`,
`scenes/material-emissive.toml`, `scenes/material-flags.toml`,
`scenes/param-material-standard.toml` (24 frames). Models:
`scenes/gltf/gltf-clearcoat.toml`, `gltf-anisotropy.toml`,
`gltf-emissive-strength.toml` (+ `-toon`), `gltf-ior-grid.toml`,
`gltf-material-override.toml` (+ `-off`); WP-I1
`gltf-model-factors.toml` (three CesiumMan: as authored, dark steel
factors over the texture, flat porcelain with the texture dropped;
control `-off`, toon variant `-toon`), `gltf-model-per-material.toml`
(CompareClearcoat, each sphere targeted by name or index),
`gltf-model-factor-tracks.toml` (24 frames: colour, roughness and
metalness tracks); negatives `gltf-clearcoat-toon-neg.toml`,
`gltf-override-key-neg.toml`, `gltf-model-material-unknown-neg.toml`,
`gltf-model-texture-drop-neg.toml`, `gltf-model-toon-roughness-neg.toml`,
`gltf-model-same-material-neg.toml`, `gltf-model-track-static-neg.toml`.

## Planar reflection (WP-D1, `reflections.planar`)

`[entity.reflector]` on a flat shape entity (`shape = "plane"` or
`"disc"`) turns it into a planar mirror: a second camera, mirrored
across the entity's plane, renders the scene every frame into an
offscreen texture, and the entity's own `StandardMaterial` shading
gets that image mixed on top. Off by default: without the table
nothing is registered or spawned, and every other scene renders
byte-identical.

```toml
[[entity]]
name = "floor"
shape = "plane"
size = [14.0, 10.0]
position = [0.0, 0.0, 0.0]
color = [25, 25, 30]
[entity.material]
roughness = 0.25
[entity.reflector]
strength = 0.6        # 0..=1, default 1
# blur = 0.012        # 0..=0.1 of the frame height, default 0
# tint = [200, 210, 255]
# fresnel = 0.5       # 0..=1, default 0
# distortion = 0.03   # 0..=1, needs a normal map, default 0
# resolution_scale = 0.5
# exclude = ["ball"]
# blur_stretch = 8.0  # 1..=16, needs blur > 0, default 1 (round)
# blur_from_roughness = true  # blur x surface roughness, default false
# volumetrics = true  # mirror the [volumetrics] fog, default false
```

### What Bevy 0.20.1 provides (and what is used)

* `PerspectiveProjection::near_clip_plane` with Lengyel's oblique
  near-plane adjustment built in
  (`bevy_camera/src/projection.rs`, `adjust_perspective_matrix_for_clip_plane`;
  its doc points at `examples/3d/mirror.rs`).
* `examples/3d/mirror.rs` and
  `assets/shaders/screen_space_texture_material.wesl`: a mirrored
  `Camera3d` with `invert_culling`, `order = -1`, `RenderTarget::Image`,
  and an `ExtendedMaterial` that samples it at the fragment's screen
  position. The engine follows this design.
* `Camera::sub_camera_view` (`bevy_render/src/camera.rs`,
  `camera_system`): keeps the main frame's exact aspect when the
  texture is smaller.
* `RenderLayers` for what each camera and light sees, and
  `TransformHelper` for this tick's global transforms.
* Not used: Bevy's mip generation (`bevy_core_pipeline/src/mip_generation`)
  would need custom render-world scheduling, so `blur` is a fixed
  shader-side kernel instead. No new render pass and no edit to
  `vendor/bevy_pbr`.

### How it works

* **Mirrored camera.** One `Camera3d` per reflector, with world matrix
  `R * M_main` and `R = [I - 2nn^T | 2(n.p)n]`, where `p` and `n` are
  the plane point and normal of the entity this tick (the normal is the
  local +Y of a plane or +Z of a disc, through the inverse-transpose of
  the entity's world matrix). `R` has determinant -1, so the camera sets
  `invert_culling`. The projection is the main camera's, with
  `near_clip_plane` set to the reflector plane facing away from the main
  camera, so nothing on the far side of the plane (under a floor)
  reaches the reflection. The camera renders HDR (`Rgba16Float`), with
  no tonemapping and no deband, and copies the main camera's MSAA,
  `Exposure`, `DistanceFog`, `AmbientLight`, `EnvironmentMapLight`,
  `Skybox`, shadow filter, atmosphere and `ScreenSpaceTransmission`
  (glass and water refract in the reflection too). The per-frame ones
  are copied again every frame.
* **Same frame, no lag.** The pose is written in `PostUpdate` before
  transform propagation, from the main camera's and the plane's
  transforms of the same tick (the timeline, param tracks and scene
  cameras write them in `Update`). The mirrored camera has
  `order = -1 - index`, so Bevy renders it before the main camera in the
  same frame. So frames are a pure function of the frame index, and
  `--frame-range` shards match the full render.
* **Shading.** The entity's `StandardMaterial` becomes the base of
  `ExtendedMaterial<StandardMaterial, ReflectorExt>`
  (`src/reflector.rs`). Its fragment shader
  (`assets/shaders/director_reflector.wesl`) is Bevy's forward
  `pbr.wesl` path with one step added after `apply_pbr_lighting`:
  `rgb = mix(lit, reflection * tint, w)`, where
  `w = strength * (F0 + (1 - F0)(1 - |N.V|)^5)` and `F0 = 1 - fresnel`.
  Both sides of the mix are linear with exposure applied. The surface
  keeps all its own shading: base colour, roughness, normal map, shadows
  received, decals and emissive.
* **Visibility.** The reflector surfaces move to a main-only render
  layer, seen by the main camera and every light but by no mirrored
  camera. So no reflector appears in any reflection (including another
  reflector's), and shadows are unchanged. `exclude`d entities get the
  main-only layer plus the layers of the reflectors that do not exclude
  them. Forward decals and soft particles are main-only too, because
  both read the main view's depth prepass.

### Knobs

| key | range | default | animatable (`entity.<name>.reflector.<key>`) |
|---|---|---|---|
| `strength` | 0..=1 | 1 (a mirror) | yes |
| `blur` | 0..=0.1 (radius, fraction of frame height) | 0 | yes |
| `tint` | sRGB `[r, g, b]` 0..=255 | white | yes |
| `fresnel` | 0..=1 | 0 (same weight at every angle) | yes |
| `distortion` | 0..=1 (frame fractions per unit of normal-map tilt) | 0 | yes (needs a normal map) |
| `resolution_scale` | 0.125..=1 (of the frame's width and height) | 0.5 | no (texture size) |
| `exclude` | names of plain shape entities | none | no |
| `blur_stretch` | 1..=16 (length / width of the blur kernel) | 1 (round) | no (kernel shape) |
| `blur_from_roughness` | bool | false | no |
| `volumetrics` | bool | false | no |

* `blur` is a fixed 48-tap Vogel disk with Gaussian weights. It is the
  same at every pixel and every frame, with no noise, so it is
  deterministic. Use it for the look of a rough surface.
* `blur_stretch` (WP-I4) makes the kernel an ellipse: `blur` wide and
  `blur * blur_stretch` long, the long axis along the on-screen
  direction of the reflector's geometric normal (on a floor seen by an
  upright camera: vertical; a straight-on view falls back to vertical).
  Point highlights then smear into streaks, as on a wet floor. The tap
  count grows with the stretch (`ceil(48 * stretch)`, the round
  kernel's tap density) and the taps are a fixed Vogel pattern, so it
  stays deterministic. It needs `blur > 0` (or a `blur` track).
* `blur_from_roughness` (WP-I4) multiplies the blur radius by the
  fragment's perceptual roughness as Bevy computes it
  (`pbr_input.material.perceptual_roughness`, `pbr_fragment.wesl:337-369`,
  so a roughness map counts): glossy parts stay sharp, rough parts blur
  by up to `blur`. It needs `blur > 0` (or a `blur` track). With both
  keys absent the shader runs the old round path unchanged.
* Bevy 0.20.1 has no blurred-reflection primitive for a planar
  reflection (its `ScreenSpaceReflections` uses roughness to fade, not
  to blur, and the mirrored view is a plain render target), so both
  knobs live in the reflector's own fragment shader
  (`assets/shaders/director_reflector.wesl`).
* `distortion` offsets the lookup by the shading normal's tilt away
  from the geometric normal (the normal map's tangent-plane part, in
  view space). It is the "rippled puddle" look.
* `[entity.material]` param tracks (and `color`) keep working on a
  reflector: the extended material's base is refreshed from the
  entity's `StandardMaterial` every frame when one exists.
* No `distance_fade`: fading by the reflected object's distance from
  the plane needs the mirrored view's depth, and Bevy 0.20.1 exposes a
  view's depth texture to another view's material only through a custom
  render-graph node. That is out of scope (no new render pass).

### Rules (each a hard error naming the rule)

* pbr only. Toon and flat shade with their own material, which has no
  `StandardMaterial` to extend. In toon, the inverted-hull outline
  shells would also turn inside out under the flipped culling.
* `shape = "plane"` or `"disc"` only, `count = 1`. Kits, glTF models,
  heightmaps and emitters have no single flat surface.
* No `transmission > 0` and no `[entity.material.displacement]` on the
  reflector.
* `distortion > 0` needs a normal map on the entity (`normal_strength`
  > 0, or a normal or height map).
* `blur_stretch` must be in [1, 16]; `blur_stretch` or
  `blur_from_roughness` with `blur = 0` and no `blur` track does
  nothing and is refused.
* `volumetrics = true` needs an enabled `[volumetrics]` table.
* No `[reflections] ssr = true` in the same scene. SSR makes Bevy render
  every `StandardMaterial` deferred. A deferred mirrored camera needs
  Bevy's deferred prepass, and Bevy 0.20.1's prepass pipeline key
  ignores `Camera::invert_culling` (only the forward mesh pipeline,
  `bevy_pbr/src/render/mesh.rs`, honours it), so the mirrored view would
  draw back faces. Use one reflection method per scene.
* Perspective cameras only. An orthographic `[[camera]]` anywhere in
  the scene is refused, because Bevy builds the oblique near plane only
  for `PerspectiveProjection`.
* At most 4 reflectors per scene. Each one renders the whole scene again.
* `exclude`: only plain shape entities (an expanded instance such as
  `"post#2"` included). Not the reflector itself, not another reflector
  (reflectors are never reflected anyway), and no duplicates.
* Unknown keys are refused (`deny_unknown_fields`).

### With other features

* **Animated objects and camera, named cameras and cuts:** the
  mirrored camera follows the active camera every frame. Verified with
  a translation track plus a camera dolly, and with two named cameras
  plus a cut and a `camera.<name>` track.
* **Shadows:** received shadows stay in the surface's own shading.
  Reflected objects are lit and shadowed by the mirrored camera's own
  light views.
* **Bloom, DoF, motion blur, grading, lens distortion, AO:** these are
  main-view effects and apply to the composite. Reflected emissives
  therefore bloom. DoF and motion blur use the surface's depth and
  motion, not the reflected object's: a known limit of screen-space
  planar reflection.
* **Distance fog:** the mirrored camera fogs the reflection over the
  whole virtual path (eye to plane to object). The shader applies the
  surface's own fog to the lit colour before the mix and not again after
  it, so the eye-to-plane part is not fogged twice. Fog is affine in the
  colour, so this is exact for exponential fog.
* **Volumetric fog (`[volumetrics]`):** by default the reflection shows
  none: the mirrored camera has no `VolumetricFog`, and the main view's
  volumetric pass applies over the surface pixels (the eye-to-plane
  part). With `volumetrics = true` (WP-I4) the mirrored camera gets the
  main camera's `VolumetricFog` component, so light shafts and fog
  boxes appear mirrored. Bevy's fog march starts at the view's near
  plane (`vendor/bevy_pbr/src/volumetric_fog/volumetric_fog.wesl`,
  `Ro_view = position_ndc_to_view(vec3(ndc_xy, 1.0))`), which for the
  mirrored camera is the oblique plane through the reflector, so the
  reflection gets the plane-to-object part of the path and the main
  view's pass adds the eye-to-plane part: every part of the path is
  fogged once. The oblique adjustment also moves Bevy's far plane off
  infinity, which flipped the march direction for some rows (a hard
  horizontal cut in the reflected shaft); the bevy_pbr fork's F4 hunk
  (`vendor/bevy_pbr/FORK.md`) fixes that for perspective views and
  leaves every other view unchanged. The mirrored camera's fog adds one
  more volumetric pass per reflector.
* **Sky:** `[skybox]`, `[atmosphere]` and the preset sun disc appear
  mirrored. A transparent background shows the clear colour (alpha 0)
  in the reflection as black.
* **Glass and water:** transmissive materials refract in the reflection
  too, because the mirrored camera carries `ScreenSpaceTransmission`.
  A `[water]` surface renders next to a reflector entity and is
  reflected like any other mesh. The water surface itself does not use
  the reflector. It is a CPU-displaced, transmissive mesh, and both are
  refused on reflectors this round. Wiring it needs the water's rest
  plane as the mirror plane and a plane-relative distortion on wave
  normals, so it is left as follow-up work.
* **`format = "exr"`:** the mix is in linear HDR before tonemapping,
  so EXR frames carry it. The values are finite, and the reflection
  appears only on the floor rows.
* **Aux passes (`--passes depth,normal,object_id`):** these run in a
  separate App that does not register the reflector, so they never show
  the mirrored world. They are byte-identical to the scene without the
  table.
* **Environment light and light probes:** the mirrored camera copies
  the main camera's `EnvironmentMapLight` every frame, including one
  that appears after Startup (`[skybox] environment_light` and
  `[atmosphere] environment_light` insert it in Update through Bevy's
  `GeneratedEnvironmentMapLight`; before this was handled the mirrored
  chrome spheres reflected no sky). Bevy assigns `[[probe]]` and
  `[reflections.probe]` light probes per view, so objects in the
  reflection take the same probe lighting as seen directly; see "Light
  probes" below (`scenes/probe-reflector.toml`). Baked probes are lit
  in the reflection too (measured in a room with a mirror floor: the
  reflected back wall carries the bounce of a baked probe or volume).
  Inside a probe bake the reflector renders as its base material
  (strength 0), see "Bake" below.

### Examples

`scenes/reflector.toml` (control `scenes/reflector-off.toml`, the same
file without the table), `scenes/reflector-blur.toml` (normal-mapped
floor: blur, distortion, fresnel, tint, and a `strength` param track),
`scenes/reflector-streaks.toml` (`blur_stretch = 12` under seven
point lights, control `-off` with a round blur),
`scenes/reflector-roughness-blur.toml` (`blur_from_roughness` on a
floor whose roughness comes from a voronoi pattern, control `-off`),
`scenes/reflector-fog.toml` (`volumetrics = true` with a volumetric
spot, control `-off`), negatives `reflector-stretch-noblur-neg.toml`,
`reflector-stretch-range-neg.toml`, `reflector-volumetrics-nofog-neg.toml`,
and the geometric-accuracy pair `scenes/reflector-geom.toml` /
`scenes/reflector-geom-truth.toml`. The pair is a strength-1 mirror
against explicitly modelled mirrored copies, and agrees to a mean abs
diff of 0.089 (0-255 scale) over 8 frames, with differences only at
anti-aliased edges.

## Light probes (WP-C1 / WP-C2: `probe.reflection`, `probe.irradiance`, `probe.bake`)

`[[probe]]` places Bevy 0.20.1 light probes: boxes that give the
fragments inside them indirect light. Bevy does all filtering and
shading; the engine reads files, or renders the probe content itself
(a bake) with its own headless path, and hands Bevy the texels. No new
crate, no change to `vendor/bevy_pbr`. Nothing is registered for a
scene without `[[probe]]`, and such a scene renders byte-identical to
the engine before WP-C (full identity run, see the registry notes).

### What Bevy offers (read in the source)

- `LightProbe { falloff: Vec3 }` (`bevy_light-0.20.1/src/probe.rs`): a
  unit cube scaled, rotated and translated by the entity transform.
- Reflection probe: `LightProbe` + `EnvironmentMapLight` (diffuse and
  specular cubemaps). The engine uses `GeneratedEnvironmentMapLight`
  (`vendor/bevy_pbr/src/light_probe/generate.rs`), which filters one
  source cubemap into both maps on the GPU. `ParallaxCorrection`
  (`None`, `Auto` = the probe box, `Custom(half extents in probe
  space)`) projects the reflection onto a box.
- Irradiance volume: `LightProbe` + `IrradianceVolume { voxels,
  intensity }`, a 3D texture of ambient cubes
  (`light_probe/irradiance_volume.rs`, `irradiance_volume.wesl`).
- Ranking (`probe.rs` docs, `pbr_functions.wesl`): diffuse comes from
  lightmap > irradiance volume > reflection probe > view environment
  map; specular from lightmap > reflection probe > view environment
  map. Ambient light (`[environment]` / Bevy's `GlobalAmbientLight`,
  80 cd/m² by default) is always added on top.
- No per-probe diffuse / specular switch: a reflection probe always
  feeds both. To get diffuse only, use an irradiance volume (it wins
  over the reflection probe's diffuse where both cover a fragment).
- Limit: `MAX_VIEW_LIGHT_PROBES = 8` per kind per view
  (`light_probe/mod.rs:52`). Bevy keeps the 8 nearest to the camera
  that are visible and silently drops the rest; the engine refuses
  more than 8 reflection probes (the legacy `[reflections.probe]`
  counts) or more than 8 volumes.
- Binding arrays: without `TEXTURE_BINDING_ARRAY` + non-uniform
  indexing Bevy disables reflection probes and allows one volume
  (`mod.rs:775`). Lavapipe (Mesa 25.2.8) has them: both kinds render
  there (verified by the example scenes).
- Blending (`environment_map.wesl`, `irradiance_volume.wesl`): per
  fragment, the weights of all probes containing it are summed and the
  result divided by the sum. Per axis the weight is
  `saturate((1 - 2|p|) / (2 max(falloff, 1e-4)))` with `p` the
  fragment in probe space ([-0.5, 0.5]); the probe weight is the
  minimum over the axes. So `falloff = f` fades over the outer `f / 2`
  of the box on each side, and `f >= 1` (the engine's maximum) never
  reaches full weight in the middle. Reflection probes that do not
  reach weight 1 are topped up with the view environment map (a
  skybox or `[environment]` environment light); without one, and for
  irradiance volumes always, the division by the summed weight cancels
  the falloff of a lone probe: falloff only matters where probes
  overlap or a view environment map exists. A fragment exactly on a
  box face has weight 0 and gets nothing from that probe.
- The irradiance volume texture: `Rgba16Float`, extent (Rx, 2 Ry,
  3 Rz), linear filtering, sampled at
  `stp = clamp((p + 0.5) * R, 0.5, R - 0.5)`, so voxel centres sit at
  (i + 0.5) / R of the box and the outer half voxel is constant. For a
  world normal N, the X, Y and Z ambient-cube faces are read from
  slices `z`, `z + Rz`, `z + 2 Rz`, from the row block `[0, Ry)` when
  that component of N is >= 0 and `[Ry, 2 Ry)` when it is negative,
  and mixed as `rgb_x N.x² + rgb_y N.y² + rgb_z N.z²`, times the
  intensity. (Bevy's Rust doc comment on `IrradianceVolume` names the
  halves the other way round; the shader is what renders, and the
  engine follows the shader: verified with
  `probe-volume-file.toml`, whose red +X texel colours the +X faces.)
- **Trap: a volume anywhere in view removes environment diffuse from
  the whole view.** A visible volume switches the `IRRADIANCE_VOLUME`
  shader path on for the view, and `pbr_functions.wesl` then sets
  `found_diffuse_indirect = true` for every fragment, inside a volume
  or not. `environment_map_light` skips its diffuse term when that
  flag is set, so fragments outside every volume get no diffuse light
  from the view environment map (`[skybox]` / `[atmosphere]`
  `environment_light`, `[gi]`) or from reflection probes (`[[probe]]`
  reflection, `[reflections.probe]`); only their specular remains.
  `[environment]` ambient light is not affected. Measured with
  `scenes/probe-volume-partial.toml` against its `-off` control (sky
  environment light, a one-voxel volume around the left sphere only):
  the matte sphere outside the volume drops from mean luminance 0.172
  to 0.033 (19 %), the ground from 0.067 to 0.015 (23 %). The engine
  keeps this legal (it is Bevy's behaviour) but warns: `director
  render` prints a warning on stderr, and MCP `describe_scene` /
  `validate_scene` return it under `warnings`, whenever a scene has an
  irradiance volume and any of those sources. Cover everything the
  camera sees with volumes, or do not mix them.
- `GeneratedEnvironmentMapLight` needs a square power-of-two face
  (<= 8192). It inserts the filtered `EnvironmentMapLight` once and
  copies `intensity` at that time, so the `probe.<name>.intensity`
  track writes both components. The filter runs every frame (its
  noise does not depend on the frame index), and the source never
  changes during a render, so there is no one-frame lag: the filtered
  map is ready within the pre-roll.

### `[[probe]]` and `[reflections.probe]`

`[reflections.probe]` (loop 10, "Reflection probes" above) is one
reflection probe whose cubemap the engine paints from a preset sky
colour (4 x 4 faces): it can only tint reflections with a sky colour,
never show an image or the scene. `[[probe]] kind = "reflection"`
covers the same use with any cubemap (an image, or a bake of the
scene), several probes, parallax control and per-axis falloff. For a
new scene use `[[probe]]`; `[reflections.probe]` stays for existing
scenes and is not removed. The two compose: both are Bevy reflection
probes, Bevy blends them where their boxes overlap, and the legacy
probe counts toward the limit of 8 reflection probes. Tested with
`scenes/probe-with-legacy.toml` (the `reflections-probe.toml` scene
plus a `[[probe]]` around its right ball): the right ball shows the
`[[probe]]` cubemap, and every pixel of the left ball inside the
sunset probe is byte-identical to `reflections-probe.toml` (3.5 % of
the frame differs, all of it around the right ball).

**With planar reflectors (`[entity.reflector]`):** the mirrored camera
is a Bevy view of the same world, and Bevy gathers light probes per
view (the 8 nearest to that view's camera), so the reflection is lit by
the same probes as the direct view. `scenes/probe-reflector.toml`
(`probe-reflection-file.toml` on a strength-1 mirror floor) shows the
probe's checker cubemap on the left sphere both directly and in the
mirror, and the intensity track brightens both; the right sphere
reflects the skybox environment light in both. Two limits follow from
the per-view rule: the mirrored camera sits below the floor, so with
more than 8 probes of a kind the reflection may use a different
nearest 8 than the main view; and the irradiance-volume trap below
applies to each view separately (a volume visible only in the
reflection drops environment diffuse in the reflection only). A bake captures
the scene lit by a legacy probe like any other light.

### Keys

```toml
[[probe]]
name = "room"               # default probe<i>; no '.', unique
kind = "reflection"         # required: reflection | irradiance
source = "file"             # file (default) | bake
position = [0.0, 1.5, 0.0]  # required: box centre, world
size = [6.0, 3.0, 6.0]      # required: box full extents, each > 0
rotation = [0.0, 0.0, 0.0]  # Euler XYZ degrees
falloff = [0.0, 0.0, 0.0]   # Bevy LightProbe::falloff, each in [0, 1]
intensity = 1000.0          # file: cd/m^2 per texel unit (default 1000)
                            # bake: factor (default 1 = as rendered)
# source = "file"
path = "env.png"            # relative to the scene file
layout = "equirect"         # reflection: equirect | stack (as [skybox])
color_space = "srgb"        # srgb | linear (default linear for .hdr/.exr)
face_size = 256             # reflection equirect: face edge, power of two
# kind = "reflection"
parallax = "box"            # box (default) | none
parallax_size = [6.2, 3.2, 6.2]  # projection box full extents (default size)
# kind = "irradiance"
resolution = [3, 2, 3]      # required: voxels per axis
# source = "bake"
bake_size = 128             # capture face edge, power of two
bake_frame = 0              # scene frame captured (< duration_frames)
bounces = 1                 # 1..=4
```

Rules (each is a hard error naming the rule):

- pbr only. The toon and flat shaders (`assets/shaders/toon.wesl`,
  `flat.wesl`) never sample environment maps or irradiance volumes, so
  a probe there would be a silent no-op; wire likewise. (From the
  shader source and the validation; no toon render was made.)
- `kind` is required. `resolution` only with `irradiance` (required
  there); `parallax` / `parallax_size` / `layout` / `face_size` only
  with `reflection`; `parallax_size` needs `parallax = "box"`.
- `source = "file"` needs `path`; `bake_size` / `bake_frame` /
  `bounces` need `source = "bake"`; `path` / `layout` / `color_space` /
  `face_size` are refused on a bake.
- File reflection probes: the image goes through the `[skybox]`
  loader (equirect or stack, same orientation conventions) and the face
  must be a power of two. File volumes: resolution 1..=32 per axis.
- Bake: reflection `bake_size` 16..=512 (default 128), irradiance
  8..=128 (default 16), at most 4096 voxels per baked volume (512
  before WP-H4) and a scene budget per bake pass of 24576 capture views
  and 50331648 captured texels (see "Larger baked irradiance volumes
  (WP-H4)"). All baked
  probes of a scene share `bake_frame` and `bounces`. A bake is
  refused next to `[physics]`, `[gameplay]`, `[hud]`, `[input]`,
  `[character]` and `[[behaviour]]`, whose frame N depends on the
  frames before it.
- Count: at most 8 per kind (see above).
- Param track: `probe.<name>.intensity` (finite, >= 0; same unit as
  the key). No other probe key is animatable.

### Irradiance volume image layout (source = "file")

The image is Rx pixels wide and 6 Ry Rz pixels tall: the 3D texture's
3 Rz slices (each Rx x 2 Ry) stacked top to bottom, slice 0 first;
row r of a slice is texture row r. So 3D texel (s, t, p) is image
pixel (s, p * 2 Ry + t), and voxel (x, y, z) stores:

| direction | image pixel                     |
|-----------|---------------------------------|
| +X        | (x, (z) * 2Ry + y)              |
| -X        | (x, (z) * 2Ry + Ry + y)         |
| +Y        | (x, (Rz + z) * 2Ry + y)         |
| -Y        | (x, (Rz + z) * 2Ry + Ry + y)    |
| +Z        | (x, (2Rz + z) * 2Ry + y)        |
| -Z        | (x, (2Rz + z) * 2Ry + Ry + y)   |

x, y and z run along the probe's local +X, +Y, +Z (voxel 0 at the
-X / -Y / -Z corner). Each pixel is the irradiance / π (the outgoing
radiance of a white diffuse surface facing that way) in the image's
colour space; Bevy multiplies it by `intensity` (cd/m²). For a
1 x 1 x 1 volume the image is 1 x 6: +X, -X, +Y, -Y, +Z, -Z top to
bottom (`assets/textures/test-irradiance-volume.png`, written by
`scripts/gen-test-textures.py`).

### Bake (source = "bake")

Before the first frame, the engine renders the probe content with its
own headless render path (`src/bake.rs`, `run_unified_ext` with a
`BakeCapture`), then Bevy filters it like a file probe:

- **Captured content:** the scene as it is at `bake_frame` (tracks
  evaluated, particles stepped to that frame), seen by a 90°
  square camera (near 0.02 m) from the probe centre, one view per
  cube face, at `bake_size`², exposure fixed at EV100 9.7, written as
  scene-linear EXR and read back as half floats. The capture keeps
  lights, shadows, materials, sky, fog and volumetrics; it drops
  post effects, depth of field, motion blur, grading, FXAA/SMAA/TAA,
  lens effects, video and audio, and the camera's own tracks (the
  capture camera replaces the scene camera). Planar reflectors
  (`[entity.reflector]`) render as their plain base material in a
  capture: no mirrored cameras and no `reflector.*` tracks, so the bake
  never depends on the scene camera (a mirror image is view-dependent,
  and a mirrored camera per capture face would multiply the passes).
  Measured: a room with a strength-1 mirror floor and a baked
  reflection probe gives the same texel hash (afe66469...) over two
  `--force` bakes, with the scene camera moved to (-2, 2.5, 2), and
  with the `[entity.reflector]` table removed; a baked volume in the
  same room re-bakes identically. The probe's texels are
  the capture values divided by the capture exposure, so Bevy's
  intensity is `intensity / exposure` and `intensity = 1` reproduces
  the light as rendered.
- **Reflection probe:** the six faces become the probe cubemap
  (+X, -X, +Y, -Y, +Z, -Z layers, Bevy's orientation), and
  `GeneratedEnvironmentMapLight` filters it.
- **Irradiance volume:** six faces from every voxel centre (Rx Ry Rz
  x 6 views), each reduced to the six ambient-cube texels: the
  cosine-weighted integral of the captured radiance over the
  hemisphere around ±X, ±Y, ±Z, normalised by the discrete Σ cos dω
  (exact π in the limit). That reduction is the only filtering the
  engine does itself, because Bevy has no volume baker.
- **Bounces:** bounce 1 captures the scene without the baked probes
  (file probes stay). Bounce n > 1 captures it again lit by the probes
  of bounce n - 1, so light bounces once more each time.
- **Not captured:** objects that move after `bake_frame` keep the
  bake's light; the bake is static and dynamic objects do not update
  it.
- **Voxel centres inside solid geometry** (measured with the room of
  `room-bounce-volume.toml`, its block moved onto voxel (0, 0, 0)): a
  capture camera inside a closed mesh with Bevy's default back-face
  culling sees straight through the mesh, so the voxel records the
  room as if the solid were absent (light leaks in: its +X texel was
  0.24 against 0.04 for the same voxel next to the block). With
  `cull_mode = "none"` on the block the voxel sees the inside faces,
  lit only by ambient light: 0.0226 in all six directions, near black.
  Same geometry, only the culling changed: the block's own front face
  fell from 0.0059 to 0.0033 (-43 %), the back wall next to it by
  16 %, the red wall by 25 %; surfaces two voxels away were unchanged.
  Place volumes so that no voxel centre lies inside solid geometry
  (voxel centres are at (i + 0.5) / R of the box on each axis); shift
  the box or change the resolution instead.
- **What the capture sees** (each rendered and the baked cubemap
  looked at, lavapipe): `[skybox]` (its markers are in the faces);
  `[atmosphere]` sky with and without `environment_light` (the
  environment light lights the objects in the capture too); rect
  lights; clear-coat and anisotropic materials; glTF models, including
  an animated one (Fox "Walk"): `bake_frame = 0` and `30` give
  different texels, a re-bake at `30` gives the same texels.
  Atmosphere `environment_light` is allowed in a bake: its one-frame
  lag (see `sky.atmosphere`) needs a sky that changes, and everything
  that could change the sky is already refused next to
  `environment_light`; the capture keeps the sky static and the
  pre-roll fills the environment map before the first view. Measured:
  the baked texels are byte-identical when the scene camera moves from
  (0, 1.4, 3.2) to (0, 40, 60), so no sky generated for the scene
  camera reaches the capture.
- **Clipping:** the capture stores the exposed frame as half floats,
  so radiance above 65504 / exposure (about 6.5e7 cd/m² at the
  capture EV100 9.7) clips. The atmosphere's sun disk does; the sun
  itself is a directional light, so the clipped disk only loses
  energy that would otherwise be counted twice.
- **Cache:** `$DIRECTOR_CACHE_DIR/bake/<key>/`, else
  `<project root>/cache/bake/<key>/` (gitignored). `<key>` is the
  SHA-256 of: the bake format version, the engine build id (engine
  name, version, git commit, SHA-256 of the running binary), the
  capture exposure and near plane, the scene text hash, every include
  and image hash, every shipped asset hash (`assets/models`,
  `assets/shaders`), and each baked probe's name, kind, position,
  size, rotation, resolution, bake_size, bake_frame and bounces. The
  entry is `meta.json` plus one `probe-<i>.bin` per probe (raw
  Rgba16Float texels, SHA-256 checked on load; a bad entry is baked
  again). Entries are written to a temporary directory and renamed,
  so a crashed bake never leaves a half entry. A render bakes on
  demand on a miss; `director bake <scene> [--force]` (MCP
  `bake_scene`) warms the cache and prints the record.
- **Manifest:** `inputs.bake` records the key, `bake_frame`,
  `bounces`, the capture EV100 and, per probe, its name, kind,
  bake_size, resolution and the SHA-256 of its texels.
- **Determinism:** measured on lavapipe: a cold bake and a cache hit
  give byte-identical frames; `--force` re-bakes the same texel
  hashes; `--frame-range` shards equal the full render (the shard
  bakes, or loads, the same content). A bake at `bake_frame = 2` of a
  step track equals the bake of the static scene holding the frame-2
  value (no one-frame lag in the capture).

### Measured (lavapipe, AMD EPYC host)

Room test (`room-bounce-*.toml`): 6 x 3 x 6 m room, sun at 100 000 lux
through a 1.6 m ceiling opening, EV100 14. Mean of the unlit white
back wall (pixels 330..560 x 100..200), scene-linear EXR luminance,
and relative to the sunlit floor patch:

| scene              | back wall | wall / patch |
|--------------------|-----------|--------------|
| room-bounce-off    | 0.00115   | 0.0013       |
| room-bounce-probe  | 0.0315    | 0.0348       |
| room-bounce-volume | 0.0122    | 0.0136       |

A hand estimate of the first bounce from the patch (2.56 m², about
3.5 m away) gives a wall / patch ratio near 0.012; the 3 x 2 x 3
volume matches it. The reflection probe gives about 2.6 x more: its
diffuse map is the irradiance at the room centre, where the patch
fills more of the view, applied to the whole room, plus its specular
term. Its diffuse also looks mottled: Bevy's irradiance filter
(`environment_filter.wesl` `generate_irradiance_map`) takes 1024
random cosine samples of mip 0 per texel, which is noisy when a small
very bright patch dominates the cubemap. Bevy exposes no sample count,
so for diffuse bounce prefer `kind = "irradiance"` and use reflection
probes for reflections (`room-chrome.toml`).

Times (whole process, 640 x 360): room-bounce-off 1.04 s for 1 frame,
+41 ms per extra frame; room-bounce-probe (warm cache) 2.38 s, +119 ms
per frame (Bevy re-filters the 128² cubemap every frame); room-bounce-
volume (warm) 1.56 s, +39 ms per frame. Bakes: reflection 128², 6
views, 0.99 s; volume 3 x 2 x 3 at 16², 108 views, 2.71 s.

## Transparency: alpha modes, order-independent transparency and transmission settings (WP-B4, `material.alpha-mode`, `transparency.order-independent`, `transparency.transmission-settings`)

Bevy 0.20.1 ships every piece of this; the work package exposes it as
generic knobs, all off by default. A scene without the new keys builds
the same materials and the same camera as before (full identity run:
every existing scene byte-identical).

### What Bevy offers (audit, Bevy 0.20.1 sources)

| Feature | Where | Requirements |
|---|---|---|
| `AlphaMode` (Opaque, Mask(cutoff), Blend, Premultiplied, AlphaToCoverage, Add, Multiply) | `bevy_material` `alpha.rs:9-62` | AlphaToCoverage needs MSAA; without it Bevy renders it like Mask(0.5) (`alpha.rs:36-39`) |
| Phase routing | `bevy_pbr` `material.rs:1749-1756` (`render_phase_type`) | transmissive overrides every mode; Blend / Premultiplied / Add / Multiply sort per mesh |
| Per-mesh sort key | `bevy_core_pipeline` `core_3d/mod.rs:476-497` (`sort_distance` = view distance of the mesh's AABB centre + `depth_bias`) | the reason intersecting or nested transparent meshes go wrong |
| `StandardMaterial::depth_bias` | `bevy_pbr` `pbr_material.rs:687-697`, key bits `:1278-1282`, `:1407-1408`, applied `:1618-1620` | the float sorts; truncated to `i32` it is the pipeline's constant depth bias |
| Order-independent transparency | `bevy_core_pipeline` `oit/mod.rs` (`OrderIndependentTransparencySettings` `:44-66`, plugin `:86-120`, `check_msaa` panic `:136-142`, buffers `:225-309`), `oit/draw.wesl`, `oit/resolve/mod.rs` (`is_oit_supported` `:69-95`), `oit/resolve/oit_resolve.wesl` | `Msaa::Off` (else panic); `FRAGMENT_WRITABLE_STORAGE` and 3 storage buffers per stage (no WebGL2); the material's fragment shader must call `oit_draw` (`bevy_pbr` `render/pbr.wesl:94-107` does); only Blend / Premultiplied / Add take part (`bevy_pbr` `material.rs:543-564`); `Material::enable_oit` (`material.rs:204-210`, true by default; forward decals set it false) |
| OIT plugin registration | `bevy_core_pipeline` `lib.rs:50-58` | part of `CorePipelinePlugin`: already in every App, no Cargo feature |
| OIT resolve placement | `oit/mod.rs:113-118` (after `main_transparent_pass_3d`, in the main pass); `core_3d/main_transparent_pass_3d_node.rs:57-71` skips the transparent phase until the resolve pipeline is ready | volumetric fog runs after the main pass (`bevy_pbr` `volumetric_fog/mod.rs:100-104`) |
| Screen-space transmission | `bevy_pbr` `transmission/mod.rs:59-148` (`ScreenSpaceTransmission { steps, quality }`, `ScreenSpaceTransmissionQuality` Low / Medium / High / Ultra = 4 / 8 / 16 / 32 taps), `transmission/node.rs:70-77` (one copy per step), `transmission/texture.rs:63-64` | camera component; the engine already inserted it with Bevy's defaults |

Already exposed before this package: `[entity.material] transmission`,
`thickness`, `ior`, attenuation, `diffuse_transmission`
(`transparency.refraction`), emitter `blend = "alpha" | "additive"`
(StandardMaterial `AlphaMode::Blend` / `Add`, `particle_sim.rs`),
`[output] transparent_background`. Not exposed before: any alpha mode
on shapes, `depth_bias`, OIT, the transmission component's fields.

### Keys

`[entity.material]` (shape entities and heightmaps, style pbr):

| Key | Values | Default | Rule |
|---|---|---|---|
| `alpha_mode` | `opaque`, `mask`, `blend`, `premultiplied`, `alpha_to_coverage`, `add`, `multiply` | opaque (Bevy) | `alpha_to_coverage` needs MSAA |
| `alpha` | [0, 1] | 1 | needs a non-opaque `alpha_mode` |
| `alpha_cutoff` | (0, 1] | 0.5 | needs `alpha_mode = "mask"` |
| `depth_bias` | [-100000, 100000] | 0 | |

A non-opaque `alpha_mode` also keeps the `[entity.material.maps.base_color]`
image's own alpha (otherwise the map is opaque, as before): with
`mask` or `alpha_to_coverage` that is a cut-out card (hair, leaves).
None of the four keys animates (`director schema --animatable` lists
them as frozen, with the reason).

`[transparency]` (scene level, root file only):

| Key | Values | Default | Bevy field |
|---|---|---|---|
| `order_independent` | bool | false | `OrderIndependentTransparencySettings` on the camera |
| `oit_layers` | 1..=32 | 8 | `sorted_fragment_max_count` |
| `oit_fragments_per_pixel` | (0, 16] | 4 | `fragments_per_pixel_average` |
| `oit_alpha_threshold` | [0, 1] | 0 | `alpha_threshold` |
| `transmission_steps` | 0..=16 | 1 | `ScreenSpaceTransmission::steps` |
| `transmission_quality` | `low`, `medium`, `high`, `ultra` | medium | `ScreenSpaceTransmission::quality` |

```toml
[transparency]
order_independent = true

[[entity]]
name = "pane"
shape = "cube"
size = [2.2, 1.6, 0.02]
color = [40, 90, 255]

[entity.material]
alpha_mode = "blend"
alpha = 0.5
cull_mode = "none"
```

### Why OIT

Bevy sorts the transparent phase per mesh, by the distance of the
mesh's bounding-box centre. Two panes that cross, a ball inside a
glass box (same centre), the faces of one double-sided mesh (drawn in
index order) and a particle emitter (one mesh) cut by a pane all
blend in the wrong order somewhere. OIT stores every transparent
fragment of the frame and sorts per pixel. Pairs (each `-off` is the
same file without `[transparency]`):

| Scene | What is fixed | frame 0 vs -off |
|---|---|---|
| `oit-panes` | three intersecting panes: each in front exactly where it is nearer | mean abs 2.8304, 16.42% |
| `oit-sphere-box` | the box's far faces no longer cover its near faces; the ball sits between them | 0.6786, 16.12% |
| `oit-particles-glass` | particles in front of the pane are no longer drawn behind it | 1.4906, 20.43% |

Part of each difference is MSAA: OIT turns it off. Against the `-off`
scene with `[aa] msaa = 0`, 10.83% / 2.10% / 3.09% of pixels still
differ by more than 16/255. One layer alone (a single back-face-culled
pane, OIT vs no OIT, both MSAA off) differs by at most 1/255 on 5.3% of
the pixels: OIT stores the colour as rgb9e5.

### Determinism

Rendered twice identical, and a `--frame-range 10 14` shard equal to
the same frames of the full 24-frame render, for all three scenes;
`oit-sphere-box` 5 more times and with `LP_NUM_THREADS` 1, 3 and 8: the
same 24 hashes every time. The resolve sorts each pixel's list by a
packed key (24-bit depth over 8-bit alpha), so the result is a
function of the set of fragments. The order in which fragments reach
the list (an atomic counter) only matters for fragments with an equal
key but different colour, for more than `oit_layers` fragments in one
pixel (merged approximately), and when the buffer overflows
(`width * height * oit_fragments_per_pixel` fragments; the excess is
dropped). On lavapipe one thread rasterises each tile in primitive
order, so even these cases repeated here; a GPU need not, which is why
the registry checks render-twice rather than a pinned hash. Keep
`oit_fragments_per_pixel` above the frame's transparent depth
complexity. There is no temporal state: the resolve clears the heads
and the counter every frame.

### Interactions (each rendered with `oit-particles-glass`, twice identical and shard-exact)

| Next to OIT | Result |
|---|---|
| style toon / flat / wire | refused: their materials have no transparent mode and no `oit_draw` |
| `[aa] msaa = 4` | refused (Bevy panics); `msaa = 0` is allowed (OIT sets it anyway) |
| `alpha_mode = "multiply"` | refused: not an OIT mode, it would blend before every OIT fragment whatever its depth |
| `alpha_mode = "alpha_to_coverage"` | refused: needs MSAA (also refused without OIT when `[aa] msaa = 0`, `[ao]` or `[reflections] ssr` turn MSAA off) |
| `transmission > 0` together with blend / premultiplied / add on one material | refused |
| emitter `soft_distance` (soft particles) | refused: its own fragment shader does not write into the OIT buffer |
| nothing that takes part | refused: the table would be inert |
| alpha / additive emitters | take part (StandardMaterial with Blend / Add) |
| transmissive glass, water | unchanged: the transmissive phase runs before, so transparent fragments are never seen through glass (Bevy's phase order, with or without OIT) |
| forward decals | unchanged (Bevy sets `enable_oit = false` for them; they lie on opaque surfaces) |
| `[volumetrics]` | works: the fog runs after the resolve |
| `[dof]`, `[motion-blur]` | work: they read the opaque depth, as without OIT |
| `[entity.reflector]` | works: the mirrored camera gets the OIT component too; a reflector entity itself must stay opaque (refused) |
| `[[probe]]` bake | works: captures use the scene's camera setup |
| `[reflections] ssr` | works |
| `[output] format = "png16"` / `"exr"` | work |
| `[output] transparent_background` | works with blend; add / premultiplied / multiply are refused there with or without OIT |
| `--passes` | the aux App strips the component; the colour frame is unchanged |

### Transmission settings

`transmission_steps` > 1 lets glass refract glass:
`transmission-steps` (steps 2, quality high) vs `-off` (Bevy's 1,
medium) shows the amber frosted ball through the clear one; with one
step the clear ball refracts the opaque scene only (mean abs 1.8135,
7.21% of pixels). Either key without a transmissive material is a
hard error. This lifts the "steps is not exposed" limit of
`transparency.refraction`.

### Limits

- glTF models: non-OPAQUE glTF materials stay refused, and
  `[entity.material]` on a model does not take the alpha keys (the
  file owns its `alphaMode`).
- No shipped image has an alpha channel, so no example scene uses a
  cut-out map; the map-alpha path is unit-tested.
- The alpha keys do not animate this round.
- OIT is not available on WebGL2 (Bevy needs fragment-writable storage
  buffers); the web build is not run here.

## Placement rows for entities (WP-H1, `scene.placement-rows`)

`[[entity]]` rows take the placement grammar `[[light]]` rows already
had. One function lays out both (`many_lights::layout`, called by
`many_lights::resolve_point` for lights and by
`scene_file::kit::entity_layout` for entities), so the two kinds of
row cannot drift apart.

### Keys (entity rows)

| Key | Placement | Meaning |
|---|---|---|
| `step = [x, y, z]` | `line` | offset between consecutive instances (any direction) |
| `columns` | `grid` | instances per row (along X), 1..=count |
| `grid_spacing = [x, z]` | `grid` | spacing between columns / rows (rows along +Z) |
| `ring_radius` | `ring` | radius in the XZ plane, > 0 |
| `ring_start_deg` | `ring` | angle of instance 0, from +X towards +Z (default 0) |
| `ring_align = true` | `ring` | add `-angle` to each instance's Y Euler angle, so its local +X points away from the centre (`false` is the default and a hard error when written) |
| `scatter_size = [x, y, z]` | `scatter` | full extents of a uniform 3D box, seeded by `seed` |
| `scale_variation` | any of the above | 0..1 (exclusive): each instance's scale x uniform draw in [1 - v, 1 + v] |
| `yaw_variation` | any of the above | 0..=180 degrees: each instance's Y Euler angle + uniform draw in [-v, +v] |

Every layout is centred on `position`. The row's `seed` feeds one
SplitMix64 stream with five draws per instance, always, in a fixed
order: three for the scatter position, then two variation draws
(lights: intensity, hue; entities: scale, yaw). So an entity row and a
light row with the same `position`, `count`, layout and `seed` land on
the same points (unit test `scatter_matches_the_light_row_with_the_same_seed`),
and turning a variation on never moves an instance.

The original entity layouts are unchanged: `placement = "grid"`
(default, square), `"line"` (along X) and `"scatter"` (XZ rectangle,
random yaw and 0.85..1.25 scale) with `spacing` / `area`. A row
uses the light-row layouts as soon as one of the keys above is
present (or `placement = "ring"`, which only exists there); `spacing`
or `area` on such a row is a hard error naming both (`area` stays
allowed on a preset particle emitter, where it is the swarm's area).
The light-row rules apply: `count > 1` needs `placement`, `placement`
needs `count > 1`, another placement's key is a hard error, a layout
that overflows f32 is a hard error.

Spot rows take `ring_align = true` too: each instance's cone axis is
turned about +Y by the same yaw (write `direction` as seen from the
instance on +X); on a point row it is a hard error (no orientation).

### Who takes them

Plain shapes (each instance `name#i`, with its own collider / rigid
body, `parent`, material), kit assemblies (`kind = "tree"` ...; every
part of an instance moves with it) and preset particle emitters
(`[entity.particles]`; the instance is the emitter origin). glTF
models and heightmaps stay `count = 1`. A simulated emitter
(`[entity.emitter]`) is one emitter: every instancing key is a hard
error on it. A child row (`parent = "hub"`) is laid out in the
parent's frame, so a ring under a parent rotated 90 degrees about X
stands vertical (`scenes/placement-rows.toml`, the fan).

### Styles

Placement is geometry: pbr, toon, flat and wire alike. Spot rows with
`ring_align` follow the spot rules (pbr / toon / flat; wire unlit).

### Examples and proof

- `scenes/placement-rows.toml`: piers along Z (`step`), a 5-column
  grid, a vertical 13-blade fan (`ring` + `ring_align` under a rotated
  parent), 40 beads in a 3D scatter with 40 point lights from a light
  row with the same seed (each light inside its bead), and a ring of
  8 outward-tilted spots. Control `placement-rows-off.toml` (the same
  set in the original layouts): mean abs diff 22.38, 43.11 % of pixels
  differ.
- `scenes/placement-physics.toml`: a ring of 10 dynamic balls and a 3D
  scatter of 12 dynamic cubes (yaw_variation 45) falling on a static
  ground; each instance is its own body.
- Negative scenes: `placement-mixed-neg` (`spacing` + `step`),
  `placement-ring-noradius-neg`, `placement-point-ring-align-neg`,
  `placement-variation-range-neg`, `placement-emitter-neg`.
- Rendered twice identical (lavapipe): placement-rows 50b84603...,
  placement-rows-off 4df27027..., placement-physics frame 0
  05f9d0ab..., frame 23 d09db654... (all 24 frames identical over two
  runs).
- Unit tests: `scene_file::placement_tests` (layouts, shared scatter
  stream, variation bounds, original layouts unchanged, every refusal,
  kits and preset emitters, spot `ring_align`).

### Limits

- Rings lie in the row's XZ plane; tilt them with a parent.
- `ring_align` and `yaw_variation` add to the Y Euler angle (the same
  convention the original scatter's random yaw uses); with non-zero X
  / Z rotations that is a rotation about the entity's tilted Y axis.
- `--frame-range` on a physics scene simulates from tick 0 up to the
  shard start (package I2), so shards of `placement-physics` equal the
  full render.

## Lights carried by geometry (WP-H2, `light.entity-attached`)

An `[entity.light]` sub-table puts one point or spot light on an
entity. The light is spawned as a Bevy child (`ChildOf`) of the entity
at a local `offset`, so Bevy's transform propagation composes the
entity's transform of the frame (tracks, physics body, rig attachment,
model joint) with the offset before `prepare_lights` reads the light's
`GlobalTransform`: the light is where its entity is in the same frame,
with no lag. The proof is the scene pair `entity-lights-follow.toml`
(a cube on a translation track carrying a shadowed point light) and
`entity-lights-follow-ref.toml` (the same cube without a light plus a
`[[light]]` driven by the same keyframes): all 12 frames are
byte-identical between the two.

```toml
[[entity]]
name = "candle"
shape = "cylinder"
size = [0.05, 0.24]
position = [0.0, 0.12, -0.5]
count = 30                  # every instance carries its own light
placement = "scatter"
scatter_size = [7.0, 0.0, 4.0]
seed = 21
[entity.light]
kind = "point"              # "point" | "spot" (required)
offset = [0.0, 0.16, 0.0]   # local to the entity (scaled with it); default [0, 0, 0]
intensity = 4500.0          # lumens, >= 0 (required)
color = [255, 170, 80]      # sRGB, default white
range = 3.0                 # m, > 0; Bevy default 20
radius = 0.01               # m, >= 0; Bevy default 0
# spot only:
# direction = [0.0, -1.0, 0.0]  # cone axis in the entity's local frame (required for spot)
# outer_angle = 45.0            # degrees, (0, 90); default 45
# inner_angle = 0.0             # degrees, [0, outer_angle]; default 0
# shadows = true                # default false (see below)
```

**Who can carry a light.** A shape entity (every instance of a `count`
row, in instance order `name#0`, `name#1`, ...), a glTF model (the
light is parented to the model root once the load gate has spawned it,
`attach_model_lights` after `poll_gltf_gate`), and any entity attached
to a model node with `parent = "<model>/<node>"` (the light then
follows the joint, see `entity-lights-rig.toml`). Kits are refused
(several parts, no common root) and so are particle entities (no single
body; a simulated emitter lights its particles with `[entity.emitter]
light_count`, WP-H3).

**Ordering.** Entity lights are spawned at startup in declaration order
(rows in file order, instances in instance order), after the entities
and before the `[[light]]` rows. Bevy's `prepare_lights`
(`bevy_pbr/src/render/light.rs:1164-1310`) sorts point and spot lights
by (point before spot, shadow-enabled first, then entity id) and
entity ids follow spawn order, so the GPU light list order is fixed by
the file (the spawn-order claim is read from the code; the
byte-identical double renders and shards below are the measured
check).

**Shadows and limits.** An entity light casts no shadow unless it says
`shadows = true` (writing `false` is an error, it is the default).
Shadowed entity point lights join the `[lighting]
max_shadowed_point_lights` budget (WP light.shadow-budget) at
`shadow_priority` 0, after `[[light]]` rows of the same priority:
without a budget, more than 16 shadowed point lights in total is a hard
error naming the budget; with one, the first N keep their cubemap.
Bevy itself keeps only `max_texture_array_layers / 6` shadowed point
lights and `max_texture_array_layers - 4 x shadowed directional`
shadowed spots and drops the rest without a message
(`light.rs:1240-1259`); the engine refuses before that: once any entity
spot light asks for a shadow, the scene's shadowed spot lights
(`[[light]] kind = "spot"` always cast one) are capped at 16, each a
full-size map rendered every frame. Unshadowed lights are clustered
(storage buffers on the native path, no fixed cap); a scene takes at
most 4096 entity lights (the `[[light]]` row bound). Measured on
lavapipe at 640x360: 256 entity point lights (range 1) render 4 frames
in 1.7 s (403 MB peak RSS), 4096 in 19.4 s (1.17 GB).

**Styles.** pbr: Bevy's lights. toon and flat: an entity light turns
the style's light loop on (as the per-light `[[light]]` keys do), so
the light shades with its own colour, range and falloff
(`entity-lights-toon.toml`, `-flat.toml`, pbr twin
`entity-lights-styles-pbr.toml`). wire: refused (the wire faces are
unlit).

**Interactions.**

- Planar reflector: the reflection camera sees the same lights
  (`entity-lights.toml` has a mirror floor).
- Baked probes: the bake renders frame `bake_frame` of the same scene
  with its entity lights in place, and the scene text is part of the
  bake key, so any change in `[entity.light]` re-bakes.
  `entity-lights-probe.toml` (a room lit only by a lamp's carried
  light, a 3 x 2 x 3 baked irradiance volume): key ce3b8425... and
  texels a6616b1d... at 25000 lm, key ef5342d6... and texels
  aaa66a24... at 12500 lm, texels e4948f86... for the same room
  without the light.
- OIT: transparency resolve is unchanged; lights inside blended
  lanterns light the opaque floor through the pane
  (`entity-lights-oit.toml`).
- Rig tracks / attachments: a light on an entity parented to a model
  joint swings with the joint (`entity-lights-rig.toml`).
- Physics: the light child has no collider, so the body is unchanged;
  the light falls with it (`entity-lights-physics.toml`). Shards of
  physics scenes differ from the full render as for every physics scene.
- `key_light` scalar tracks and the per-light `[[light]]` keys do not
  address entity lights; animate the entity instead.

**Refused** (each a hard error naming the rule): `[entity.light]` in
style wire; on a kit or a particle entity; unknown kind (directional
and rect have no position to carry); spot without `direction`;
`direction` / `outer_angle` / `inner_angle` on a point light; a zero or
non-finite direction; `outer_angle` outside (0, 90), `inner_angle`
outside [0, outer_angle]; negative intensity, range <= 0, radius < 0;
`offset` / `direction` with other than 3 values; `shadows = false`;
unknown keys; more than 4096 entity lights; shadowed point lights over
the budget; more than 16 shadowed spots once an entity spot casts a
shadow.

### Scenes and checks

- `scenes/entity-lights.toml` (control `entity-lights-off.toml`): 30
  scattered candles each carrying a warm light, a lantern on a
  translation track, a searchlight head on a rotation track carrying a
  spot, a planar-reflector floor.
- `entity-lights-follow.toml` == `entity-lights-follow-ref.toml` on all
  12 frames (no lag).
- `entity-lights-rig.toml`, `entity-lights-toon.toml`,
  `entity-lights-flat.toml`, `entity-lights-styles-pbr.toml`,
  `entity-lights-probe.toml`, `entity-lights-oit.toml`,
  `entity-lights-physics.toml`.
- Negative scenes: `entity-light-wire-neg`, `-kit-neg`, `-emitter-neg`,
  `-spot-nodir-neg`, `-shadows-false-neg`, `-spot-shadow-cap-neg`,
  `-shadow-budget-neg`.
- Unit tests: `scene_file::entity_light_tests`.

### Limits

- One light per entity row (every instance carries a copy). Several
  lights on one object: attach small child entities, each with its own
  table.
- A model's light hangs from the model root; for a joint, attach a
  child entity to `"<model>/<node>"` and give it the light.
- The light inherits the entity's scale in its offset (it is a child);
  Bevy lights ignore scale otherwise.
- An `entity.<name>.visible = false` track hides the carried light
  with its entity (Bevy's inherited visibility: the light is a child;
  measured on a variant of entity-lights-follow, the frames after the
  step stop changing). The light's own intensity and colour are not
  animatable (frozen row `entity.light`).

## Particles carrying lights (WP-H3, `particles.lights`)

A simulated emitter (`[entity.emitter]`) can put point lights on its
particles. The simulation already runs on the CPU (`particle_sim.rs`:
the pool is a pure function of the frame index, re-stepped from the
first step when a render starts mid-shot), so the particle positions,
ages and colours are known exactly every frame; nothing is faked or
read back from the GPU.

```toml
[entity.emitter]
max_particles = 400
rate = 300.0
# ...
light_count = 24          # 1..=1024 and <= max_particles; absent = no lights (default)
light_intensity = 1500.0  # lumens per light at particle alpha 1 (required)
light_range = 2.5         # metres, > 0 (required: no 20 m Bevy default for sparks)
light_radius = 0.02       # metres, >= 0; default 0
light_color = [255, 200, 120]  # sRGB; absent = each light takes its particle's color_over_life
light_select = "oldest"   # "oldest" (default) | "brightest"
```

**How it works.** `light_count` point lights are spawned once with the
emitter (`ParticleLightSlot { emitter, slot }`, emitter order then slot
order), never shadowed (`shadow_maps_enabled = false`; there is no key
to turn shadows on). Every frame `simulate_particles` advances the pool
to the frame, then `particle_light_slots` ranks the living particles
and slot k takes the k-th:

- `oldest`: largest `age` first;
- `brightest`: largest `alpha x luminance(colour)` first (Rec. 709
  weights on the linear light colour);
- ties: lower pool index first (the pool keeps spawn order among the
  living particles; dead ones are removed in place).

The light sits at the particle position (for `follow_space = "local"`
mapped through the followed entity's frame at this frame, exactly like
the billboards), its colour is `light_color` or the particle's
`color_over_life` colour, and its intensity is `light_intensity x
alpha_over_life`, so lights fade out with their particles. A slot
without a particle (fewer living particles than lights) is dark
(intensity 0) at the emitter origin. The light transforms are written
in Update before transform propagation, so the lights are in the
frame they are drawn in. Because the whole selection is a function of
the pool at the frame, a `--frame-range` shard equals the full render
(measured below).

**Styles.** pbr: Bevy point lights. toon / flat: particle lights switch
the style light loop on, like `[entity.light]`. wire: simulated
emitters are refused in wire already.

**Limits and refusals.** At most 1024 lights per emitter and at most
4096 entity + particle lights per scene (the `[[light]]` row bound).
Refused, each a hard error naming the rule: any `light_*` key without
`light_count`; `light_count` 0, above 1024 or above `max_particles`
(lights that could never carry a particle); missing `light_intensity`
or `light_range`; negative intensity, range <= 0, radius < 0; an
unknown `light_select`; `light_count` on a `ribbon_source = "emitter"`
emitter (it emits no particles). The emitter's `light_*` keys are not
animatable (all emitter keys are frozen). Preset particles
(`[entity.particles]`, the closed-form presets) do not take lights.

**Interactions.** Planar reflectors see the lights like any other.
Baked probes: a bake is refused next to history-dependent tables but
not next to emitters; the capture renders the held `bake_frame`, so it
sees the particle lights of that frame (the emitter keys are part of
the scene text and of the bake key; measured: room-bounce-volume plus
an emitter with 8 particle lights bakes texels 08931787..., with 4
lights 480939be..., without the emitter b11495fb...). OIT: unchanged (the lights light
opaque surfaces; additive or blended sprites resolve as before).

### Scenes and checks

- `scenes/particle-lights.toml` (control `particle-lights-off.toml`):
  a fountain of 400 sparks, 24 of them carry lights that light the
  floor and the wall as they fall and bounce.
- `particle-lights-brightest.toml`: the same with `light_select =
  "brightest"` (the lights stay with the young white-hot sparks near
  the nozzle).
- `particle-lights-toon.toml`, `particle-lights-local.toml` (a world
  space spray with 8 lights and a `follow_space = "local"` halo with 4
  fixed-colour lights on a spinning turntable).
- Negative scenes: `particle-light-norange-neg`, `-orphan-neg`,
  `-overcount-neg`, `-ribbon-neg` (an unknown `light_select` is
  rejected by the schema enum and by the engine; covered by the unit
  test, since every shipped scene must validate against the schema).
- Unit tests: `scene_file::particle_light_tests` (the selection rule
  against a sorted pool, frame purity, fixed colour, every refusal).

### Limits

- Lights are point lights only (no spot), and never cast shadows.
- The selection is by rank, so a light can jump from one particle to
  another between frames when the ranking changes (a dying particle
  fades to alpha 0 first, so with an `alpha_over_life` that ends at 0
  the hand-over is dark).
- Each light costs what a clustered point light costs; keep
  `light_range` short.

## Larger baked irradiance volumes (WP-H4, `probe.bake-large`)

**Where the 512-voxel limit came from.** It was ours, not Bevy's:
`MAX_BAKE_VOXELS` in `src/scene_file/probes.rs` (line 37 before WP-H4,
refused at the volume's `resolution` check). Bevy's limits on
irradiance volumes are elsewhere: at most 8 light probes of each kind
per view (`MAX_VIEW_LIGHT_PROBES`, `bevy_pbr/src/light_probe/mod.rs:52`,
nearest to the camera kept, the rest silently dropped; the engine
refuses a 9th), and the volume texture's 3D size (rx x 2 ry x 3 rz
texels, far inside the device's 3D texture limit for 32 per axis). A
bake renders six 90-degree captures per voxel; at 512 voxels that is
3072 views, about 77 s at bake_size 16 on lavapipe, which is why the
limit was set low.

**What changed.** `MAX_BAKE_VOXELS` is now 4096 (16^3). The views of
one bake group are rendered in capture runs of at most
`BAKE_CHUNK_VIEWS` = 3072 (`src/bake.rs`); a group at or under 3072
views is one run, exactly as before, so every existing bake is
unchanged (room-bounce-volume texels b11495fb... with the master binary
and with this one). Each capture is an independent render of the held
frame, so the split does not change the texels: room-bounce-volume
forced into chunks of 18 and 36 views (`DIRECTOR_BAKE_CHUNK_VIEWS`, a
test hook, a multiple of 6) bakes the same b11495fb... texels.
Several volumes were already allowed (up to 8, Bevy's per-view limit);
they now share a scene budget per bake pass:

- at most 24576 capture views (one 4096-voxel volume; six per voxel,
  six per reflection probe) — time;
- at most 50331648 captured texels (views x bake_size^2, the size of
  the largest pre-WP-H4 bake: 512 voxels at bake_size 128, about
  300 MB of half floats held until reduced) — memory.

Both are hard errors naming the budget. File volumes keep their 32 per
axis limit.

**Measured on lavapipe** (`director bake --force`, one process per
row, the capture app start-up included; peak RSS is the largest of the
bake processes so far, measured with `getrusage(RUSAGE_CHILDREN)`):

| Volume | Voxels | Views | Capture runs | Bake time | Texels | Peak RSS |
|---|---|---|---|---|---|---|
| room-bounce-volume 3 x 2 x 3, size 16 | 18 | 108 | 1 | 3.4 s | b11495fb... | |
| same, forced chunks of 18 / 36 views | 18 | 108 | 6 / 3 | 10.5 s / 6.3 s | b11495fb... (identical) | |
| probe-volume-large 12 x 6 x 12, size 16 | 864 | 5184 | 2 | 113.8 s | 58ed97f9... | 448 MB |
| same, forced chunks of 1200 views | 864 | 5184 | 5 | 113.8 s | 58ed97f9... (identical) | 470 MB |
| 16 x 16 x 16, size 16 (scratch scene) | 4096 | 24576 | 8 | 545.7 s | 74dca527... | 506 MB |

About 22 ms per capture view at 16^2, linear in the view count; the
capture images themselves are small (24576 views x 16^2 x 6 bytes =
38 MB), so the renderer, not the captures, sets the memory. Rendering
a scene with a baked 4096-voxel volume costs no more than a small one
(the volume is one 3D texture: 16 x 32 x 48 texels): 1.9 s for the
1-frame scene either way. Practical limits: a 4096-voxel bake is about
9 minutes per bounce on lavapipe (bounces multiply it); bake_size above
16 multiplies the time by the texel count and is capped by the texel
budget (4096 voxels at bake_size 32 fits, at 64 does not).

**Known limit, seen in the renders.** Finer voxels sample closer to the
walls: in probe-volume-large and the 16^3 volume, voxel centres that
fall just inside or behind a 0.2 m wall see its dark inside or the
outside, and the walls show bands one voxel apart (horizontal stripes
on the back wall at 16^3). Keep voxel centres out of solid geometry
(size the volume so its voxel centres sit inside the room) or use
thicker walls; the bake does not move or validate voxel centres.

### Lightmaps (audit only, nothing implemented)

Bevy 0.20.1 applies lightmaps but cannot bake them
(`bevy_pbr/src/lightmap/mod.rs:1-8`: "Bevy doesn't currently have any
way to actually bake lightmaps"). What it offers: a `Lightmap {
image, uv_rect, bicubic_sampling }` component on a mesh entity with a
`StandardMaterial` and a second UV set (`Mesh::ATTRIBUTE_UV_1`);
`StandardMaterial::lightmap_exposure` scales it; lights have
`affects_lightmapped_mesh_diffuse` so a baked light is not counted
twice (`pbr_functions.wesl:470-595`); several lightmaps share a slab
of 4 only with bindless textures (`LIGHTMAPS_PER_SLAB`), otherwise one
lightmap per draw call (atlas with `uv_rect` for instancing). What an
engine bake would need: (1) a second, non-overlapping UV unwrap for
every shape (our primitives have one UV set; glTF models would need
UV1 in the file); (2) a texel-space bake: per lightmap texel, gather
incoming light, which the capture path above cannot do cheaply (one
cube capture per texel is millions of renders) — it needs a CPU or
compute path tracer over the scene's triangles, or rasterised
hemicubes at far lower resolution; (3) seam padding and dilation; (4)
deterministic storage in the bake cache keyed like probes; (5) the
`affects_lightmapped_mesh_diffuse` flags set per light, and a rule for
moving objects (lightmaps are static). Irradiance volumes cover the
same need for this engine today at voxel resolution.
