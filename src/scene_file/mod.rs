//! M4: declarative TOML scene files.
//!
//! A scene file is parsed into plain TOML DTO structs (serde `Deserialize`)
//! and converted into the M2/M3 types (`Timeline`, `Track`, …) plus a list
//! of entities/lights for the scene setup below. The timeline/style types
//! are deliberately NOT serde-derived (`TrackValue` holds a Bevy `Vec3`),
//! and Bevy's `serialize` feature is NOT enabled — the DTOs use `[f32; 3]`
//! arrays and plain `f32`s, and convert.
//!
//! Scene files are read with `std::fs`, NOT the Bevy asset server (the
//! asset server resolves paths against its asset root; `std::fs` paths
//! are resolved against the process working dir).
//!
//! Format (see `scenes/orbit.toml` for a full example):
//!
//! ```toml
//! name = "orbit"
//! style = "pbr"            # resolved via style::style_by_name
//! duration_frames = 48
//! width = 640              # optional, default 640
//! height = 360             # optional, default 360
//!
//! # Environment preset (item 2): ONE line changes the place — sky
//! # (clear color), sun position/intensity, fog and ambient light — in
//! # every style, from the same scene file. No [environment] = the style
//! # pack's own clear color / lights, exactly as M4 behaved.
//! [environment]
//! preset = "sunset"        # day | sunset | night | foggy
//! fog_density = 0.02       # optional (loop 8): overrides ONLY the
//!                          # preset's fog density (0.008 for sunset) —
//!                          # sky, sun and ambient stay the preset's.
//!                          # Finite and >= 0 (hard error); 0.0 = no fog.
//! fog_directional_light_color = [255, 190, 90]  # optional: arms the
//!                          # fog inscattering term (needs a directional
//!                          # light in the scene to do anything visible).
//!
//! [[light]]
//! name = "key"             # optional; the address param tracks use
//! kind = "point"           # point | directional
//! position = [4.0, 8.0, 4.0]
//! intensity = 600.0        # starting value; keyframes live in the timeline
//!
//! # A directional light has no position — it shines from everywhere
//! # along one direction (the sun). `direction` is the direction the
//! # light TRAVELS (from the light toward the scene), following Bevy's
//! # `DirectionalLight` convention (it shines along its transform's
//! # forward, -Z); the engine normalizes it. `intensity` is then
//! # illuminance in lux (Bevy's default daylight is 10000; 400 is a
//! # low sun, 1000 an overcast day). `position` on a directional light
//! # and `direction` on a point light are hard errors, as is a missing
//! # `direction` on a directional light or a zero `direction`.
//!
//! The toon/flat key-light direction follows the scene's key light:
//! the first directional light wins (toward = -travel); else the
//! first point light (toward = the normalized light position, seen
//! from the scene origin — a single uniform cannot be per-pixel, and
//! the origin is the scene centre); else the fixed (4, 8, 4)
//! direction. A point light at the origin inserts nothing (no
//! direction toward it) and the fixed direction stands.
//! [[light]]
//! kind = "directional"
//! direction = [0.2, -0.25, 0.94]
//! intensity = 400.0
//! shadows = true           # optional, default false: the light casts
//!                          # shadows (Bevy cascaded shadow maps). `shadows`
//!                          # on a point light is a hard error — point lights
//!                          # in this engine already always cast shadows, so
//!                          # the key would be meaningless there (true would
//!                          # change nothing, false would be a lie).
//! volumetric = true        # optional, default false (loop 9): this
//!                          # directional light is a volumetric light — it
//!                          # scatters inside the `[volumetrics]` fog volume
//!                          # and draws light shafts. Requires `shadows =
//!                          # true` on the same light (Bevy samples its
//!                          # shadow map to carve the shafts) and an enabled
//!                          # `[volumetrics]` table; both missing cases are
//!                          # hard errors, never silent no-ops. On a point
//!                          # light this is a hard error (directional only
//!                          # in this round).
//!
//! # Volumetric fog / light shafts (loop 9): Bevy's raymarched
//! # `VolumetricFog` + one `FogVolume` box. The density field is
//! # uniform unless [volumetrics.density_noise] is set, the ray jitter is pinned to 0.0,
//! # and every knob is a fixed TOML parameter — repeat renders are
//! # bit-identical. The volume is only visible when a directional
//! # light with `volumetric = true` (and `shadows = true`) lights it:
//! # Bevy strips the whole pass when no volumetric light exists, so
//! # an enabled table with no such light is a hard error, and so is a
//! # volumetric light with no enabled table.
//! [volumetrics]
//! enabled = true           # optional master switch, default true;
//!                          # false = the table is inert
//! density = 0.1            # optional FogVolume density, default 0.1;
//!                          # finite and >= 0 (0.0 = volume invisible)
//! color = [255, 255, 255]  # optional fog color, sRGB, default white
//! absorption = 0.3         # optional, default 0.3; finite and >= 0
//! scattering = 0.3         # optional, default 0.3; finite and >= 0
//! scattering_asymmetry = 0.5 # optional Henyey-Greenstein g, default
//!                          # 0.5; finite and in (-1, 1). Higher = shafts
//!                          # flare more looking toward the light.
//! light_tint = [255, 255, 255] # optional, sRGB, default white
//! light_intensity = 1.0    # optional, default 1.0; finite and >= 0
//! ambient_color = [255, 255, 255] # optional, sRGB, default white
//! ambient_intensity = 0.1  # optional, default 0.1; finite and >= 0
//! step_count = 64          # optional raymarch steps, default 64; >= 1
//! jitter = 1.0             # optional march dither, a fraction of one
//!                          # step in (0, 1]; absent = none (WP-J3)
//! center = [0.0, 2.0, 0.0] # optional box centre [x, y, z], default
//!                          # [0, 2, 0]; each component finite
//! size = [30.0, 8.0, 30.0] # optional box size [x, y, z] in metres,
//!                          # default [30, 8, 30]; each finite and > 0
//!
//! # How volumetric fog composes with distance fog (both may be on):
//! # distance fog hazes every surface by depth, in-shader, everywhere;
//! # volumetric fog raymarches only inside the box and adds extinction
//! # + inscattered light (the shafts) on top of the finished frame.
//! # Neither wins — they stack. A scene with volumetrics but no
//! # distance fog (e.g. preset `day`, density 0) still shows shafts
//! # inside the box; a scene with distance fog but no volumetrics has
//! # no shafts. The pass is style-agnostic (it runs after the main
//! # pass), so shafts appear in pbr, toon and flat alike.
//!
//! # Scalar style knobs (loop 7): the optional `[style-params]` table
//! # exposes the toon/flat shader uniforms as scene data. Absent = the
//! # packs' hard-coded values (the defaults below), so existing scenes
//! # render bit-for-bit as before; set to the defaults = byte-identical
//! # to absent (see `scenes/spec-toon-defaults.toml` /
//! # `scenes/spec-flat-defaults.toml`). Ranges are hard errors naming
//! # the knob and the rule; unknown keys are hard errors naming the key.
//! [style-params]
//! toon_shadow_boundary = 0.05  # [0, 1], must be < toon_mid_boundary
//! toon_mid_boundary = 0.6      # [0, 1], must be > toon_shadow_boundary
//! toon_spec_threshold = 0.92   # [0, 1]
//! toon_rim_strength = 0.5      # [0, 1] (every toon material in a scene;
//!                              # the demo ground's 0.15 is demo-only)
//! toon_rim_power = 3.0         # (0, 64]
//! toon_emissive_strength = 0.0 # [0, 1] (sun disc keeps 1.0)
//! flat_ambient_floor = 0.35    # [0, 1]
//! flat_diffuse_scale = 1.0     # [0, 2]
//!
//! The table is inert in `pbr`/`wire` (it parses, changes nothing)
//! and has no effect on the demo scene (no TOML, nowhere to put it).
//! It applies to glTF re-materialed meshes too (same knobs, same
//! values as the shape paths).
//!
//! Ambient occlusion (loop 9): the optional `[ao]` table
//! exposes Bevy 0.20.1's `ScreenSpaceAmbientOcclusion` (VBAO/XeGTAO
//! — the plugin is already added by Bevy's `PbrPlugin`, so the
//! engine only puts the component on the camera). Absent = off,
//! bit-identical to before. Present = on (unless
//! `enabled = false`, which is byte-identical to absent).
//! [ao]
//! enabled = true       # optional, default true when the table is present
//! quality = "high"     # optional: low | medium | high | ultra (default high)
//! radius = 0.7285      # optional, must be finite and > 0 (default Bevy's 0.7285)
//! thickness = 0.25     # optional, must be finite and >= 0 (default Bevy's 0.25)
//! Applies to pbr (Bevy's SSAO natively — `pbr_fragment.wesl`
//! multiplies the INDIRECT diffuse by the SSAO factor), toon and
//! flat (the custom shaders sample the same SSAO texture and
//! multiply their diffuse color by Bevy's `ssao_multibounce`
//! factor — see `toon.wesl` / `flat.wesl`). A `[ao]` table on a
//! `wire` scene is a hard error (no diffuse term to occlude).
//! There is NO strength knob: Bevy's component exposes only
//! quality / radius / thickness, so the engine exposes exactly
//! those. Enabling AO also switches the camera to `Msaa::Off`
//! (Bevy requires it — SSAO extract skips any other MSAA), so the
//! AO pin differs from the no-AO pin by SSAO + the MSAA switch
//! together; the radius probes isolate SSAO alone.
//! Determinism: without TAA the SSAO noise is a fixed Hilbert LUT
//! (no frame-count term — see `AoSettings`), so repeat renders are
//! identical. Unknown keys in `[ao]` are hard errors.
//!
//! Depth of field (loop 10): the optional `[dof]` table exposes
//! Bevy 0.20.1's `DepthOfField` (the plugin is already added by
//! `PostProcessPlugin`, so the engine only puts the component on
//! the camera). Absent = off, bit-identical to before. Present = on
//! (unless `enabled = false`, which is byte-identical to absent).
//! [dof]
//! enabled = true         # optional, default true when the table is present
//! mode = "gaussian"      # optional: gaussian | bokeh (default gaussian)
//! focal_distance = 10.0  # optional, metres to the plane in focus, must be finite and > 0
//! aperture_f_stops = 1.0 # optional, must be finite and > 0 (default Bevy's f/1.0 — wide open)
//! sensor_height = 0.01866 # optional, metres (default Super 35 18.66mm)
//! max_circle_of_confusion_diameter = 64.0 # optional, pixels, must be finite and > 0
//! Applies to every style (a post pass on color + depth, after
//! bloom, before tonemapping — no prepass required: the plugin sets
//! TEXTURE_BINDING on the view depth texture itself). There is NO
//! max_depth knob: Bevy's default (infinity) stands, so the sky /
//! clear color blurs at most to the max circle of confusion.
//! Determinism: a pure function of the frame's color + depth, no
//! temporal state — repeat renders are identical, and frame-range
//! shards match full renders. Unknown keys in `[dof]` are hard errors.
//!
//! Motion blur (loop 10): the optional `[motion-blur]` table
//! exposes Bevy 0.20.1's `MotionBlur` (also already in
//! `PostProcessPlugin`). Absent = off, bit-identical to before.
//! [motion-blur]
//! enabled = true         # optional, default true when the table is present
//! shutter_angle = 0.5    # optional, 0..1 is physical (0.5 = 180 degrees at 24fps); must be finite and > 0
//! samples = 1            # optional, per-pixel samples per direction (1 = 3 taps); must be >= 1
//! The component `#[require]`s the motion-vector prepass, which
//! the engine never adds by hand — Bevy auto-inserts it. Frame 0
//! of a run has no motion (the pre-roll renders the frozen tick,
//! so previous == current) and is byte-identical with the table
//! on or off; the blur appears from frame 1, where the vectors
//! span the previous frame. Determinism: repeat full runs are
//! identical (pinned frame 12), but a frame's blur depends on
//! the PREVIOUS frame, so frame-range shards do NOT match full
//! runs for motion-blur scenes (a shard's first frame has no
//! history) — the only mechanism in the registry with this
//! limit; see `MotionBlurSettings`. Unknown keys are hard errors.
//!
//! Anti-aliasing (loop 10): the optional `[aa]` table. Absent =
//! off in the sense that nothing is inserted — the camera keeps
//! Bevy's default MSAA 4x, bit-identical to before.
//! [aa]
//! msaa = 0               # optional: 0 | 4 samples (0 = off); absent = Bevy default 4x. 2 and 8 are hard errors — they do not render on lavapipe (see resolve_aa)
//! fxaa = true            # optional: single fullscreen FXAA pass after tonemapping; false = absent
//! fxaa_sensitivity = "high" # optional: low | medium | high | ultra | extreme (default high); errors without fxaa = true
//! smaa = true            # NO-GO on lavapipe: hard error (see below); false = absent
//! smaa_preset = "high"   # optional: low | medium | high | ultra (default high); errors without smaa = true
//! sharpening_strength = 0.8 # optional (WP-B1): Bevy ContrastAdaptiveSharpening, (0, 1]; 0 / absent = off
//! sharpening_denoise = true  # optional: errors without sharpening_strength
//! `msaa = 4` is byte-identical to no `[aa]` table (the default,
//! proven by the pin). `[ao]` enabled + `msaa` != 0 is a hard
//! error (SSAO requires `Msaa::Off`); `msaa = 0` + `[ao]` is
//! consistent and allowed. SMAA is a documented NO-GO on lavapipe
//! (`smaa = true` is a hard error): the three passes run with all
//! components ready and the real LUTs loaded, yet change no pixels
//! (see docs/mechanisms.md, Anti-aliasing) — use FXAA or MSAA
//! instead. FXAA is a pure function of the finished frame (no
//! history, no frame-count term), so repeat renders are identical
//! and frame-range shards match full runs. TAA is a documented NO-GO
//! — history accumulation
//! breaks the frame-purity rule — and has no key in this table.
//! Unknown keys in `[aa]` are hard errors.
//! Reflections (loop 10, wave 2): the optional `[reflections]` table
//! exposes Bevy 0.20.1's `ScreenSpaceReflections` (SSR, deferred
//! only) and one `LightProbe` reflection probe. Absent = off,
//! bit-identical to before. PBR-only: SSR raymarches the deferred
//! G-buffer and probes feed the PBR env-map path, so the table on a
//! non-PBR scene is a hard error (the `[gi]` precedent), never a
//! silent no-op. SSR knobs without `ssr = true` are a hard error
//! (the bloom precedent).
//! [reflections]
//! ssr = true                  # optional switch, default false
//! ssr_min_roughness = [0.08, 0.12]  # optional [lo, hi] in [0, 1], lo <= hi
//! ssr_max_roughness = [0.55, 0.6]   # optional [lo, hi] in [0, 1], lo <= hi
//! ssr_thickness = 0.25        # optional, finite and >= 0
//! ssr_linear_steps = 10       # optional, >= 1
//! ssr_linear_march_exponent = 1.0   # optional, finite and > 0
//! ssr_bisection_steps = 5     # optional, >= 0
//! ssr_use_secant = true       # optional bool
//! ssr_edge_fadeout = [0.0, 0.0]    # optional [lo, hi] in [0, 1], lo <= hi
//! [reflections.probe]
//! preset = "sunset"           # optional: day | sunset | night | foggy;
//!                             # default = the scene's [environment] preset, else "day"
//! position = [0.0, 1.0, 0.0]  # optional box centre, default [0, 1, 0]
//! size = [4.0, 3.0, 4.0]      # optional box full extents, each > 0
//! falloff = 0.25              # optional, [0, 0.5]: blend ratio inside the box edges
//! intensity = 1.0             # optional, finite and >= 0
//! The probe cubemap is authored from its preset's sky colour (the
//! same builder as `[gi]` — Bevy 0.20 ships the probe consumer but no
//! scene-capture baker, so a probe reflects the sky, not scene
//! geometry). The probe
//! carries `ParallaxCorrection::Auto`. SSR reflects on-screen geometry
//! only; the probe is the off-screen complement. Enabling SSR also
//! switches the camera to `Msaa::Off` (deferred rendering has no
//! MSAA). Determinism: SSR noise is a PCG fallback keyed on pixel +
//! `globals.frame_count` (this build has no `bluenoise_texture`
//! feature), and the frame count at capture is fixed by the fixed
//! pre-roll — repeat renders are identical (verified by the
//! render-twice gate on the SSR scene, not by this argument).
//! Unknown keys in `[reflections]` / `[reflections.probe]` are hard
//! errors.
//! # Procedural sky (loop 10): the optional `[sky]` table replaces
//! # the flat preset clear colour with a gradient sky dome (generated
//! # 512x256 equirectangular texture on an inward-facing sphere,
//! # radius 40 m around the origin) with a sun glow and fBm clouds.
//! # The gradient is ONE model shared with `[gi]`: when both tables
//! # are present, the GI cubemap is built from the sky's resolved
//! # zenith/horizon, not the flat preset colour (see `gi.rs`).
//! # Absent = the flat preset clear colour, bit-identical to before.
//! # Requires an `[environment]` preset (the preset's sky is the
//! # horizon default and its sun position is the glow) and style
//! # pbr / toon / flat — a `[sky]` table on a wire scene is a hard
//! # error (the wire pack renders everything as lines).
//! [sky]
//! zenith_color = [70, 130, 200]  # optional sRGB [r,g,b]: overhead
//!                          # sky. Omitted = the preset sky darkened
//!                          # by 0.5 in LINEAR space (not gamma — a
//!                          # gamma-space darkening would land too dark).
//! horizon_color = [135, 206, 235] # optional sRGB [r,g,b]: horizon
//!                          # sky. Omitted = the preset sky colour.
//! sun_glow = 0.5          # optional 0..=1, default 0.5: sun-glow
//!                          # strength around the preset sun direction
//! clouds = 0.6            # optional 0..=1, default 0.0 (no clouds):
//!                          # cloud coverage (fBm, seeded — same seed,
//!                          # same clouds)
//! cloud_seed = 7           # optional, default 0
//! cloud_scale = 4          # optional integer cells around the sky,
//!                          # 1..=32, default 4 (the field tiles, so
//!                          # the seam wraps)
//! cloud_octaves = 3        # optional integer fBm octaves, 1..=8
//! cloud_color = [255, 255, 255] # optional sRGB [r,g,b], default white
//! # The dome is unlit in every style (PBR unlit material, toon/flat
//! # emissive) and never casts shadows. It is a set piece, not an
//! # entity: no TimelineTarget, no tracks. Fog applies to the dome
//! # like any surface (a foggy preset reads mostly fog colour).
//! # Clouds are a 2D equirectangular field (stretch near the poles,
//! # no parallax); the glow is centred on the preset sun direction,
//! # not the clamped sun-disc position (a few degrees apart).//!
//! [[entity]]
//! name = "cube"
//! shape = "cube"           # cube | sphere | disc | plane | cylinder | cone | capsule | torus | extrude | lathe | tube | mesh ([entity.geometry]; docs/mechanisms.md)
//! size = [1.0, 1.0, 1.0]   # cube [x,y,z]; sphere/disc [radius]; plane [w] or [w,d]
//! position = [0.0, 0.5, 0.0]
//! color = [124, 144, 255]  # sRGB u8, passed to the active StylePack
//! scale = [1.0, 1.0, 1.0]  # optional, default [1,1,1] (non-uniform scale)
//! rotation = [0.0, 0.0, 0.0] # optional Euler degrees, default [0,0,0]
//! outline = false          # optional per-entity override (loop 7):
//!                          # false = no shell on this entity; true =
//!                          # shell (closed meshes only — true on a
//!                          # disc/plane is a hard error). Omitted = the
//!                          # shape default (cube/sphere yes, disc/plane
//!                          # no); glTF models default to true.
//!
//! # Outlines (loop 7, toon only): the inverted-hull shell is a
//! # parameterised mechanism, not a hardcoded hack.
//! [outline]
//! width = 1.12             # optional shell scale factor, default 1.06;
//!                          # must be finite and > 1.0 (hard error)
//! color = [255, 0, 0]      # optional shell color, sRGB [r,g,b],
//!                          # default [0, 0, 0] (black)
//! enabled = true           # optional master switch, default true;
//!                          # false = no shells anywhere in the scene
//! # A `[outline]` table on a non-toon scene is a hard error (the other
//! # packs ignore outlines by design, so the table would be silently
//! # meaningless). Every shell is `NotShadowCaster`: the outline is a
//! # stylistic screen effect and casts no shadow, so toon shadows match
//! # PBR's exactly.
//!
//! # Materials / textures (loop 9): the optional `[entity.material]`
//! # subtable of an `[[entity]]` entry. Procedural textures only
//! # (generated in code from a seed — no image files): value-noise fBm
//! # albedo variation, a noise normal map, and noise roughness /
//! # metalness maps, plus scalar roughness / metalness. Absent = the
//! # flat-color material, bit-identical to before. Full grammar:
//! # docs/mechanisms.md §8.
//! [[entity]]
//! name = "rock"
//! shape = "sphere"
//! size = [1.0]
//! position = [0.0, 1.0, 0.0]
//! color = [150, 140, 130]
//! [entity.material]
//! noise_seed = 42           # integer, default 0 — same seed, same texture
//! noise_scale = 4           # integer cells across the texture, 1..=32
//! noise_octaves = 3         # integer fBm octaves, 1..=8
//! albedo_noise = 0.6        # 0..=1, 0 = off: noise darkens the base color
//! normal_strength = 1.5     # 0..=4, 0 = off: noise normal map (PBR only)
//! roughness_map = true      # noise drives roughness (G channel)
//! metalness_map = true      # noise drives metalness (B channel)
//! roughness = 0.35          # optional scalar 0..=1 (multiplies the map)
//! metalness = 0.0           # optional scalar 0..=1 (multiplies the map)
//! diffuse_transmission = 0.8 # 0..=1, 0 = off: flipped-Lambertian
//!                          # translucency — skin, wax, leaves (PBR only)
//! # Normal / roughness / metalness maps and diffuse_transmission are
//! # PBR-only (toon/flat take the albedo texture only — their shaders
//! # have no roughness, normal or transmission model); a
//! # `[entity.material]` table on a wire scene is a hard error; on a
//! # glTF model it takes only the WP-B2 override keys below.
//!
//! # Texture maps: `[entity.material.maps.<slot>]` feeds one slot from
//! # an image file (path relative to this scene file; read + decoded at
//! # parse time, a missing file is a hard error). Slots: base_color,
//! # normal, height (derives a bump normal), roughness, metallic,
//! # emissive, occlusion. Full grammar: docs/mechanisms.md ("Texture
//! # maps", `material.texture-maps`).
//! [entity.material.maps.base_color]
//! path = "../assets/textures/test-tiles.png"
//! uv_scale = [2.0, 2.0]     # one UV placement per material (all maps agree)
//! wrap = "repeat"           # repeat | clamp | mirror
//! filter = "nearest"        # linear | nearest
//! strength = 1.0            # per-slot meaning (base_color: lerp from white)
//!
//! # Procedural patterns: `[entity.material.pattern]` bakes a cell
//! # pattern (grid | offset_rows | checker | stripes | hex | voronoi)
//! # into color / height / roughness / mask images at parse time; a map
//! # reads one with `pattern = "<output>"` instead of `path`. Full
//! # grammar: docs/mechanisms.md ("Procedural patterns").
//! [entity.material.pattern]
//! kind = "offset_rows"
//! cells = [4, 8]            # integer cells per axis per texture repeat
//! gap_width = 0.08          # fraction of a cell
//! [entity.material.maps.height]
//! pattern = "height"        # derives the bump normal
//!
//! # Height-driven relief (needs a height map on the material):
//! [entity.material.parallax]   # Bevy parallax mapping, pbr only
//! method = "relief"            # occlusion | relief
//! layers = 32
//! [entity.material.displacement] # CPU subdivision + displacement
//! subdivisions = 4             # 0..=8 levels
//! scale = 0.1                  # metres at height 1 above midlevel
//! midlevel = 0.5
//! # Full grammar: docs/mechanisms.md ("Height-driven relief").
//!
//! # Forward decals (loop 10): the optional `[[decal]]` table places a
//! # textured quad just above a surface — a ground stain, a wall poster —
//! # without editing any model. PBR only (a table on a non-PBR scene is a
//! # hard error). The camera gets a DepthPrepass only when the scene has
//! # decals. Full grammar: docs/mechanisms.md (decal.forward section).
//! [[decal]]
//! name = "stain"
//! kind = "stain"              # stain | poster
//! position = [0.8, 0.02, 1.2]
//! size = [3.0, 3.0]           # [width, depth] in metres, both > 0
//! color = [70, 45, 25]        # sRGB
//! seed = 11                   # stain blotch shape (poster ignores it)
//! depth_fade_factor = 8.0     # optional, default 8.0, must be > 0
//! # rotation = [90.0, 0.0, 0.0] # optional Euler degrees, default [0,0,0];
//! # [90,0,0] stands the quad up facing +Z (a poster on a wall).
//!
//! # Occlusion culling (loop 10): the optional `[culling]` table.
//! # Present = opt-in (occlusion defaults true when the table is
//! # present); the camera gets a DepthPrepass + OcclusionCulling and
//! # directional lights get OcclusionCulling for their shadow cascades.
//! # Pixel-identical by construction; the gate is identical pixels +
//! # measured time. Style-agnostic. Full grammar: docs/mechanisms.md
//! # (culling.occlusion section).
//! [culling]
//! occlusion = true
//!
//! # Transparency / refraction (loop 10): more `[entity.material]`
//! # knobs, all PBR-only (a transmission switch on a non-PBR style is
//! # a hard error — the toon/flat shaders have no refraction model).
//! # Bevy's screen-space transmission: `transmission > 0` routes the
//! # material to the `Transmissive3d` pass and refracts the scene
//! # behind it (the engine inserts `ScreenSpaceTransmission` on the
//! # camera whenever any entity uses it — without the component Bevy
//! # silently falls back to opaque routing). `roughness` doubles as
//! # the frosted-glass knob: it blurs the refraction (deterministic —
//! # no TAA, so the blur noise is a pure function of pixel position).
//! [entity.material]
//! transmission = 1.0        # 0..=1, 0 = off: specular transmission
//! thickness = 0.5           # >= 0 metres, 0 = thin film (no distortion)
//! ior = 1.52                # > 0, default 1.5 (glass 1.52, water 1.33)
//! attenuation_color = [200, 220, 230]  # sRGB, default white
//! attenuation_distance = 2.0 # > 0 metres; default None (no absorption)
//! diffuse_transmission = 0.5 # 0..=1, 0 = off: translucency (thin
//!                          # materials — leaves, paper; opaque pass,
//!                          # no camera component needed)
//! # Switch rules (hard errors, the bloom-knob idiom): thickness /
//! # attenuation need transmission > 0 or diffuse_transmission > 0;
//! # ior needs transmission > 0 (specular only); attenuation needs
//! # thickness > 0 (at thickness 0 the ray exits immediately and the
//! # attenuation factor is exactly 1). Full grammar:
//! # docs/mechanisms.md (transparency section, loop 10).
//!
//! # StandardMaterial scalars (WP-B2, pbr only; Bevy field names,
//! # Bevy defaults when absent; toon/flat refuse every one):
//! [entity.material]
//! clearcoat = 1.0                       # 0..=1, 0 = no coat layer
//! clearcoat_perceptual_roughness = 0.1  # 0..=1, default 0.5; needs a coat
//! anisotropy_strength = 0.8             # 0..=1, 0 = isotropic
//! anisotropy_rotation = 1.5708          # RADIANS -2pi..=2pi; needs strength
//! emissive = [4.0, 1.0, 0.2]            # LINEAR RGB 0..=100000, default black
//! emissive_exposure_weight = 0.0        # 0..=1; needs emission
//! reflectance = 0.5                     # 0..=1 (0.5 = F0 4%)
//! specular_tint = [255, 255, 255]       # sRGB; not on metalness = 1
//! cull_mode = "back"                    # back | front | none
//! double_sided = false                  # true needs cull_mode none / front
//! unlit = false                         # true refuses every shading key
//! fog_enabled = true
//! # Clear-coat maps: maps.clearcoat (R), maps.clearcoat_roughness (G),
//! # maps.clearcoat_normal. On a glTF model `[entity.material]` takes
//! # clearcoat, clearcoat_perceptual_roughness, anisotropy_*,
//! # emissive_exposure_weight, reflectance, specular_tint, unlit,
//! # fog_enabled and overrides EVERY material of the model. Full
//! # grammar: docs/mechanisms.md ("StandardMaterial scalars").
//!
//! # Transparency (WP-B4, pbr only). Per material, Bevy's AlphaMode
//! # and depth_bias; per scene, Bevy's order-independent transparency
//! # (OIT: per-pixel sorting of every blended fragment, so crossing or
//! # nested transparent meshes and particles behind glass blend in
//! # depth order) and the ScreenSpaceTransmission fields. All off by
//! # default. Full grammar: docs/mechanisms.md ("Transparency: alpha
//! # modes, order-independent transparency and transmission settings").
//! [entity.material]
//! alpha_mode = "blend"   # opaque | mask | blend | premultiplied |
//!                        # alpha_to_coverage (needs MSAA) | add | multiply
//! alpha = 0.5            # 0..=1, default 1; needs a non-opaque mode
//! alpha_cutoff = 0.5     # (0, 1]; needs alpha_mode = "mask"
//! depth_bias = 0.0       # sort-distance offset + constant depth bias
//! [transparency]
//! order_independent = true      # turns MSAA off; something must blend
//! oit_layers = 8                # 1..=32, fragments sorted exactly
//! oit_fragments_per_pixel = 4.0 # (0, 16], fragment buffer size
//! oit_alpha_threshold = 0.0     # 0..=1, skip fainter fragments
//! transmission_steps = 1        # 0..=16; needs a transmissive material
//! transmission_quality = "medium" # low | medium | high | ultra
//!
//! # Water (loop 10): the optional `[water]` table places one water
//! # surface — a subdivided plane displaced per frame by CPU Gerstner
//! # waves (a pure function of the frame index), with a
//! # `StandardMaterial` using specular transmission (refraction) and
//! # the PBR specular term (reflection: sun glint + the `[gi]` sky env
//! # map when the scene has one). PBR only (hard error otherwise).
//! # No planar mirror pass exists in Bevy — reflection is the specular
//! # term, not a mirrored re-render (see the spec for the honest limit).
//! [water]
//! enabled = true            # optional master switch, default true
//! center = [0.0, 0.0, 0.0]  # optional surface centre, default origin
//! size = [20.0, 20.0]       # optional [size] or [x, z] metres, default [20, 20]
//! segments = 64             # optional grid subdivisions per side, 8..=128
//! color = [10, 60, 74]      # optional deep-water color, sRGB, default dark teal
//! roughness = 0.08          # optional 0..=1, default 0.08 (sharp glint)
//! transmission = 1.0        # optional 0..=1, default 1.0 (refraction)
//! thickness = 0.6           # optional >= 0 metres, default 0.6
//! ior = 1.33                # optional > 0, default 1.33 (water)
//! attenuation_color = [10, 60, 74]  # optional sRGB, default = color
//! attenuation_distance = 2.0 # optional > 0 metres, default 2.0
//! wave_amplitude = 0.12     # optional >= 0 metres, default 0.12
//! wave_length = 2.5         # optional > 0 metres, default 2.5
//! wave_speed = 1.2          # optional >= 0 m/s, default 1.2
//! wave_direction = [1.0, 0.3] # optional [x, z], default [1.0, 0.3]
//!
//! # Procedural asset kit (item 2): ONE [[entity]] builds an assembly
//! # from the 4 primitives only (no external files, no glTF).
//! [[entity]]
//! name = "tree"
//! kind = "tree"            # terrain | tree | house | character
//! position = [0.0, 0.0, 0.0]
//! color = [60, 140, 70]    # optional: foliage / walls / shirt color
//!                          # (per-kind default when omitted)
//! size = [1.0]             # optional overall scale, default [1.0];
//!                          # terrain takes [width] or [width, depth]
//! count = 25               # optional, default 1: instancing
//! placement = "scatter"    # grid | line | scatter (default "grid")
//! seed = 7                 # scatter seed; same seed -> same scene
//! spacing = 2.5            # grid/line spacing (default 2.0)
//! area = [18.0, 18.0]      # scatter rectangle [x, z] (default [20, 20])
//! # WP-H1: OR the [[light]] row layouts (one function, two consumers;
//! # never mixed with spacing / area on one row):
//! # placement = "line" + step = [x, y, z]
//! # placement = "grid" + columns + grid_spacing = [x, z]
//! # placement = "ring" + ring_radius (+ ring_start_deg, ring_align)
//! # placement = "scatter" + scatter_size = [x, y, z] (seeded 3D box,
//! #   no forced yaw / scale); scale_variation (0..1) and
//! #   yaw_variation (0..=180 deg) are opt-in per-instance jitter
//!
//! # Particles (loop 10): ONE [[entity]] kind = "particles" is an
//! # emitter — a CPU particle system (Bevy 0.20 has no built-in GPU
//! # particles, and bevy_hanabi is a NO-GO: not in the local registry
//! # cache, and compute-shader atomics make run-to-run ordering a
//! # driver property, not a guarantee — see `particles.rs`). Each
//! # particle's transform is a pure function of the frame index
//! # (steady-state from frame 0 — the swarm is already falling /
//! # rising when the render starts, no warm-up frames), so repeat
//! # renders are bit-identical. One draw call per particle, so the
//! # per-emitter cap is a lavapipe perf rail.
//! [[entity]]
//! name = "rain"
//! kind = "particles"       # particles | heightmap (plus the 4 kits)
//! position = [0.0, 0.0, 0.0] # emitter origin (the column base for
//!                          # rain/snow, the source for smoke/fire/dust)
//! color = [180, 200, 230]  # optional: per-effect default when omitted
//! size = [0.08]            # optional [base particle size in metres],
//!                          # default [0.08]
//! scale = [1.0, 1.0, 1.0]  # optional, default [1,1,1]: MUST be uniform
//!                          # (hard error otherwise) — it multiplies the
//!                          # particle size only (area/height stay
//!                          # world-space)
//! count = 1                # optional, default 1: emitter instances
//!                          # (placed by the usual grid/line/scatter rules)
//! area = [10.0, 10.0]      # scatter rectangle [x, z] for particle
//!                          # homes around each emitter (default [20, 20])
//! seed = 7                 # particle seed; same seed -> same swarm
//! [entity.particles]
//! effect = "rain"          # rain | snow | smoke | fire | dust |
//!                          # speedlines, default "rain"
//! particles = 80           # optional particles per emitter, 1..=200,
//!                          # default 80 (total = count x this)
//! height = 6.0             # optional column height in metres, default
//!                          # 6.0; finite and > 0
//! speed = 1.0              # optional speed multiplier 0..=10, default
//!                          # 1.0; 0 freezes the vertical motion
//! stretch = 12.0           # optional streak length = thickness *
//!                          # stretch, finite and > 0; per-effect
//!                          # default (rain 5.0, speedlines 12.0);
//!                          # hard error on snow/smoke/fire/dust
//! # Particle entities are named `{name}#p{global_index}` (global
//! # across emitters) and carry a `Particle` component; they are
//! # un-outlined by construction (`outline = true` on a particles
//! # entity is a hard error — a shell on every particle would double
//! # the draw calls and read as black blobs). Tracks targeting a
//! # particle entity are hard errors (the system owns those
//! # transforms); emitters are static in this round. No per-particle
//! # colour/opacity animation — size is the only life-phase channel
//! # (one shared material per emitter; the engine has no particle
//! # transparency model).
//! #
//! # Simulated emitters: `kind = "particles"` + an `[entity.emitter]`
//! # table (instead of `[entity.particles]`) is the generic stepped
//! # model in `particle_sim.rs` — rate/bursts, emitter shape, velocity
//! # cone, gravity/drag, lifetime, size/colour/alpha curves, blend,
//! # billboard or ribbon render, ground/collider collision, and
//! # sub-emitters. Full grammar: docs/mechanisms.md ("Simulated
//! # particle emitters"); `particle_sim::EmitterDto` is the schema.
//!
//! # Heightmap terrain (loop 10): ONE [[entity]] kind = "heightmap"
//! # is a single displaced grid mesh (not a kit assembly). Heights
//! # come from the material system's value-noise fBm (see
//! # `terrain.rs`): the field tiles, so opposite edges meet exactly.
//! # `count` must be 1 (hard error); entities do NOT snap to the
//! # terrain height in this round — a house or tree placed on a
//! # heightmap sits at its authored y. Place things on the terrain
//! # with the `height_at` formula (see `terrain.rs` / §12).
//! [[entity]]
//! name = "hills"
//! kind = "heightmap"
//! position = [0.0, 0.0, 0.0]
//! color = [90, 160, 80]    # optional, default grass green [90,160,80]
//! size = [20.0, 20.0]      # optional [width] or [width, depth],
//!                          # default [20, 20]
//! seed = 7                 # noise seed; same seed -> same terrain
//! [entity.heightmap]
//! amplitude = 1.0          # optional height in metres (heights span
//!                          # [-amplitude, +amplitude]), default 1.0;
//!                          # finite and >= 0 (0 = flat)
//! resolution = 48          # optional grid segments per side, 8..=128,
//!                          # default 48
//! noise_scale = 4          # optional integer cells across the terrain,
//!                          # 1..=32, default 4
//! noise_octaves = 3        # optional integer fBm octaves, 1..=8
//! # A heightmap takes `[entity.material]` like any shape (albedo
//! # noise tiles the terrain; a normal map gets tangents). It casts
//! # shadows (hills shadow valleys) and carries a TimelineTarget, so
//! # tracks can move it. `outline = true` is a hard error (open mesh).
//! ```
//!
//! Kit instances are expanded at parse time: a shape entity with
//! `count = N` becomes `name#0 … name#(N-1)` (count 1 keeps the plain
//! name); a kit entity becomes `name#<i>_<part>` parts (e.g.
//! `tree#3_trunk`, `tree#3_foliage`). Tracks target the expanded names.
//! Scatter uses an integer-only SplitMix RNG, so it is deterministic
//! across runs and platforms; grid/line place instances exactly.
//!
//! Integers are accepted wherever a float is expected (`intensity = 600`
//! parses exactly like `600.0`); a non-number there is a hard error whose
//! message shows the offending line, naming the field.
//!
//! [[track]]
//! name = "cube_translation"   # optional; defaults to "<target>_<kind>"
//! kind = "translation"        # translation | rotation_euler | scalar |
//!                             # camera_position | camera_look_at | param
//!                             # (param: target is an address such as
//!                             # "light.warm.color" — see `params.rs`)
//! interpolation = "linear"    # linear | catmull_rom ([x,y,z] tracks only)
//! target = "cube"             # entity name; "camera" for camera tracks;
//!                             # "key_light" (light intensity) or "camera"
//!                             # (fov, in RADIANS — the default is 45
//!                             # degrees = 0.78539816 rad) for scalar
//! [[track.keyframes]]
//! frame = 0
//! value = [0.0, 0.5, 0.0]     # [x,y,z] for Vec3 kinds, a number for scalar
//! easing = "smoothstep"       # linear | smoothstep | step | a Bevy
//!                             # EaseFunction name (cubic_in_out, ...) |
//!                             # { cubic_bezier = [..] } | { steps = N } |
//!                             # { elastic = w }; default linear;
//!                             # per-segment, on the starting keyframe (M2)
//!
//! [[cut]]
//! frame = 24
//! camera = "cam_b"            # name of a camera_position track
//! ```
//!
//! Without a `[[camera]]` table (the legacy form, unchanged), cameras are
//! just named tracks. A
//! `camera_position` track `"cam_a"` pairs with a `camera_look_at` track
//! `"cam_a_target"` by name, and a cut names the position track. A lone
//! `camera_look_at` track (the only one in the timeline) aims the active
//! camera without the pairing name; a look-at that pairs with no camera
//! track and is not the lone one is a load-time hard error, as is a
//! `camera_position` track no `[[cut]]` ever selects, a second `scalar`
//! track on the same target, a `key_light` scalar track in a scene with
//! no light, and a camera-fov value outside (0, pi) radians (loop 8:
//! every such track used to validate silently and change zero pixels).
//! The light has no name; it is implicitly targetable as `"key_light"`
//! (the same naming `scene::setup_timeline_scene` uses for its light
//! marker).
//!
//! `[[camera]]` (WP7, `camera.rs` / `crate::scene_camera`) declares
//! projection (`perspective` | `orthographic` + `ortho_height`),
//! `near` / `far`, `roll` (degrees, after the look-at), and either
//! `fov` (radians) or the lens form `focal_length` + `sensor_height`
//! (mm, default 24; fov = 2 atan(h / 2f)). One unnamed `[[camera]]`
//! keeps the legacy track / cut conventions above. Named cameras
//! (`name = "..."` on every entry) are selected by `[[cut]] camera =
//! "<name>"`; their tracks target `"camera.<name>"` and their param
//! addresses are `camera.<name>.<prop>`. Mixing the forms, unknown
//! names and perspective-only features under orthographic are hard
//! errors. Any number or [x, y, z] track may carry a seeded noise layer
//! (`noise_amplitude` / `noise_frequency` / `noise_seed` /
//! `noise_octaves`, see `tracks.rs`), a pure function of (seed, frame,
//! component).
//!
//! Grading, exposure, lens distortion (WP-B1): a top-level
//! `[color-grading]` table (Bevy `ColorGrading`: global keys plus
//! `[color-grading.shadows]` / `.midtones` / `.highlights`; implies
//! `Hdr`), `[[camera]] ev100` or the physical form `aperture_f_stops`
//! / `shutter_speed_s` / `sensitivity_iso` (Bevy `Exposure`,
//! `PhysicalCameraParameters`; one form per camera), and `[post]
//! lens_distortion_*` (Bevy `LensDistortion`; the intensity is the
//! switch). Absent keys insert nothing. See `post.rs`
//! (`resolve_color_grading`, `resolve_lens_distortion`) and
//! `camera.rs`.
//!
//! # Skeletal animation / IK (loop 12): the `[[animation]]` and
//! # `[[ik]]` tables. A model entity's clips are played from TOML,
//! # not from the legacy single `animation = "..."` key (a model with
//! # both is a hard error). Each `[[animation]]` entry names a clip on
//! # a model entity and declares `mode` (loop | once | pingpong),
//! # `speed` (> 0), `weight` ([0, 1]) and `start_frame`. Clip time is
//! # a pure function of FrameTick (`(tick - start) / 24 * speed`,
//! # then wrap / clamp / triangle-wave by mode). Several entries on
//! # one target blend simultaneously: Bevy mixes them normalized by the
//! # weight sum (see docs/mechanisms.md §19; WP-E adds fades, masks,
//! # clip / morph / bone tracks and node attachments, §19.1-19.3). `[[ik]]` chains solve
//! # two-bone (closed-form, `libm` trig, pole direction) or FABRIK
//! # (fixed iteration cap + epsilon) over named shape entities, toward
//! # a fixed `target` or a `target_entity` (which may be
//! # timeline-driven). Bone lengths come from authored joint positions.
//! # Full grammar + hard-error rules: docs/mechanisms.md §19 and
//! # `resolve_animations` / `resolve_ik` below.
//!
//! Errors are HARD errors: [`load_scene_file`] returns `Err(String)` for a
//! missing file, bad TOML, or any unknown/invalid value, and the CLI prints
//! the message and exits non-zero. Every validation message names the bad
//! value and lists the valid options. Nothing is silently ignored.
//!
//! Physics (loop 12, Avian 0.8.0 — see `src/physics.rs` and
//! `docs/mechanisms.md` §18): rigid-body dynamics + collision, one fixed
//! 1/60 s step per rendered frame, in the headless render path only.
//! A `[physics]` table declares the solver parameters; a shape entity
//! gets a collider + rigid body with the two subtables. Colliders and
//! rigid bodies always come as a pair (one without the other is a hard
//! error), and a `[physics]` table with no physics entity is a hard
//! error — a solver simulating nothing would be a silent no-op.
//! Physics is shape entities only in this round (kit/model have no
//! physics surface yet), and timeline tracks targeting a physics
//! entity are hard errors (the solver owns those transforms).
//!
//! ```toml
//! [physics]
//! gravity = [0.0, -9.81, 0.0]   # optional, default [0,-9.81,0]
//! substeps = 6                  # optional, default 6: XPBD constraint
//!                               # passes per step — this IS the solver
//!                               # iteration count, 1..=64 (hard error)
//! restitution_iterations = 1    # optional, default 1, 1..=8
//! sleep_threshold_linear = 0.15 # optional, default 0.15 m/s
//! sleep_threshold_angular = 0.15 # optional, default 0.15 rad/s
//! time_to_sleep = 0.5           # optional, default 0.5 s below both
//!                               # thresholds before a body sleeps
//! sleeping = true               # optional master switch; false disables
//!                               # sleeping for every body
//!
//! [[entity]]
//! name = "ball"
//! kind = "shape"
//! shape = "sphere"
//! size = [1.0]                  # radius 1 m (sphere size is a
//!                               # radius everywhere in the engine:
//!                               # the mesh is Sphere::new(size[0])
//!                               # and the collider is
//!                               # Collider::sphere(size[0]))
//! position = [0.0, 3.0, 0.0]
//! [entity.collider]
//! shape = "ball"                # cuboid | ball | capsule | cylinder;
//!                               # defaults to the entity shape's natural
//!                               # collider (cube -> cuboid, sphere ->
//!                               # ball); disc/plane MUST declare one
//! size = [1.0]                  # optional when the collider shape is
//!                               # the entity shape's natural one (then
//!                               # the entity size); otherwise required.
//!                               # Full extents: cuboid [x,y,z], ball
//!                               # [radius], capsule [radius, length],
//!                               # cylinder [radius, height]
//! sensor = false                # optional: a sensor reports overlaps
//!                               # as trigger events but never pushes
//! friction = 0.5                # optional, >= 0 (default 0.5)
//! restitution = 0.0             # optional, 0..=1 (default 0.0)
//! [entity.rigid-body]
//! kind = "dynamic"              # dynamic | static | kinematic (default
//!                               # dynamic)
//! mass = 2.0                    # optional; mutually exclusive with
//!                               # density (default: density 1.0)
//! gravity_scale = 1.0           # optional, default 1.0
//! velocity = [0.0, -3.0, 0.0]   # optional initial linear velocity
//! angular_velocity = [0.0, 0.0, 0.0] # optional, default [0,0,0]
//! linear_damping = 0.0          # optional, >= 0
//! angular_damping = 0.0         # optional, >= 0
//! sleeping = true               # optional per-body switch (ANDed with
//!                               # the scene master switch)
//! sleep_threshold_linear = 0.15 # optional per-body, default scene value
//! sleep_threshold_angular = 0.15 # optional per-body, default scene value
//! ```
//!
//! Determinism rules (the hard part): the solver amplifies ±1 LSB
//! differences across ticks, so long-horizon PIXEL PINS ARE FORBIDDEN
//! for physics scenes — pins are 6 frames (max 12 ticks) only. The
//! primary gate is the STATE TRACE (`director render --trace <file>`):
//! one line per body per tick (`tick N name pos=… rot=… vel=… ang=…
//! sleep=0|1`, 6 decimal places) plus canonical collision start/end
//! event lines; hash the file. `--frame-range` is a hard error for
//! physics scenes (state at tick S depends on steps 0..S, which a
//! shard never runs); `--stride` is allowed (the step dt scales with
//! the stride, sim-time stays FrameTick/60). Character controller is
//! RESERVED (registry `physics.character-controller`, verify skip) —
//! it is gameplay logic for a later loop, not a physics mechanism.

use crate::animation::{AnimMode, AnimSpec, IkChains, IkKind, IkSpec};
use crate::gltf_spike::{
    GltfLoadGate, GltfModelEntity, GltfModelRef, PendingGltf,
};
// `asset_root` / `inspect_gltf_file` are used only by the native arms
// of `validate_gltf_model` (and the native audio-clip check, which
// calls `asset_root` fully qualified); on wasm both arms are compiled
// out, so the imports are gated to native to stay warning-free.
#[cfg(not(target_arch = "wasm32"))]
use crate::gltf_spike::{asset_root, inspect_gltf_file};
use crate::headless::{
    camera_render_target, tonemapping_from_name, tonemapping_needs_hdr, RenderJob,
};
use crate::material::{
    decal_image, textures_for, DecalKind, DecalTextureKey, EntityMaterial, TextureKey,
};
use crate::particles::{Particle, ParticleEffect, ParticleEmitter, Particles};
use crate::post::{
    DirectorAutoExposure, DirectorFilmGrain, DirectorHalftone,
    DEFAULT_AUTO_EXPOSURE_SPEED, DEFAULT_AUTO_EXPOSURE_TARGET, DEFAULT_FILM_GRAIN_SEED,
};
use crate::sky::SkySettings;
use crate::style::{style_by_name, ActiveStyle, StyleParams, ToonMaterial};
use crate::water::{build_water_mesh, wave_components, WaterSettings, WaterState};
use crate::terrain::HeightmapTerrain;
use crate::timeline::{
    Cut, Easing, Interpolation, Keyframe, Timeline, TimelineCamera, TimelineLight, TimelinePlayer,
    TimelineTarget, Track, TrackKind, TrackValue,
};
use bevy::anti_alias::fxaa::{Fxaa, Sensitivity};
use bevy::anti_alias::smaa::{Smaa, SmaaPreset};
use bevy::anti_alias::contrast_adaptive_sharpening::ContrastAdaptiveSharpening;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::camera::Hdr;
use bevy::core_pipeline::prepass::DepthPrepass;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::gltf::GltfAssetLabel;
use bevy::light::NotShadowCaster;
use bevy::light::{
    AmbientLight, CascadeShadowConfigBuilder, DirectionalLight, DirectionalLightShadowMap,
    FogVolume, LightProbe, ParallaxCorrection, VolumetricFog, VolumetricLight,
};
use bevy::pbr::decal::{ForwardDecal, ForwardDecalMaterial, ForwardDecalMaterialExt};
use bevy::pbr::{
    DistanceFog, ExtendedMaterial, FogFalloff, ScreenSpaceAmbientOcclusion,
    ScreenSpaceAmbientOcclusionQualityLevel, ScreenSpaceReflections,
};
use bevy::post_process::bloom::{Bloom, BloomCompositeMode, BloomPrefilter};
use bevy::post_process::dof::{DepthOfField, DepthOfFieldMode};
use bevy::post_process::effect_stack::{ChromaticAberration, LensDistortion, Vignette};
use bevy::post_process::motion_blur::MotionBlur;
use bevy::prelude::*;
use bevy::render::occlusion_culling::OcclusionCulling;
use bevy::render::view::{ColorGrading, ColorGradingSection, Msaa};
use bevy::world_serialization::WorldAsset;
// Loop 10 decals: `AlphaMode` lives in `bevy_material` and is NOT
// re-exported by `bevy` or `bevy_pbr` (bevy_pbr imports it privately),
// so it needs the direct dependency (see Cargo.toml).
use bevy_material::AlphaMode;
use serde::de::{self, Visitor};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::path::{Path, PathBuf};
use std::collections::BTreeMap;

mod anim;
mod audio;
mod behaviour;
mod camera;
mod convert;
mod entity;
pub(crate) mod entity_light;
mod environment;
mod gameplay;
mod geometry;
mod gltf_model;
mod hierarchy;
mod include;
mod input;
mod kit;
mod light;
mod lights_sky;
mod reflector;
mod material;
mod output;
mod params;
mod physics;
mod post;
mod scene;
mod spring;
#[cfg(not(target_arch = "wasm32"))]
mod probes;
mod schema;
mod setup;
mod style;
mod tracks;
mod transparency;
mod strict_de;
mod water;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transparency_tests;
#[cfg(test)]
mod placement_tests;
#[cfg(test)]
mod entity_light_tests;
#[cfg(test)]
mod particle_light_tests;
#[cfg(test)]
mod grading_tests;
#[cfg(test)]
mod material_tests;
#[cfg(test)]
mod reflector_tests;
#[cfg(test)]
mod probe_tests;
#[cfg(test)]
mod rig_tests;
#[cfg(test)]
mod wpg_tests;
#[cfg(test)]
mod spring_tests;

use anim::*;
use audio::*;
pub use behaviour::*;
use camera::*;
use convert::*;
pub use entity::*;
pub use entity_light::describe as entity_light_describe;
pub use entity_light::{
    AttachedLight, EntityLightKind, MAX_ENTITY_LIGHTS, MAX_SHADOWED_SPOT_LIGHTS,
};
pub use environment::*;
use gameplay::*;
pub use geometry::EntityGeometry;
use geometry::*;
use hierarchy::*;
use gltf_model::*;
use include::*;
pub use input::*;
use kit::*;
pub use light::*;
pub use lights_sky::*;
pub use transparency::*;
use reflector::*;
use spring::*;
use material::*;
pub use output::*;
#[cfg(not(target_arch = "wasm32"))]
pub use params::animatable_json;
pub use params::{apply_param_tracks, ParamBinding, ParamProp, ParamTracks};
pub use physics::*;
pub use post::*;
pub use probes::*;
pub use scene::*;
#[cfg(not(target_arch = "wasm32"))]
pub use schema::{
    animatable_schema_json, declared_or_gamepad_axis, gamepad_axis_names, scene_schema_json,
    schema_enum,
};
pub use setup::*;
use style::*;
use tracks::*;
use water::*;

// ---------------------------------------------------------------------------
// Loading + validation
// ---------------------------------------------------------------------------

/// Read a scene file from disk and convert it to a [`ParsedScene`].
/// `Err` is a human-readable message naming the bad value and the valid
/// options; the CLI prints it and exits non-zero.
/// Loop 12 (§9): `[[include]]` paths resolve relative to THIS file's
/// directory, and the root file itself joins the include stack, so an
/// include cycle that leads back to the root is a parse-time error.
pub fn load_scene_file(path: &Path) -> Result<ParsedScene, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: cannot read scene file: {e}", path.display()))?;
    let base = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let root_canonical = std::fs::canonicalize(path).ok();
    parse_scene_text_with_base(
        &text,
        &path.display().to_string(),
        Some(&base),
        root_canonical,
    )
}

/// Parse a scene from TOML text (M5: inline `scene_toml` for the MCP
/// server). Same DTOs and validation as [`load_scene_file`]; `source` is
/// only used in error messages (e.g. `"inline scene"`). Loop 12 (§9):
/// includes in an inline scene resolve relative to the process CWD
/// (there is no including file to anchor them to).
pub fn parse_scene_text(text: &str, source: &str) -> Result<ParsedScene, String> {
    parse_scene_text_with_base(text, source, None, None)
}

/// Parse + resolve includes + expand templates + convert. `base_dir` is
/// where relative `[[include]]` paths anchor (`None` = CWD);
/// `root_canonical` is the root file's canonical path when known (it
/// joins the include stack for cycle detection).
fn parse_scene_text_with_base(
    text: &str,
    source: &str,
    base_dir: Option<&Path>,
    root_canonical: Option<PathBuf>,
) -> Result<ParsedScene, String> {
    let dto: SceneFileDto = strict_de::from_str(text)
        .map_err(|e| format!("{source}: invalid TOML: {e}{}", unknown_key_table(text, &e)))?;
    let (mut dto, includes) = resolve_includes(dto, source, base_dir, root_canonical)?;
    expand_templates(&mut dto, source)?;
    convert(dto, source, includes, base_dir)
}

/// For an unknown-key error (`deny_unknown_fields`), the line appended
/// to the message naming the table that holds the key: `(in [post])`,
/// `(in [[entity]])`, `(in [[track.keyframes]])`, `(in the top-level
/// table)`. toml's own text shows the key's line and the valid keys,
/// but not the table when the header is lines away. Empty for any
/// other error, or when the error has no position. The table is read
/// back from the text before the error's offset (the last header,
/// plus a dotted key or the key of an inline table on the error line).
pub(super) fn unknown_key_table(text: &str, err: &toml::de::Error) -> String {
    let Some(key) = err
        .message()
        .strip_prefix("unknown field `")
        .and_then(|m| m.split('`').next())
    else {
        return String::new();
    };
    let Some(at) = err.span().map(|s| s.start).filter(|&s| s <= text.len()) else {
        return String::new();
    };
    // `a . "b"` -> ["a", "b"]; None if `s` is not a plain key path.
    fn key_path(s: &str) -> Option<Vec<String>> {
        let ok = |c: char| c.is_ascii_alphanumeric() || "_-.\"' ".contains(c);
        if s.trim().is_empty() || !s.chars().all(ok) {
            return None;
        }
        Some(s.split('.').map(|p| p.trim().trim_matches(['"', '\'']).to_string()).collect())
    }
    // A `[a.b]` / `[[a.b]]` header line: (path, is_array).
    fn header(line: &str) -> Option<(Vec<String>, bool)> {
        let l = line.trim();
        let array = l.starts_with("[[");
        let (open, close) = if array { ("[[", "]]") } else { ("[", "]") };
        let rest = l.strip_prefix(open)?;
        let end = rest.find(close)?;
        let tail = rest[end + close.len()..].trim();
        if !(tail.is_empty() || tail.starts_with('#')) {
            return None;
        }
        Some((key_path(&rest[..end])?, array))
    }
    let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let mut table: Vec<String> = Vec::new();
    let mut arrays: Vec<Vec<String>> = Vec::new();
    let mut before: Vec<&str> = Vec::new();
    for line in text[..line_start].lines() {
        if let Some((path, array)) = header(line) {
            if array {
                arrays.push(path.clone());
            }
            table = path;
            before.clear();
        } else {
            before.push(line);
        }
    }
    let line = &text[line_start..line_end];
    let mut inline_array = false;
    let parent: Vec<String> = if let Some((path, _)) = header(line) {
        // The unknown key is a header segment (`[motionblur]`,
        // `[entity.particle]`): its parent is the segments before it.
        let i = path.iter().rposition(|p| p == key).unwrap_or(path.len().saturating_sub(1));
        path[..i].to_vec()
    } else {
        // `k = v` with the error on `k` (a dotted `a.k` adds `a`), or
        // inside the inline table / array value of the nearest `k =`.
        let assign = |l: &str| l.split_once('=').and_then(|(k, v)| Some((key_path(k)?, v.trim_start().to_string())));
        let col = at - line_start;
        match assign(line) {
            Some((path, _)) if line.find('=').is_some_and(|eq| col < eq) => {
                let i = path.iter().rposition(|p| p == key).unwrap_or(path.len() - 1);
                let mut t = table.clone();
                t.extend_from_slice(&path[..i]);
                t
            }
            _ => {
                let found = std::iter::once(line)
                    .chain(before.iter().rev().copied())
                    .find_map(|l| assign(l).filter(|(_, v)| v.starts_with(['[', '{'])));
                let mut t = table.clone();
                if let Some((path, value)) = found {
                    inline_array = value.starts_with('[');
                    t.extend(path);
                }
                t
            }
        }
    };
    if parent.is_empty() {
        return "(in the top-level table)\n".to_string();
    }
    let name = parent.join(".");
    if inline_array || arrays.contains(&parent) {
        format!("(in [[{name}]])\n")
    } else {
        format!("(in [{name}])\n")
    }
}
