# Phase 2 acceptance study: how close the engine gets to the reference film

## Current state (after package J, round 2, 2026-11-23)

Engine: branch `wp-j` on master `75b9be7`, release build, lavapipe,
640 x 268 frames. All five shots were re-authored once with every knob
now available:
- the static ambient (`[lighting] ambient_color` / `ambient_brightness`);
- the per-channel grade (`[color-grading.channels]`);
- the fog march dither (`[volumetrics] jitter`);
- the vignette shape.

Grading followed the measured reference, not a fixed recipe. Shot 1 has
cool shadows. Shots 2 to 4 have warm brown shadows. Shot 5 is near
neutral. Shot 3's brightest pixels are cool haze.

Exposure and intensity were also changed:
- The volumetric `light_intensity` was halved in shots 1 and 3, and
  reduced to 0.8 in shot 5.
- The wide shot's rose shaft went from 1.5 to 0.6 Mlm.
- Shot 4 moved from EV100 6.0 to 7.0.

The sheet is `round2-sheet.png` in the study's scratchpad (not
committed). It has the reference on the left and the engine on the
right, frame 12 of each shot.

### Measured against the reference

Values are reference -> engine, on frame 12:
- **Black level:** the 2nd luminance percentile, 0-255.
- **Shadow tint:** blue minus red in the darkest 20 % of pixels.
- **Highlight level:** the mean of the brightest 5 %.

| Shot | Black level | Shadow tint | Highlight level |
|---|---|---|---|
| 1 nave wide | 6.0 -> 5.7 | +1.9 -> +3.7 | 109 -> 196 |
| 2 floor legs | 2.0 -> 1.3 | -7.8 -> -6.1 | 88 -> 173 |
| 3 knight medium | 5.3 -> 3.0 | -15.7 -> -8.5 | 110 -> 196 |
| 4 boss halo | 4.7 -> 11.3 | -13.5 -> -10.5 | 212 -> 234 |
| 5 action ring | 1.7 -> 1.3 | -2.4 -> +1.8 | 168 -> 212 |

Before round 2, every shot except 4 had a black level of 0 and a
neutral or blue shadow tint.

### What now matches

- **Composition and light plan** of all five shots. This was already
  true; see the shot sections below.
- **Black level and shadow hue** (table above):
  - black level is within 2.3 code values of the reference in shots 1, 2, 3 and 5;
  - shadow hue goes the reference's way in shots 1 to 4.
- **Architecture out of the dark.** The organ, piers and floor now read
  out of the dark in shots 1, 2 and 5. Before round 2 that needed the
  `environment.ambient_brightness` track workaround, and the values were
  too low to show the walls.
- **The wide shot's rose shaft** is no longer a flat white slab. The
  long-range blotches are gone; the shafts are dithered.
- **Spring-bone secondary motion** exists. It is shown on the Fox (shot
  6), because no sample model has a cape.

### Remaining gaps, ranked

Each gap is marked **engine** (needs engine work), **asset** (needs
models or textures) or **authoring** (fixable with today's keys).

1. **asset: the knight and the boss.** CesiumMan with primitive armour
   and a primitive boss dominate shots 2 to 5. A hooded, caped knight
   model with a cape joint chain would also put the spring bones to
   use.
2. **authoring: overall key, about one stop.**
   - The engine's highlights are about twice the reference's in shots
     1 to 3 (196 vs 109). The reference is lower key: dim candles and
     soft haze.
   - Lowering exposure further crushes the newly lifted architecture
     again. The two have to be balanced together with ambient, which
     is iterative work.
   - Shot 4 is still too bright and its shadows too high (11.3 vs 4.7).
3. **engine: indirect light in the large interior** (gap 5). Static
   ambient lifts everything evenly, but the reference has bounce light
   pooling near the candles. A baked irradiance volume over the
   22 x 22 x 44 m nave exceeds the 512-voxel limit.
4. **engine: emissive surfaces as light sources** (the ring in shot 5,
   the gold fan in shot 4). Candles carry `[entity.light]` and the sparks
   carry particle lights (`light_count = 16`), but the ring and the fan
   light nothing; a point light stands in for the ring.
5. **engine: water interactions** (gap 9): wakes and ripples on the
   mirror floor in shot 5.
6. **authoring: moon shafts through the lancet windows.** They still
   saturate to flat grey-white in shot 3 (top right). Fixes would be a
   lower moon intensity, or a cookie or occluder on the windows.
7. **authoring: bloom.** No horizontal (anamorphic) streaks were found
   in the five reference frames at full resolution, so `bloom_scale` is
   not used. The candle reflections are vertical streaks, which the
   floor reflector's `blur_stretch` already produces.

The original study (package F) and the per-package notes follow. The
ranked list near the end ("Ranked engine gaps") is the one from package
F; its items 1, 2, 4, 6, 7, 8, 10, 11 and 12 have since been closed, and
3 and 5 partly closed (see the "After package" notes).

Date: 2026-11-23. Engine: master `c9e7125`, release build,
lavapipe (Mesa software Vulkan), 640 px wide frames. Batch F of the
phase 2 plan (WP-F; the plan itself is not part of the repository).

The reference: a reference film, a candle-lit cathedral interior with a
knight and a boss figure (1920x1080, 60 fps, about 2 minutes). It is
third-party material used only as a visual target for this study. It is
not part of this repository, no frame, crop or audio from it is
committed anywhere, and the project has no affiliation with its makers.

Method: the reference film was sampled every 2 s and split into shots. Five shots
that make different demands were rebuilt as scenes in
`scenes/acceptance/`, using only keys documented in
`docs/agent-guide.md`, `docs/mechanisms.md` and the schema, the way an
AI client would: write TOML, render, look, adjust. No `src/` change.
The engine ships no assets, so the cathedral and the boss are built
from primitives, and the knight is CesiumMan (the only humanoid sample
model `scripts/fetch-models.sh` installs) with primitive armour
attached to its joints. The goal was to match lighting, atmosphere,
materials, camera and motion grammar, not asset fidelity.

Verdict in one line: the engine reproduces the **composition, the light
plan and the post look** of the reference recognisably (moonlit blue
nave, rose-window beam, candle field on a black mirror floor, gold
bloom, shallow focus, sparks, shake and blur), but every frame is
dominated by four things it cannot do today: real character assets and
cloth, a fine-grained instancing / placement grammar for set dressing
(hundreds of candles with their own light), true soft area light and
GI in a dark interior, and a controllable ambient term. The details
follow; the ranked gap list is at the end.

## Files

| File | What it is |
|---|---|
| `scenes/acceptance/generate.py` | Writes the two generated fragments (deterministic; no randomness) |
| `scenes/acceptance/cathedral.toml` | Include fragment (generated): floor mirror, 12 clustered piers, arcades and ribs (tubes), walls with lancet openings, roof, choir wall, rose window (polar pattern mask on emission; hex before package I), organ case + 41 gilded pipes, dais, 350 candles + 350 flames (scatter), 46 candle point lights, rose-window spot with a cookie |
| `scenes/acceptance/boss.toml` | Include fragment (generated): boss stand-in as a parent/child group (lathe gown, capsule torso, clear-coated "porcelain", crown, emissive halo, 36-tube radial gold fan, wavy tube sword) |
| `scenes/acceptance/knight.toml` | Include fragment: CesiumMan + 11 primitive armour pieces attached to joints (`parent = "knight/<joint>"`) |
| `scenes/acceptance/s1-nave-wide.toml` | Shot 1, wide nave (ref 0:56) |
| `scenes/acceptance/s2-floor-legs.toml` | Shot 2, floor-level tracking on the legs (ref 0:18) |
| `scenes/acceptance/s3-knight-medium.toml` | Shot 3, knight medium close-up (ref 0:28) |
| `scenes/acceptance/s4-boss-halo.toml` | Shot 4, boss low angle with the gold fan (ref 0:38) |
| `scenes/acceptance/s5-action-ring.toml` | Shot 5, action shot with shock ring and sparks (ref 1:36) |
| `scenes/acceptance/s6-fox-tail.toml` | After package J: spring-bone tail on the Fox in the side aisle (no reference shot; stands in for the knight's cape) |

`scripts/check-scene-schema.py` now also validates
`scenes/acceptance/*.toml` (it only globbed `scenes/*.toml` and
`scenes/gltf/*.toml`, so scenes in a subdirectory were never checked).

## The reference, shot by shot

The film has a letterboxed 2.39:1 first part (0:00 to about 1:10) and a
full 16:9 second part with on-screen overlays (1:10 to the end). Hard
cuts detected at 6, 39, 42, 45, 46 and 78 s; most shots are long, slow
camera moves.

Recurring content: a gothic cathedral nave (clustered piers, pointed
arcades, rib vaults, lancet windows, a rose window over a gilded pipe
organ), a floor of standing black water acting as a near-perfect
mirror, several hundred tea-light candles on the floor (each a small
warm light with a vertically stretched reflection), cool moonlight
through the windows as volumetric shafts in a light haze, dust motes.
The boss figure is about 5 m tall, porcelain-white and armoured, with
gold detail, a gold halo and crown, a large radial fan of gold pipes
behind it, and a wavy sword. The knight is hooded, in dark, worn steel,
with a round shield, a sword and a cloth cape.

### Shot 1, wide nave (0:56)

On screen: symmetric one-point-perspective view down the nave; rose
window glowing at the top centre with a soft vertical beam onto the
boss; pillars receding left and right, cool blue-grey; candles in
loose clusters over the whole floor; the boss and the rose window
reflected in the water; knight in the foreground walking away from the
camera, cape moving. Haze everywhere, raising the blacks to blue-grey;
a few motes. Camera: slow push-in. Post: warm/cool split (cool
shadows and air, warm candle highlights), soft bloom on the flames,
mild vignette, letterbox.

Scene uses: `[[include]]` x3, `[environment] preset = "night"` +
`environment.ambient_brightness` track, moon directional (shadows,
volumetric), volumetric spot with a hex `[light.cookie]` for the rose
beam, a wide rect light as the candle bounce on the organ, 46 scattered
candle point lights, `[entity.reflector]` floor with normal-noise
distortion, hex pattern mask as emissive map (rose window), metal +
anisotropy (organ pipes), clear coat (organ case, boss), CesiumMan walk
clip + bone track + attachments, translation and rotation tracks,
simulated dust emitter, `[volumetrics]`, `[[camera]] ev100`, AgX,
bloom, vignette, film grain, `[color-grading]` with sections.

### Shot 2, floor-level legs (0:18)

On screen: camera a few centimetres over the water; armoured legs
stride across frame, feet nearly touching their own sharp reflection;
behind, warm wood panelling and a row of candles turned into large
soft bokeh; amber grade; slight ripple where a foot lands.

Scene uses: everything shared, plus a low warm rect key, CesiumMan
walk clip moving along a translation track, tracking camera,
`[shadows] contact = true` (moon `contact_shadows = true`), bokeh DoF
at 1.8 m, f/0.5.

### Shot 3, knight medium close-up (0:28)

On screen: hooded knight, chest to above the head, centred; worn dark
steel with a gold sun emblem; warm rim from the right, cool fill from
the left; background pillars and candles in heavy bokeh; on-screen text
(out of scope). Camera almost locked off, slight drift; the knight
turns his head a few degrees.

Scene uses: warm spot rim with `soft_shadows` (PCSS), cool rect fill,
`[[probe]] kind = "reflection" source = "bake"` around the knight,
additive bone track on the neck (head turn), camera track noise
(handheld drift), bokeh DoF at 2.7 m, f/0.4.

### Shot 4, boss low angle (0:38)

On screen: the boss from below, filling the frame; her face, crown
and halo at the top centre in front of the rose window tracery; the
fan of gold pipes blazing warm white with strong bloom; gilded organ
pipes behind; the wavy sword at frame right. Slight upward tilt.

Scene uses: boss fragment (clear coat porcelain, anisotropic gold,
emissive halo and fan), rect key light, organ bounce rect, baked
reflection probe around the boss, gaussian DoF, bloom with low-frequency
boost, highlight gain.

### Shot 5, action shot (1:36)

On screen: third-person camera over the knight's shoulder; the boss
crouched to the left inside a ring of gold light expanding over the
water; sparks and splashes; reflections of everything; on-screen
overlays (out of scope). Fast motion, camera shake, motion blur.

Scene uses: boss and knight fragments, translation / rotation tracks,
an additive shoulder bone track (sword arm), an unlit torus with a
scale param track (the ring) plus a point light, a spark emitter
(bursts, gravity, drag, ground collision, ribbon trails, additive,
colour over life), a splash emitter (lit, soft sprites,
`soft_distance`), camera noise (shake), `[motion-blur]`.

## Per-shot comparison

### The overall look, honestly

Looking at the five pairs side by side:

- **Tonal balance is off in every shot.** The reference sits in a
  soft, lifted mid-grey-blue range with detail everywhere and only the
  flames clipping; the engine frames are much more contrasty: black
  regions with no detail (the right half of shot 1, the background of
  shot 3), and over-bright, washed-out subjects (the white stand-in
  legs in shot 2, the boss and fan in shot 4). Part of it is
  authoring time (exposure and grading were tuned shot by shot for
  less than an hour each), part is the lack of indirect light and of
  an ambient control (gaps 2 and 5 below), part is the white
  stand-in assets.
- **Hue**: the reference grade is cool-neutral with warm accents. The
  warm shots (2, 4) came out red-pink instead of amber, because
  saturated orange lights pushed through AgX and bloom drift toward
  red; the cool shots (1, 3, 5) are more saturated blue than the
  reference's grey-blue.
- **Candles** read as rows of bright white cylinders. The reference's
  are short tea-lights whose bodies are barely visible; only the
  flames and their streaked reflections read. Authoring (shape and
  brightness of the bodies) plus gap 1 and gap 6.
- **Composition and camera grammar** are the closest part: the wide
  symmetric nave with the rose window on axis, the floor-level stride
  with reflections, the low angle on the boss with the fan, and the
  over-the-shoulder action shot all read as the same shots.
- **Assets dominate the close shots** (3 and 4): no amount of lighting
  makes CesiumMan with spheres look like the hooded knight.

The side-by-side sheet (reference left, engine right, one row per
shot) is `final-sheet.png` in the study's scratchpad (not committed;
regenerate with the scenes and the reference). Judgements below are
by eye on that sheet and on the individual frames unless a number is
given.

### Shot 1: what matched

- Composition and light plan read as the same shot: symmetric nave,
  rose window top centre with a beam falling onto the boss, cool blue
  air, warm candle field at the bottom.
- The rose beam's cookie in the fog gives streaky, tracery-like
  structure in the shaft, close to the reference's soft rays.
- Moonlight through the left lancets draws diagonal shafts and blue
  light on the piers.
- Floor mirror shows the boss and the candles; the warm candle field
  against cool architecture gives the reference's colour contrast.

### Shot 1: what did not

| Gap | Class | Notes |
|---|---|---|
| Candles do not light their surroundings like the reference; each flame is emissive geometry and the 46 point lights are scattered independently of the 350 candles | (a) | Generic knob: a light that can be attached to every instance of an instanced entity (or "instanced light" rows sharing the entity's scatter stream), or emissive meshes contributing light. Bevy 0.20.1 has no emissive-mesh lighting in the raster path (only `bevy_solari`, ray-traced); per-instance point lights are plain Bevy `PointLight`s, so the missing piece is engine grammar, not Bevy. Workaround used: same seed/count/area on the candle bodies and flames so flames sit on candles (relies on the documented per-(seed, i) scatter stream being shared across rows; scale jitter still differs in effect because the flame scale is non-uniform) |
| Reflections of the candles are round dots, not the reference's vertical streaks | (d) | `[entity.reflector] blur` is an isotropic 48-tap disk (`docs/mechanisms.md`, Planar reflection, Knobs). The streaks need an anisotropic (vertical) blur on the reflection or a rough-surface stretched lookup. Bevy has no planar reflection at all (`examples/3d/mirror.rs` only), so this is engine code in `director_reflector.wesl` |
| The reflection shows no fog: the haze stops at the waterline in the reflected image | (d) | Documented: the mirrored camera has no `VolumetricFog`. Visible in the wide shot as a too-clean, too-dark reflection |
| Rose window is a honeycomb, not radial tracery | (a)/(c) | Patterns are cartesian (`grid`, `offset_rows`, `hex`, `voronoi`, ...). A polar pattern kind (cells in angle x radius) would close it; Bevy has nothing to expose. A texture file would also do (asset) |
| Architecture reads as smooth cylinders and boxes | (b)/(c) | Mouldings, capitals, tracery and vault webs are assets. With primitives it is authoring effort; the generator is 330 lines for a crude nave |
| Overall fill: the reference's blacks are lifted blue-grey with visible detail; ours are near black on the side away from the moon | (a)/(d) | No GI in a closed interior except a baked probe; baking a volume over a 22 x 22 x 44 m nave at a useful resolution exceeds the 512-voxel limit and the bake would capture 46 shadowed lights. Ambient light is only settable through an `[environment]` preset (see the docs section) |
| No letterbox | (c) | Not an engine gap: rendered at 640x268 (2.39:1) directly |
| Knight: white CesiumMan with dark primitive pieces, no cape motion | (b) + (a) | Asset; cape motion needs secondary motion (WP-E4, not built) |

### Shot 2: what matched

- The grammar of the shot: floor-height camera tracking a stride, legs
  reflected crisply in the water, a candle row melted into large
  bokeh behind, warm amber grade. This is the closest of the five.
- Bokeh DoF gives round, bright discs from the flames, the right
  character.

### Shot 2: what did not

| Gap | Class | Notes |
|---|---|---|
| Legs are CesiumMan's white textured legs | (b) | A glTF model's base colour, roughness and metalness cannot be overridden (`[entity.material]` on a model takes only clearcoat, anisotropy, emissive weight, reflectance, specular tint, unlit, fog; "the file owns them"). Generic knob that would help stand-ins: a base-colour multiply / metalness / roughness override on model materials (Bevy's `StandardMaterial` has the fields; this is a deliberate engine rule, not a Bevy limit) |
| In mid-stride the feet float above their reflections | (b)/(d) | CesiumMan's walk clip moves the hips up and down and the model is placed on a track at y = 0; no foot locking / ground alignment. The reflection is geometrically right (it reveals the float) |
| No ripples where the foot touches the water | (a) | Would need a local, animated normal perturbation on the reflector (ripple decals or a dynamic normal map driven by events). `[water]` waves are global and cannot be a reflector. Bevy has nothing; engine work |
| Contact shadows change nothing visible here | (d) | `[shadows] contact` runs, but on a dark mirror floor lit mostly from the camera side the effect is lost; Bevy's jitter also makes them dithered (documented) |

### Shot 3: what matched

- Lighting plan: warm rim from one side, cool fill from the other,
  dark figure against blurred candles and haze.
- Bokeh DoF background with warm discs.
- The baked reflection probe works without fuss (bake about 8 s,
  cached, recorded in the manifest).

### Shot 3: what did not

| Gap | Class | Notes |
|---|---|---|
| The figure is unrecognisable as the reference's knight (hood is a sphere, chest a squashed sphere, CesiumMan visible between pieces) | (b) | Asset. The attachments themselves work (they follow the joints, including through the bone track) |
| No cloth hood / cape folds or motion | (a)/(b) | Secondary motion (WP-E4). Bevy 0.20.1 has nothing (no spring bones or cloth in `bevy_animation-0.20.1/src`, checked by search) |
| DoF needs f/0.4 to blur a background 10 m away at 640 px | (d) | Physical CoC is correct, but there is no artistic override (Bevy's `DepthOfField` has no CoC scale; it does have `max_depth`, which the engine does not expose). The documented "rule of thumb" warning is accurate |
| The worn metal, emblem, scratches | (b) | Texture assets |
| The thin anisotropic sword blade shows a saw-tooth highlight along its edge | (d) | Specular aliasing of a thin, high-anisotropy metal cylinder at 640 px, through bokeh DoF; MSAA does not cover shading aliasing and TAA is refused for determinism. Not investigated further |
| A rendering artefact seen while authoring: blotchy, jagged dark holes in the haze behind the figure when the rose-window spot was volumetric | (d) | Volumetric spot (2.5 Mlm, 40 m range, cookie) seen 15 to 30 m away: its shadow map carves irregular pixel-stepped holes into the shaft. Raising the moon's `shadow_map_size` to 4096 and setting cascades did not change it, removing `volumetric` from the spot did. So the wide shot keeps a separate volumetric copy of the spot and the close-ups use a non-volumetric one. Quality limit of volumetric spot shadows at long range on lavapipe |

### Shot 4: what matched

- The silhouette idea: white figure, gold radial fan behind the
  shoulders, halo, wavy sword, gilded pipes behind, rose window
  above; bloom on the fan.
- Clear-coat porcelain and anisotropic gold render and respond to the
  rect key; the baked probe gives the gold something to reflect.

### Shot 4: what did not

| Gap | Class | Notes |
|---|---|---|
| The figure is a cone with spheres; no face, filigree, sculpted armour | (b) | Asset |
| The fan reads cream-white, not saturated gold with dark gaps; the frame has a pale veil | (c)/(d) | Tuning effort: the first versions were washed out by bloom with `bloom_low_frequency_boost` and by the volumetric ambient term in front of the camera; lowering both helped. AgX also desaturates the brightest gold. A per-highlight saturation control exists in `[color-grading.highlights] saturation` but was not tuned to the end |
| The organ pipes behind are flat-lit | (a)/(c) | No bounce from the candle field; faked with a wide rect light. Rect lights cast no shadows (Bevy has no rect-light shadow maps), so the fake light leaks through everything |

### Shot 5: what matched

- Action grammar: over-the-shoulder camera, an expanding ring of light
  on the water (unlit torus on a scale track, reflected by the floor),
  sparks with short trails bouncing on the floor, camera shake from
  track noise, motion blur on moving lights.
- The whole scene is a pure function of the frame index: three full
  renders of all 24 frames agreed except one pixel in one frame of one
  run (item 10 of the mismatches).

### Shot 5: what did not

| Gap | Class | Notes |
|---|---|---|
| The ring is a thin hard torus; the reference's ring is a glowing band with a soft falloff and a light wake over the water, and it lights the boss from below | (a) | A light that follows an animated shape and scales with it (light attached to an entity, or emissive geometry as a light source) would close most of it; the point light added at the centre is a poor stand-in |
| Splash reads only faintly | (c)/(d) | Lit alpha soft sprites at 0.22 m; tuning effort. No flipbook texture assets for water (asset) |
| Sparks have the right motion, but no light: the reference sparks light the knight and the floor | (a) | Same gap as the candles: particles cannot emit light. Bevy has no particle system at all; the engine's emitter would need a "N brightest particles become point lights" option |
| Motion blur from track noise looks right, but stride/preview renders do not match the full render (see "Documentation and behaviour mismatches") | doc | |
| Knight seen from behind is a black cape slab; reference shows a cloth cape with folds and motion | (b) + (a) | Asset + secondary motion |
| On-screen text and overlays | out of scope | By the plan (text and overlays composited outside the engine) |

## What was verified by running, and what was judged by eye

Run (numbers from the renders on this host):

- Every scene validated and rendered (`director render`, exit 0).
- Determinism: shots 1 to 4 were rendered at `--stride 6` (frames 0,
  6, 12, 18) and shot 5 in full (24 frames, because of motion blur),
  at least twice each, a third time where two runs disagreed; runs
  were compared with `director diff`, per-frame hashes and a per-pixel
  check. Results are in the table below.
- `scripts/check-scene-schema.py` passes with the new scenes.
- Each mismatch listed in the next section was reproduced with a
  minimal change of one variable (noted per item).

Judged by eye: every "matched" / "did not" statement in the per-shot
tables, by looking at the frames and the side-by-side sheet. No
perceptual metric against the reference was computed; with stand-in
assets any pixel metric would measure the assets, not the engine.

| Scene | Frames compared | Identical | Note |
|---|---|---|---|
| s1-nave-wide | 0, 6, 12, 18 (stride 6), 3 runs | 2 of 3 runs identical; run b differs in frame 12 by 2 pixels, 1 code value (x 140-141, y 242) | lavapipe flicker class (item 10 below) |
| s2-floor-legs | 0, 6, 12, 18, 2 runs | all identical | |
| s3-knight-medium | 0, 6, 12, 18, 2 runs | all identical | includes a probe bake (cache hit on run b) |
| s4-boss-halo | 0, 6, 12, 18, 2 runs | all identical | includes a probe bake |
| s5-action-ring | all 24 frames, 3 runs | 2 of 3 runs identical; run b differs in frame 8 by 1 pixel, 1 code value (x 125, y 249) | same class; motion blur needs the full sequence |

## Documentation and behaviour mismatches (bugs in an AI-native engine)

Each item says what the docs say, what happened, and how it was
checked.

1. **Preview / stride frames are not the full render's frames when a
   scene has film grain.** `docs/agent-guide.md` step 3: "Preview
   frames are byte-identical to the same-named frames of a full render
   ... a preview *is* the full render, sampled", and §11.3: the grain
   is keyed on `FrameTick`, "so saved frame N always carries pattern
   N". Measured on shot 5 with motion blur removed: `--frames 13
   --stride 6` against a full 13-frame render differs on every frame,
   including frame 0 (mean abs diff 2.20, 88 % of pixels). With
   `film_grain_*` also removed the same comparison is identical (frame
   6 and 12 exactly; frame 0 within a sub-0.0001 mean, see item 10).
   So the grain pattern follows something other than the scene frame
   in a strided run. Real bug in the engine or in the docs' claim.
2. **Preview / stride frames also differ with motion blur.** The
   motion-blur section documents the limit for `--frame-range` shards,
   but the agent guide's preview promise has no caveat. Measured (grain
   removed): stride-6 frames 6 and 12 differ from the full render (mean
   abs diff 1.06 / 1.13, about 39 % of pixels); frame 0 is identical.
   An AI that previews a motion-blur scene and then "diffs preview
   against full" as the guide suggests will see a failure it was told
   cannot happen.
3. **No ambient-light knob.** `[environment]` accepts only `preset`,
   `fog_density` and `fog_directional_light_color`. Without the table,
   Bevy's default ambient (80 cd/m²) applies, which at the exposure a
   night interior needs (EV100 6) is a bright grey veil over every
   unlit surface (shot 3 was washed out until this was found). The only
   control is the animatable `environment.ambient_brightness`, which
   needs a preset, and a preset brings a sun, a sun disc, distance fog
   and sky colour with it. The guide never tells an author how to set
   ambient light. Bevy has `AmbientLight` (`bevy_light-0.20.1/src/ambient_light.rs:12`)
   with colour and brightness: a static `[lighting] ambient_color /
   ambient_brightness` (or similar) is a small exposure.
4. **The preset sun takes the scene's first light, and root lights
   come before included lights.** With a preset, the first
   `[[light]]` is the sun ("no color and no count on it"). In a scene
   that includes a fragment with lights, the first light is the root
   file's first light, not the fragment's, so the error
   "`the first [[light]] takes the [environment] preset's sun colour,
   so its color would be ignored`" pointed at a spot light in the root
   file while the author had just removed `color` from the fragment's
   moon. The message does not name the light (all lights here have
   names). The ordering of root versus included lights is not
   documented in the level-loading section.
5. **An inert key in a shared fragment is a hard error in every
   scene that includes it.** `bone_mode = "add"` on the knight model
   (needed by shot 3's head-turn track) made shots 1 and 2 fail with
   "bone_mode is set but no param track addresses
   entity.knight.bone.<node>.*". Workaround: dummy bone tracks in
   those shots. Same family: the cathedral fragment's volumetric
   lights force every including scene to carry an enabled
   `[volumetrics]` table; `[volumetrics] enabled = false` is documented
   as "the off switch ... otherwise inert" (§9.2) but is refused next
   to a volumetric light (`density = 0.0` works). The no-silent-no-op
   rule is right for a single file; for fragments it blocks reuse.
6. **A bone `rotation` track in the default `override` mode replaces
   the joint's rest rotation, not just the clip's.** On CesiumMan,
   whose joints have non-identity rest rotations, a small head-turn
   track `[0, 0, -12]` folded the head down by about 90 degrees with no
   clip playing. The docs say override "replaces the clip's rotation";
   they do not say that without a clip it replaces the bind pose, or
   that "add" is what a small offset needs. Not a bug, a trap worth one
   sentence.
7. **`docs/mechanisms.md` §7.6 is titled "Cameras — there is no
   `[[camera]]` section"** although `[[camera]]` exists and is
   documented later (and in the guide).
8. **Stale "Known limits" in the simulated emitter section**: "No
   soft-particle depth fade, no per-particle rotation, no texture
   atlases or flipbooks" and "Followed paths are the translation track
   only (rotation tracks do not rotate the emitter)". Soft particles,
   flipbooks and `follow_rotation` all exist (agent guide, later
   sections). The same section says the world steps "one frame (1/24
   s ...)" where it means 1/fps.
9. **Stale schema descriptions on `[[light]]`** (`director schema`):
   `direction` "Directional lights only" (spot and rect need it),
   `position` "Point lights only; a directional light must NOT give
   this" (spot and rect too), `count` / `radius` / `range` "Point
   lights" (spot rows take them), `volumetric` "Directional and point
   lights" (spot works), `shadows` "Directional lights only" (spot
   lights cast shadows always). An AI reading the schema first, as
   the guide recommends, is told spot lights cannot be positioned.
10. **Run-to-run flicker.** Shot 1 (stride 6, three runs): run b's
    frame 12 differed from runs a and c in 2 pixels by 1 code value
    (x 140-141, y 242). Shot 5 (24 frames, three runs): run b's frame 8
    differed from a and c in 1 pixel by 1 code value (x 125, y 249).
    Every other frame of every scene was identical across runs. The
    guide documents a one-off lavapipe ±1 LSB flicker (2-of-3 runs
    agreeing); these are two more sightings, both in the lower part of
    the frame where candles, their point lights and the planar
    reflector overlap. Exact-hash pinning of these scenes would be
    brittle.
11. **`check-scene-schema.py` did not see scenes in subdirectories**
    other than `scenes/gltf/` (fixed in this change for
    `scenes/acceptance/`). MCP `list_scenes` is documented as "Scenes
    under `scenes/`"; whether it recurses was not checked.
12. **`director diff` without `--out` writes `diff-contact-sheet.png`
    into the current directory** (here the repository root). The guide
    shows `--out` as optional without saying where the default goes.
13. **Entity instancing is poorer than light instancing.** Light rows
    take `placement = "line"` with a `step` vector, `"grid"` with
    `columns` and per-axis `grid_spacing`, `"ring"`, `"scatter"` with a
    3D box. Entity rows take only `grid` (square, one spacing), `line`
    (along X only, one spacing) and `scatter` (XZ only, forced random
    yaw and 0.85 to 1.25 scale). A row of piers along Z, a ring of fan
    blades, or candles without random scale cannot be instanced; the
    study generates 1000+ lines of TOML instead. Documented, but an
    asymmetry an author trips on.
14. **Log line "gltf material overrides: 12 mesh(es) carry their
    overridden material"** for a scene whose only model (CesiumMan)
    has one mesh and eleven attached primitive shapes. It looks like
    the attachments are counted as model meshes; harmless, but it reads
    as if the override touched the armour.

Error messages that were good: unknown joint names list every valid
node; unknown `[environment]` keys list the three valid ones; the
contact-shadow and volumetric no-op errors say exactly what to add.
The volumetric one could name the light, as could the preset-sun one.

## Bevy 0.20.1 facts checked for this list

Read in `~/.cargo/registry/src/*/`:

- `bevy_render-0.20.1/src/view/mod.rs:585` `ColorGradingSection` has
  only scalar `saturation`, `contrast`, `gamma`, `gain`, `lift`: no
  per-channel (coloured) lift/gamma/gain, so split toning (teal
  shadows, warm highlights) is not in Bevy's grading. The engine's
  `[shader-patch] hook = "post.color"` can do it in WGSL (not used
  here). The tonemapping LUTs are fixed built-ins
  (`bevy_core_pipeline-0.20.1/src/tonemapping/mod.rs:58-66`); no user
  LUT.
- `bevy_light-0.20.1/src/ambient_light.rs:12` `AmbientLight` (colour,
  brightness): present, not exposed statically.
- `bevy_light-0.20.1/src/volumetric.rs:78-104` `FogVolume` with
  `density_texture` and offset: exposed via density noise; several
  volumes are supported by Bevy, the engine exposes one box.
- `bevy_post_process-0.20.1/src/bloom/settings.rs:123` `Bloom::scale`
  (anamorphic bloom) and `:118` `max_mip_dimension`: not exposed.
  Anamorphic bloom is one way to get streaky highlights.
- `bevy_post_process-0.20.1/src/effect_stack/vignette.rs:37-55`
  `Vignette` has `radius`, `smoothness`, `roundness` besides
  intensity: only the strength is exposed.
- `bevy_post_process-0.20.1/src/dof/mod.rs:80-116` `DepthOfField` has
  `max_depth`: not exposed. No CoC scale in Bevy.
- `bevy_core_pipeline-0.20.1/src/oit/`: order-independent transparency
  exists; no `src/` file references it (WP-B4 not done). It panics with
  MSAA (`oit/mod.rs:139`).
- No particle system, no spring bones or cloth, no emissive-mesh
  lighting in the raster path, no planar reflection component, no
  screen-space GI in Bevy 0.20.1's `bevy_pbr` (vendored copy listed:
  ssao, ssr, light_probe, lightmap, volumetric_fog, atmosphere, no
  ssgi).

## Ranked engine gaps

Ranked by how much of the remaining distance to the reference each one
closes, across the five shots. Sizes are rough (S: under a day, M: a
few days, L: a week or more of one agent, including the phase's usual
identity and determinism checks).

| Rank | Gap | Generic primitive that closes it | In Bevy 0.20.1? | Size |
|---|---|---|---|---|
| 1 | Lights tied to instanced or animated geometry: candles, sparks, the ring | `light` sub-table on an entity row (one light per instance, sharing the row's placement stream and following the entity's tracks/parent), and an emitter option "the N brightest particles carry point lights" | No (plain `PointLight`s; the binding is engine grammar) | M |
| 2 | Ambient light control | static `ambient_color` / `ambient_brightness` without a preset | Yes, `AmbientLight` | S |
| 3 | Secondary motion for capes, hoods, hair | spring-bone chains on glTF nodes (deterministic, frame-index pure), WP-E4 | No | L |
| 4 | Recolouring a stand-in model | base-colour multiply, roughness, metalness overrides on model materials | Yes (`StandardMaterial` fields; engine rule forbids) | S |
| 5 | Indirect light in a large dark interior | baked irradiance volumes beyond 512 voxels per volume, or several volumes tiled automatically over a box; lightmaps for static geometry | Yes, `IrradianceVolume`, `Lightmap` (engine bake limits) | M |
| 6 | Wet-floor highlights as vertical streaks; fog in reflections | anisotropic blur axis on `[entity.reflector]`; volumetric fog on the mirrored camera | No planar reflection in Bevy; `VolumetricFog` could be copied to the mirrored camera | M |
| 7 | Entity placement grammar | the light row's placement set (`line` + `step`, `grid` with columns and per-axis spacing, `ring`, 3D scatter, optional random yaw/scale) for entities | n/a (engine grammar) | S |
| 8 | Polar / radial patterns | a pattern kind in angle x radius (rose windows, fans, wheels, shield faces) | No | S |
| 9 | Interactions with water | ripple / wake decals on the reflector's normal (event or track driven) | No | M |
| 10 | Post knobs Bevy already has | `Bloom::scale` (anamorphic), vignette radius/smoothness/roundness, DoF `max_depth`, more than one `[volumetrics]` box | Yes | S |
| 11 | Split toning | coloured lift/gamma/gain or a user 3D LUT | No (scalar sections, fixed LUTs); `post.color` patch is the workaround | S to M |
| 12 | Volumetric spot shadows at long range | filtered / higher-resolution spot shadow maps for the fog march | Unknown: how Bevy's fog march samples spot shadow maps was not read; whether a larger map or filtering in the march fixes it was not tested | S to M, needs investigation |

Not engine gaps: the knight, the boss, sculpted architecture,
textures, flipbook sprites for water (assets, out of scope); on-screen
text and overlays (out of scope by the plan); letterbox (render at 2.39:1).

## After package H (2026-11-23)

Package H closed gaps 1, 5 (in part) and 7 of the ranked list above.
Engine: branch `wp-h`, release build, lavapipe.

- **Gap 1, lights tied to geometry.** `[entity.light]` puts a point or
  spot light on every instance of an entity row, on a model, or on an
  entity attached to a model joint (`light.entity-attached`), and
  `[entity.emitter] light_count` puts point lights on the oldest or
  brightest living particles (`particles.lights`). In the study,
  `cathedral.toml` (regenerated by `generate.py`) replaces the 46
  free-floating scattered candle lights with 46 candles that carry
  their own light at the wick (rows `candle_lit_a` / `candle_lit_b`),
  and the sparks of `s5-action-ring.toml` carry 16 lights. Measured
  against the pre-H renders (frames 6 and 12, mean abs diff / pixels
  differing): s1 0.93-1.07 / 10.6 %, s2 0.77-0.97 / 17-20 %, s3
  4.86-4.90 / 31-32 %, s4 0.05-0.06 / 6-7 %, s5 2.59-2.80 / 42-44 %.
  Judged by eye: the glow pools now sit under visible flames, and in
  shot 5 the floor around the spark burst picks up moving warm light. It is a small change at this exposure; the
  reference's candle field is still much denser and brighter (several
  hundred lit candles), which is now an authoring choice and a
  performance question (4096 unshadowed entity lights render 4 frames
  in 19.4 s at 640x360 on lavapipe), not a missing primitive.
- **Gap 5, indirect light in a large interior.** The 512-voxel limit
  was the engine's own (`MAX_BAKE_VOXELS`); a baked volume now takes
  up to 4096 voxels (about 9 minutes of capture per bounce at
  bake_size 16 on lavapipe), within a scene budget of 24576 views and
  50331648 texels per pass. Not applied to the study: a 22 x 22 x 44 m
  nave needs volumes whose voxel centres stay out of the piers and
  walls (finer volumes show voxel-spaced banding next to thin walls),
  and one 4096-voxel bake pass would take longer than rendering all
  five shots. Lightmaps: audited only (Bevy
  applies them but cannot bake them; see docs/mechanisms.md).
- **Gap 7, placement grammar.** Entity rows take the light-row layouts
  (`scene.placement-rows`). The study's candle rows use them for the
  lit candles (3D scatter with the old light row's seed, a line on the
  altar step).

Still open from the list: ambient control (2, owned elsewhere),
secondary motion (3), model recolouring (4), reflection streaks (6)
and the rest.

## After package I (2026-11-23)

Package I closed gap 4, most of gap 6, gap 8 and the "more than one
`[volumetrics]` box" item of gap 10, and fixed two engine bugs found on
the way (physics shards, silently truncated arrays). Engine: branch
`wp-i`, release build, lavapipe. Measured on frames 6 and 12 of each
shot against the same shots rendered by the package H binary with the
package H scenes and assets (mean abs diff on the 0-255 scale / share
of pixels that differ).

- **Gap 4, recolouring a stand-in model.** `[entity.material]` on a
  glTF model now takes `base_color`, `roughness` and `metalness`
  factors, per material or for all, with `base_color_texture = "drop"`
  for a flat colour (`gltf.material-factors`). `knight.toml` turns
  CesiumMan's white textured body into dark steel (base colour
  `[52, 54, 60]`, texture dropped, metalness 1, roughness 0.38). Shot 2
  14.5 / 40 % (frame 12), shot 3 8.5-9.2 / 56-57 %. Judged by eye: the
  knight now reads as a dark armoured figure like the reference
  instead of a white mannequin with stripes; it is still a smooth
  mannequin with primitive armour (the asset is the remaining gap).
  The boss is built from primitive shapes, not a model, and already
  carries porcelain (clear coat) and gold (metal, anisotropy) shape
  materials, so the model overrides do not apply to it; shot 4 is
  nearly unchanged where the floor is out of view (frame 6 0.0001 /
  0.02 %, frame 12 0.13 / 3 %). Its fan still reads pale cream rather than gold at
  this exposure (emissive + tonemapping), an authoring issue.
- **Gap 6, wet-floor streaks and fog in reflections.** The cathedral
  floor reflector uses `blur_stretch = 8` and `volumetrics = true`
  (`reflections.planar-blur`, `reflections.planar-fog`). Candle flames
  on the floor now reflect as vertical streaks as in the reference,
  and the haze appears in the reflection. Shot 1 2.3-2.5 / 26-30 % (with
  the rose window change below), shot 5 6.9-8.2 / 43-47 %. The reflection of the bright boss is
  dimmer and softer than before (the stretched kernel spreads it). The
  per-pixel roughness-driven blur (`blur_from_roughness`) is available
  but not used in the study (the floor has no roughness map).
- **Gap 8, polar patterns.** The rose window uses the new `polar`
  pattern kind (16 spokes, 3 rings, rounded) instead of a hex grid, and
  so do the cookies of the rose-window spot and its volumetric copy in
  shot 1; it now reads as a rose window with radial tracery.
- **Gap 10 (in part).** `[[volumetrics.volumes]]` adds further fog
  boxes (`volumetrics.volumes`); not used in the study yet.
- **Bugs.** A `--frame-range` shard of a physics scene used to render
  the spawn pose; it now simulates from frame 0 (the shots have no
  physics). Fixed-size arrays with extra values (`position = [1, 2,
  3, 4]`, a 4-value colour) were silently truncated; they are now hard
  errors. No shipped scene relied on it (all 401 scenes and 4
  fragments parse identically under the strict reader).

Still open from the list: ambient control (2, owned elsewhere),
secondary motion (3), indirect light in the large interior (5),
water interactions (9), the other post knobs of 10 (owned elsewhere),
split toning (11) and volumetric spot shadows at range (12).

## After package J (2026-11-23)

Package J addressed:
- gap 3 (secondary motion), in part;
- gap 11 (split toning);
- gap 12 (volumetric spot shadows at range).

Engine: branch `wp-j`, release build, lavapipe. Before/after numbers
compare frame 12 of each shot rendered with the package J binary,
before and after this note's scene changes. They are given as mean abs
diff on the 0-255 scale and the share of pixels that differ. The
reference frames were taken from the film at the shot's timestamp and
cropped to 640 x 268.

### Gap 3: secondary motion (spring bones)

`[[spring]]` (`animation.spring`) simulates a chain of glTF joints:
- VRM 1.0 spring-bone update;
- fixed 240 Hz sub-steps;
- deterministic across shards and strides.

**No usable cape chain.** The knight's cape cannot use it, because no
sample model the engine fetches has a cape chain. CesiumMan has no
cloth joints, and RiggedSimple is a two-bone cylinder.

**Demonstrated on the Fox instead.** The new shot
`scenes/acceptance/s6-fox-tail.toml` puts the Fox in the cathedral's
side aisle, with the shot 2 moon, haze and grade:
- the Fox walks and turns 60 degrees at frames 8 to 14;
- its three-joint tail lags the turn, swings out and settles.

**Still open:** a real cape needs an asset with a cape chain; the
mechanism is in place.

### Gap 11: split toning

All five shots now carry a `[color-grading.channels]` lift / gain
(`grading.channels`):
- a cool lift, which raises the crushed blacks;
- a warm gain on the highlights.

Shot 4 gets almost no lift, because its blacks were not crushed.

Measured values, engine before -> after (reference):
- **Black level:** the 2nd luminance percentile.
- **Shadow tint:** blue minus red of the darkest 20 % of pixels.
- **Highlight tint:** red minus blue of the brightest 5 %.

| Shot | Black level | Shadow tint (B-R) | Highlight tint (R-B) | Diff before/after |
|---|---|---|---|---|
| 1 | 0.0 -> 8.0 (6.0) | +0.1 -> +8.4 (+1.9) | -12.8 -> +20.0 (+7.7) | 10.5 / 100 % |
| 2 | 0.0 -> 3.7 (2.0) | 0.0 -> +2.4 (-7.8) | +39.3 -> +63.5 (+36.9) | 7.5 / 100 % |
| 3 | 0.0 -> 4.3 (5.3) | 0.0 -> +3.1 (-15.7) | +35.4 -> +55.4 (-17.7) | 8.9 / 100 % |
| 4 | 16.3 -> 16.0 (4.7) | -1.4 -> -2.3 (-13.5) | +7.5 -> +35.1 (+50.8) | 5.0 / 99.8 % |
| 5 | 0.0 -> 5.3 (1.7) | +15.1 -> +14.4 (-2.4) | +25.7 -> +59.0 (+71.0) | 9.1 / 100 % |

The diff includes the march jitter below.

**What changed:**
- **Blacks:** no shot has pure black any more.
- **Highlights:** they moved warm in every shot, as in shots 1, 2, 4
  and 5 of the reference.

**Where this departs from the reference:**
- **Shadows in shots 2 to 4.** The cool lift follows the brief. As
  measured, though, the reference's shadows in shots 2 to 4 are warm
  brown, not cool. There the lift was kept small.
- **Shot 3 highlights.** The reference's brightest pixels are the cool
  haze; ours are the candles. The warm gain therefore moves shot 3 away
  from the reference.
- **Tinting cannot fix exposure.** The remaining tonal gap is exposure
  and haze brightness. In shots 1 and 3, the moon shafts saturate to
  flat grey-white.

### Gap 12: volumetric spot shadows at range

**Cause** (reproduced in `scenes/volumetric-spot-far.toml`; analysis
in `docs/mechanisms.md` §9.8):
- The fog march takes `step_count` equal steps per pixel, from the box
  entry to the first surface, with no dither.
- On 20-40 m rays a step is about 1 m, wider than the shadow sheets
  that the occluders cut.
- So the shaft aliases into contours and blotchy holes. Their edges
  jump wherever the surface behind changes.

**What is not the cause:**
- **The shadow map.** A directional `shadow_map_size` of 8192, which
  also sizes spot maps, did not help.
- **Cascades and cube faces.** A spot has none.

**The fix: `[volumetrics] jitter`** (`volumetrics.jitter`).
- It is a static per-pixel dither of the march start, as a fraction of
  one step, implemented in the forked fog shader.
- It is deterministic: no frame input, so shard == full.

Measured on shot 3 with a volumetric copy of the rose spot, as the
blurred mean abs diff to a 256-step render:

| Variant | Diff to 256 steps |
|---|---|
| 48 steps, no jitter | 2.57 |
| 48 steps, jitter 1 | 1.23 |
| 96 steps, jitter 1 | 0.50 |

**Applied to the shots:** all five use `jitter = 1.0`, which also
dithers the moon's shafts.

**Close-ups still use the non-volumetric rose spot**, for a different
reason now. Seen from 10-20 m with the shots' fog settings, its shaft
saturates the haze to flat white. That is an authoring and exposure
problem, not an artefact. The wide shot keeps its volumetric copy.

### Still open

- Ambient control (2, owned elsewhere).
- A cape asset (3).
- Indirect light in the large interior (5).
- Water interactions (9).
- The other post knobs of 10 (owned elsewhere).

### Round 2 (same day, after the rebase on master `75b9be7`)

The grade above was redone once against the measured reference. Shots 2
to 4 now get warm brown lifts instead of cool ones, and shot 5 a
near-neutral lift.

The base level now comes from the static `[lighting] ambient_color` /
`ambient_brightness` (30-60 cd/m²), not the
`environment.ambient_brightness` track. The vignette shape is set.

The saturated haze was fixed by authoring:
- the volumetric `light_intensity` was reduced;
- the wide shot's rose shaft went from 1.5 to 0.6 Mlm;
- shot 4 moved from EV100 6 to 7.

The numbers and the ranked remaining gaps are in "Current state" at the
top of this file.
