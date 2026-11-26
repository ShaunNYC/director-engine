use super::*;

/// True when `name` is a particle-mesh entity (`{emitter}#p{n}`)
/// of one of the scene's simulated or preset emitters.
fn is_particle_mesh_name(name: &str, emitter_names: &[String]) -> bool {
    emitter_names.iter().any(|n| {
        name.strip_prefix(&format!("{n}#p")).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// Loop 14: (canonical path, SHA-256) for every image
/// file the resolved scene references, sorted by path. Walks the
/// resolved structs, not the TOML: entity materials (kit parts
/// included — they are `entities` entries), heightmap materials, and
/// light cookies. Dedups by canonical path before hashing (one read
/// per distinct file). Hard-errors (naming the path) if a file that
/// decoded moments earlier can no longer be canonicalized or read —
/// see §2.3. `source` is the scene label for error messages.
fn collect_image_hashes(
    entities: &[SceneEntity],
    heightmaps: &[HeightmapTerrain],
    lights: &[SceneLight],
    sim_emitters: &[crate::particle_sim::SimEmitter],
    skybox: Option<&Path>,
    probes: &[SceneProbe],
    source: &str,
) -> Result<Vec<(String, String)>, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let insert = |resolved: &Path, acc: &mut BTreeMap<String, String>| -> Result<(), String> {
        let canonical = std::fs::canonicalize(resolved).map_err(|e| {
            format!("{source}: image {}: cannot canonicalize: {e}", resolved.display())
        })?;
        let key = canonical.to_string_lossy().into_owned();
        // Dedup BEFORE hashing: a second reference to the same canonical
        // path is skipped entirely — no re-read, no re-hash. The first
        // read wins (see the race rule below).
        if acc.contains_key(&key) {
            return Ok(());
        }
        let hash = crate::manifest::hash_file(&canonical).map_err(|e| {
            format!("{source}: image {}: {e}", canonical.display())
        })?;
        acc.insert(key, hash);
        Ok(())
    };
    // Walk order is fixed (entities, then heightmaps, then lights;
    // within a material, `MaterialMaps.maps` order, which is
    // slot-sorted) so the only order-dependent behaviour — the
    // first-read-wins race rule above — is deterministic absent
    // mid-parse mutation. Final order is BTreeMap (sorted by key).
    for entity in entities {
        if let Some(maps) = &entity.material.maps {
            for spec in &maps.maps {
                if let crate::texture::MapSource::File { resolved, .. } = &spec.source {
                    insert(resolved, &mut out)?;
                }
            }
        }
    }
    for terrain in heightmaps {
        if let Some(maps) = &terrain.material.maps {
            for spec in &maps.maps {
                if let crate::texture::MapSource::File { resolved, .. } = &spec.source {
                    insert(resolved, &mut out)?;
                }
            }
        }
    }
    for light in lights {
        if let Some(cookie) = &light.cookie {
            if let Some(path) = &cookie.image_path {
                insert(path, &mut out)?;
            }
        }
    }
    // WP8: simulated-emitter textures (after every older source, so
    // the walk order of existing scenes is unchanged).
    for em in sim_emitters {
        if let Some(t) = &em.texture {
            insert(&t.resolved, &mut out)?;
        }
    }
    // WP-B3: the `[skybox]` image (last, so older walks are unchanged).
    if let Some(p) = skybox {
        insert(p, &mut out)?;
    }
    // WP-C1: `[[probe]]` files (after the skybox).
    for p in probes {
        if let Some(f) = &p.file {
            insert(f, &mut out)?;
        }
    }
    Ok(out.into_iter().collect())
}

pub(super) fn convert(
    dto: SceneFileDto,
    source: &str,
    includes: Vec<(String, String)>,
    base_dir: Option<&Path>,
) -> Result<ParsedScene, String> {
    // Style: resolved via the M3 registry (same names as --style).
    if style_by_name(&dto.style).is_none() {
        return Err(format!(
            "{source}: unknown style {:?}; available styles: {}",
            dto.style,
            crate::style::available_styles().join(", ")
        ));
    }
    if dto.duration_frames == 0 {
        return Err(format!(
            "{source}: duration_frames must be >= 1, got 0"
        ));
    }
    if dto.width == 0 || dto.height == 0 {
        return Err(format!(
            "{source}: width and height must be >= 1, got {}x{}",
            dto.width, dto.height
        ));
    }

    // Outline mechanism (loop 7): resolve the scene-level `[outline]`
    // table to the `OutlineConfig` the spawn code reads. Absent = the
    // defaults (1.06 / black / enabled). The table only applies to
    // style `"toon"` — the other packs ignore outlines by design, so a
    // table on a non-toon scene would be silently meaningless, and the
    // codebase idiom is to hard-error instead of silently ignoring.
    // `width` must be finite and > 1.0: the shell is an EXPANDED hull,
    // so 1.0 or less is invisible (equal size, z-fighting) or inside
    // the mesh. No upper bound is set on purpose (see `OutlineDto`).
    let outline = match &dto.outline {
        None => crate::style::OutlineConfig::default(),
        Some(o) => {
            if dto.style != "toon" {
                return Err(format!(
                    "{source}: [outline] only applies to style \"toon\"; this scene uses style {:?} — remove the [outline] table or switch the scene to toon (flat/wire have their own edge treatments and ignore outlines by design)",
                    dto.style
                ));
            }
            let width = o
                .width
                .map(|w| w.0)
                .unwrap_or(crate::style::DEFAULT_OUTLINE_SCALE);
            if !width.is_finite() || width <= 1.0 {
                return Err(format!(
                    "{source}: [outline] width must be finite and > 1.0 (the shell is an expanded hull; 1.0 or less is invisible or inside the mesh), got {width}"
                ));
            }
            crate::style::OutlineConfig {
                scale: width,
                color: o.color.unwrap_or(crate::style::DEFAULT_OUTLINE_COLOR),
                enabled: o.enabled.unwrap_or(true),
            }
        }
    };

    // Environment preset: resolved here so the error names the bad preset
    // (and so the sun override below can apply to the lights). Per-scene
    // `[environment]` overrides (`fog_directional_light_color`,
    // `fog_density`) apply on top of the resolved preset.
    let environment = match &dto.environment {
        None => None,
        Some(env_dto) => match environment_preset(&env_dto.preset) {
            Some(mut env) => {
                if let Some(c) = env_dto.fog_directional_light_color {
                    env.fog_directional_light_color = Some(c);
                }
                // Fog density override (loop 8): the preset's density
                // is only a default. Must be finite and >= 0 — a
                // negative density is meaningless in Bevy's exponential
                // falloff, and NaN/inf is not a usable number. No upper
                // bound: a heavier fog than any preset is a legitimate
                // aesthetic choice. 0.0 is the off switch (the fog
                // component is only inserted when density > 0).
                if let Some(d) = env_dto.fog_density.map(|f| f.0) {
                    env.fog_density = fog_density_check(source, d)?;
                }
                Some(env)
            }
            None => {
                return Err(format!(
                    "{source}: unknown environment preset {:?}; valid presets: {VALID_PRESETS}",
                    env_dto.preset
                ));
            }
        },
    };

    // Post-processing (loop 7): `[post]` tonemapping + bloom. Defaults
    // reproduce the pre-loop-7 pipeline exactly (Linear, no bloom).
    let mut post = match &dto.post {
        None => PostSettings::default(),
        Some(post_dto) => resolve_post(post_dto, source)?,
    };
    // WP-B1 `[color-grading]`: Bevy's `ColorGrading` is applied inside
    // the tonemapping pass (`tonemapping.wesl`: `tone_mapping(color,
    // view.color_grading)`), which `Tonemapping::None` skips entirely
    // (`tonemapping/node.rs` returns early) — Bevy only logs a warning
    // there, the engine refuses the combination. Every other
    // tonemapper applies the whole grading (none is excluded in the
    // shader). The grading implies `Hdr` at spawn (see setup), so the
    // fullscreen tonemapping node runs for every style.
    (post.color_grading, post.channel_grade) = resolve_color_grading(dto.color_grading, source)?;
    if post.color_grading.is_some() && post.tonemapping == Tonemapping::None {
        return Err(format!(
            "{source}: [color-grading] needs a tonemapper: Bevy applies colour grading inside the tonemapping pass, and [post] tonemapping = \"none\" skips that pass (the grading would silently do nothing) — use tonemapping = \"linear\" (the default) or another tonemapper, or remove [color-grading]"
        ));
    }
    // Global illumination (loop 9): the optional `[gi]` table. Two
    // hard requirements, both naming the rule (the codebase idiom is
    // to hard-error instead of silently ignoring — cf. `[outline]`
    // on non-toon): GI is PBR-only (the toon/flat custom shaders
    // never sample environment maps), and it needs an `[environment]`
    // preset (the preset's sky colour is what the cubemap is built
    // from). `mode` is the only knob that selects a technique and
    // only `"sky"` exists; `intensity` must be finite and >= 0 (no
    // upper bound — a brighter-than-sky bounce is a legitimate
    // aesthetic choice, same policy as `[outline] width`).
    let gi = match &dto.gi {
        None => None,
        Some(g) => {
            if dto.style != "pbr" {
                return Err(format!(
                    "{source}: [gi] only applies to style \"pbr\"; this scene uses style {:?} — the toon/flat shaders never sample environment maps, so GI would be silently meaningless there. Remove the [gi] table or switch the scene to pbr",
                    dto.style
                ));
            }
            if environment.is_none() {
                return Err(format!(
                    "{source}: [gi] needs an [environment] preset — the sky cubemap is built from the preset's sky colour. Add an [environment] table or remove [gi]"
                ));
            }
            let mode = g.mode.clone().unwrap_or_else(|| "sky".to_string());
            if mode != "sky" {
                return Err(format!(
                    "{source}: [gi] mode must be \"sky\" (the only GI mode in loop 9 — a view environment map from the preset sky); got {mode:?}"
                ));
            }
            let intensity = g.intensity.map(|f| f.0).unwrap_or(1.0);
            if !intensity.is_finite() || intensity < 0.0 {
                return Err(format!(
                    "{source}: [gi] intensity must be finite and >= 0, got {intensity}"
                ));
            }
            Some(GiSettings { mode, intensity })
        }
    };
    // Procedural sky (loop 10): the optional `[sky]` table. Two hard
    // requirements, both naming the rule (the codebase idiom is to
    // hard-error instead of silently ignoring — cf. `[gi]` above):
    // it needs an `[environment]` preset (the preset's sky colour is
    // the horizon default and the sun position / fog come from the
    // preset), and it is not valid on style `"wire"` (the wire pack
    // renders everything as lines — a textured dome would be a
    // wireframe sphere). `zenith_color` defaults to the preset sky
    // darkened by `ZENITH_DARKEN` in LINEAR space (a gamma-space
    // darkening would double-apply the sRGB curve and land too
    // dark); `horizon_color` defaults to the preset sky itself.
    let sky = match &dto.sky {
        None => None,
        Some(s) => {
            if dto.style == "wire" {
                return Err(format!(
                    "{source}: [sky] does not apply to style \"wire\"; this scene uses style {:?} — the wire pack renders everything as lines, so a textured sky dome would be a wireframe sphere. Remove the [sky] table or switch the scene to pbr / toon / flat",
                    dto.style
                ));
            }
            let Some(env) = &environment else {
                return Err(format!(
                    "{source}: [sky] needs an [environment] preset — the preset's sky colour is the horizon default and its sun position is the sun glow. Add an [environment] table or remove [sky]"
                ));
            };
            let horizon = s.horizon_color.unwrap_or(env.sky);
            let zenith = s
                .zenith_color
                .unwrap_or_else(|| crate::sky::derive_zenith(env.sky));
            let sun_glow = s
                .sun_glow
                .map(|f| f.0)
                .unwrap_or(crate::sky::DEFAULT_SUN_GLOW);
            if !sun_glow.is_finite() || !(0.0..=1.0).contains(&sun_glow) {
                return Err(format!(
                    "{source}: [sky] sun_glow must be finite and in [0, 1], got {sun_glow}"
                ));
            }
            let clouds = s.clouds.map(|f| f.0).unwrap_or(crate::sky::DEFAULT_CLOUDS);
            if !clouds.is_finite() || !(0.0..=1.0).contains(&clouds) {
                return Err(format!(
                    "{source}: [sky] clouds must be finite and in [0, 1], got {clouds}"
                ));
            }
            let cloud_scale = s
                .cloud_scale
                .unwrap_or(crate::sky::DEFAULT_CLOUD_SCALE);
            if !(1..=crate::sky::MAX_CLOUD_SCALE).contains(&cloud_scale) {
                return Err(format!(
                    "{source}: [sky] cloud_scale must be an integer in 1..=32 (cells around the sky), got {cloud_scale}"
                ));
            }
            let cloud_octaves = s
                .cloud_octaves
                .unwrap_or(crate::sky::DEFAULT_CLOUD_OCTAVES);
            if !(1..=crate::sky::MAX_CLOUD_OCTAVES).contains(&cloud_octaves) {
                return Err(format!(
                    "{source}: [sky] cloud_octaves must be an integer in 1..=8, got {cloud_octaves}"
                ));
            }
            Some(SkySettings {
                zenith,
                horizon,
                sun_glow,
                clouds,
                cloud_seed: s.cloud_seed.unwrap_or(0),
                cloud_scale,
                cloud_octaves,
                cloud_color: s.cloud_color.unwrap_or(crate::sky::DEFAULT_CLOUD_COLOR),
            })
        }
    };
    // table (ranges + shadow<mid ordering); absent = all defaults.
    let (mut style_params, lights_knob) = resolve_style_params(dto.style_params, source)?;
    // Shader patch (loop 11): resolve + validate the optional
    // `[shader-patch]` table; absent = no patch (bit-identical to
    // before). All patch validation lives in `shader_patch` (unknown
    // hook, banned words, undeclared uniforms, bad WGSL are hard
    // errors naming the problem); this only converts the TOML uniform
    // values (integer or float) to f32 first.
    let shader_patch = resolve_shader_patch(dto.shader_patch, &dto.style, source)?;
    // Ambient occlusion (loop 9): resolve + validate the optional
    // `[ao]` table; absent = off (bit-identical to before).
    let ao = resolve_ao(dto.ao, &dto.style, source)?;
    // Depth of field / motion blur / anti-aliasing (loop 10):
    // resolve + validate the optional tables; absent = off
    // (bit-identical to before). The one cross-table rule lives
    // here, not in either resolver: `[ao]` requires `Msaa::Off`
    // (Bevy's SSAO extract drops any other MSAA), so an enabled
    // `[ao]` with `[aa] msaa` != 0 is a hard error naming the rule
    // instead of silently letting one table override the other.
    // `[aa] msaa = 0` + `[ao]` is consistent (both say Off) and
    // allowed; `[ao] enabled = false` lifts the restriction.
    // `[dof] sensor_height` written explicitly (checked against a
    // lens-form camera in `finish_cameras`).
    let dof_sensor_explicit = dto.dof.as_ref().is_some_and(|d| d.sensor_height.is_some());
    // `[dof] aperture_f_stops` written explicitly (checked against a
    // physical-exposure camera in `finish_cameras`, WP-B1).
    let dof_aperture_explicit = dto.dof.as_ref().is_some_and(|d| d.aperture_f_stops.is_some());
    let dof = resolve_dof(dto.dof, source)?;
    let motion_blur = resolve_motion_blur(dto.motion_blur, source)?;
    let aa = resolve_aa(dto.aa, source)?;
    if ao.enabled {
        if let Some(msaa) = aa.msaa {
            if msaa != Msaa::Off {
                return Err(format!(
                    "{source}: [ao] requires Msaa::Off (Bevy's SSAO extract drops any camera whose MSAA is not off) but [aa] msaa = {} — set [aa] msaa = 0 or remove the [ao] table",
                    msaa.samples()
                ));
            }
        }
    }
    // Forward decals (loop 10): resolve the `[[decal]]` tables. PBR
    // only (the decal material is a StandardMaterial extension; the
    // toon/flat/wire packs have no decal pass), following the `[gi]`
    // idiom — a table that can do nothing is a hard error, not an
    // ignore. Ranges are hard errors naming the decal, the knob, and
    // the rule, like every other table in this function.
    let decals = if dto.decal.is_empty() {
        Vec::new()
    } else {
        if dto.style != "pbr" {
            return Err(format!(
                "{source}: [[decal]] only applies to style \"pbr\"; this scene uses style {:?} — the decal material is a StandardMaterial extension and the other packs have no decal pass. Remove the [[decal]] tables or switch the scene to pbr",
                dto.style
            ));
        }
        let mut out: Vec<SceneDecal> = Vec::with_capacity(dto.decal.len());
        for d in &dto.decal {
            if out.iter().any(|x: &SceneDecal| x.name == d.name) {
                return Err(format!("{source}: duplicate decal name {:?}", d.name));
            }
            let kind = match d.kind.as_str() {
                "stain" => DecalKind::Stain,
                "poster" => DecalKind::Poster,
                other => {
                    return Err(format!(
                        "{source}: decal {:?}: unknown kind {other:?}; valid kinds: stain, poster",
                        d.name
                    ));
                }
            };
            let position = [d.position[0].0, d.position[1].0, d.position[2].0];
            if position.iter().any(|v| !v.is_finite()) {
                return Err(format!(
                    "{source}: decal {:?}: position must be finite [x, y, z], got {position:?}",
                    d.name
                ));
            }
            let rotation = d
                .rotation
                .map(|r| [r[0].0, r[1].0, r[2].0])
                .unwrap_or([0.0, 0.0, 0.0]);
            if rotation.iter().any(|v| !v.is_finite()) {
                return Err(format!(
                    "{source}: decal {:?}: rotation must be finite [x, y, z] degrees, got {rotation:?}",
                    d.name
                ));
            }
            let size = [d.size[0].0, d.size[1].0];
            if size.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                return Err(format!(
                    "{source}: decal {:?}: size must be finite and > 0 on both sides [width, depth], got {size:?}",
                    d.name
                ));
            }
            let depth_fade_factor = d.depth_fade_factor.map(|f| f.0).unwrap_or(8.0);
            if !depth_fade_factor.is_finite() || depth_fade_factor <= 0.0 {
                return Err(format!(
                    "{source}: decal {:?}: depth_fade_factor must be finite and > 0 (Bevy's default is 8.0), got {depth_fade_factor}",
                    d.name
                ));
            }
            out.push(SceneDecal {
                name: d.name.clone(),
                kind,
                position,
                rotation_euler_deg: rotation,
                size,
                color: d.color,
                seed: d.seed,
                depth_fade_factor,
            });
        }
        out
    };
    // Occlusion culling (loop 10): the `[culling]` table is the
    // opt-in (`occlusion` defaults true when the table is present,
    // like `[ao]`'s `enabled`). Style-agnostic — culling happens
    // before any material pass — so there is no style gate.
    let culling = dto.culling.as_ref().map(|c| CullingSettings {
        occlusion: c.occlusion.unwrap_or(true),
    });
    // Reflections (loop 10, wave 2): resolve + validate the optional
    // `[reflections]` table; absent = off (bit-identical to before).
    // A probe without its own preset inherits the scene's
    // `[environment]` preset (else "day").
    let scene_preset = dto.environment.as_ref().map(|e| e.preset.as_str());
    let reflections = resolve_reflections(dto.reflections, &dto.style, source, scene_preset)?;
    // Water surface (loop 10): resolve + validate the optional
    // `[water]` table; absent (or `enabled = false`) = no water.
    let water = resolve_water(dto.water, &dto.style, source)?;

    // Entities: a plain `shape` spawns one primitive per instance; a
    // `kind` spawns a multi-part kit assembly per instance. Exactly one
    // of `shape` / `kind` must be given.
    // Physics (loop 12): resolve the scene-level `[physics]` table
    // before the entity loop — per-entity resolution needs the scene
    // defaults (sleep thresholds) and the table's presence. `None` =
    // no physics in this scene.
    let physics = resolve_physics(dto.physics.as_ref(), source)?;
    let mut entities: Vec<SceneEntity> = Vec::new();
    let mut model_entities: Vec<GltfModelEntity> = Vec::new();
    // WP-H2 `[entity.light]`: one per carrying instance, in spawn order.
    let mut entity_lights: Vec<AttachedLight> = Vec::new();
    // Loop 12: model names that used the legacy `animation = "..."`
    // key — a model with BOTH that key and `[[animation]]` entries is
    // a hard error (two drivers for one player), caught in
    // `resolve_animations` below.
    let mut legacy_animated: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    // Particle emitters (loop 10): one per `[[entity]]
    // kind = "particles"` instance, in spawn order; the visible
    // particles are ordinary `SceneEntity` entries below (named
    // `{name}#p{global_index}`) carrying a `Particle` component.
    let mut particles: Vec<ParticleEmitter> = Vec::new();
    // Simulated emitters (`[entity.emitter]`, see `particle_sim.rs`).
    let mut sim_emitters: Vec<crate::particle_sim::SimEmitter> = Vec::new();
    // Particle entity names, for the track guard below (the particle
    // system owns those transforms — a translation/rotation track
    // targeting one is a hard error, not a silent no-op).
    let mut particle_names: Vec<String> = Vec::new();
    // Physics entity names (expanded, e.g. `ball#0`), for the track
    // guard below (physics owns those transforms — same rule as
    // particles) and for the `[physics]`-with-no-bodies check after
    // the loop.
    let mut physics_names: Vec<String> = Vec::new();
    let mut character_names: Vec<String> = Vec::new();
    // Heightmap terrains (loop 10): one per `[[entity]]
    // kind = "heightmap"` entry.
    let mut heightmaps: Vec<HeightmapTerrain> = Vec::new();
    // Expanded names of plain shape entities (not kit parts, not
    // particles): the entities a `parent` key may name.
    let mut plain_shape_names: Vec<String> = Vec::new();
    // Displacement builds one subdivided mesh per expanded instance, so
    // the triangle budget is also checked scene-wide (WP8 bound).
    let mut displaced_tris_scene: usize = 0;
    // Pattern bakes run once per `[[entity]]` row (instances share the
    // baked images), so the budget sums rows (WP8 bound).
    let mut pattern_texels_scene: u64 = 0;
    for e in &dto.entity {
        if entities.iter().any(|x: &SceneEntity| {
            x.name == e.name || x.name.starts_with(&format!("{name}#", name = e.name))
        }) || model_entities.iter().any(|m| m.name == e.name)
            || sim_emitters.iter().any(|m| m.name == e.name)
        {
            return Err(format!("{source}: duplicate entity name {:?}", e.name));
        }
        if e.emitter.is_some() && e.kind.as_deref() != Some("particles") {
            return Err(format!(
                "{source}: entity {:?}: `[entity.emitter]` is only valid on `kind = \"particles\"` (it configures a simulated particle emitter) — remove the table or set kind = \"particles\"",
                e.name
            ));
        }
        let given = [e.shape.is_some(), e.kind.is_some(), e.model.is_some()]
            .iter()
            .filter(|v| **v)
            .count();
        if given != 1 {
            return Err(format!(
                "{source}: entity {:?}: give exactly one of `shape` ({VALID_SHAPES}), `kind` ({VALID_KINDS}) or `model` (a .glb asset path, e.g. \"models/Fox.glb\")",
                e.name
            ));
        }
        if (e.morph_mode.is_some() || e.bone_mode.is_some()) && e.model.is_none() {
            return Err(format!(
                "{source}: entity {:?}: `morph_mode` / `bone_mode` are only valid on glTF model entities (model = \"...\"); they say how morph / bone param tracks combine with the model's clips — remove the key",
                e.name
            ));
        }
        if e.shape.is_none() && (e.geometry.is_some() || (e.parent.is_some() && e.model.is_none())) {
            return Err(format!(
                "{source}: entity {:?}: {} only valid on plain `shape` entities (kit assemblies, glTF models, heightmaps and particle emitters build their own meshes and are not part of a hierarchy); remove it, or make this a shape entity",
                e.name,
                if e.geometry.is_some() { "[entity.geometry] is" } else { "`parent` is" }
            ));
        }
        if e.count == 0 {
            return Err(format!(
                "{source}: entity {:?}: count must be >= 1, got 0",
                e.name
            ));
        }
        // Physics (loop 12): colliders / rigid bodies only exist on
        // plain `shape` entities in this loop — kit parts and glTF
        // models have no physics surface yet (a collider on one would
        // be a silent no-op, so it is a hard error naming the rule).
        if (e.collider.is_some() || e.rigid_body.is_some()) && e.shape.is_none() {
            return Err(format!(
                "{source}: entity {:?}: [entity.collider] / [entity.rigid-body] are only valid on plain `shape` entities in this loop (kit assemblies and glTF models have no physics surface yet) — remove the tables, or make this a shape entity",
                e.name
            ));
        }
        // Instancing layout (the original entity layouts, or WP-H1's
        // light-row layouts), computed once per row.
        // A simulated emitter is one emitter: every instancing key is a
        // hard error on it (checked before the layout, so the message
        // names the rule rather than a layout detail).
        if e.kind.as_deref() == Some("particles")
            && e.emitter.is_some()
            && (e.count != 1
                    || e.placement.is_some()
                    || e.area.is_some()
                    || e.spacing.is_some()
                    || e.step.is_some()
                    || e.columns.is_some()
                    || e.grid_spacing.is_some()
                    || e.ring_radius.is_some()
                    || e.ring_start_deg.is_some()
                    || e.ring_align.is_some()
                    || e.scatter_size.is_some()
                    || e.scale_variation.is_some()
                    || e.yaw_variation.is_some())
        {
            return Err(format!(
                "{source}: entity {:?} (kind \"particles\" with [entity.emitter]): count / placement / spacing / area and the layout keys (step, columns, grid_spacing, ring_*, scatter_size, scale_variation, yaw_variation) are instancing keys; a simulated emitter is one emitter (declare several entities for several emitters)",
                e.name
            ));
        }
        let layout = entity_layout(e, source)?;
        let area = layout.area;
        // WP-H2: the carried light, resolved once per row.
        let carried = match &e.light {
            None => None,
            Some(d) => Some(std::sync::Arc::new(super::entity_light::resolve_entity_light(
                d,
                &format!("entity {:?}", e.name),
                &dto.style,
                source,
            )?)),
        };
        if carried.is_some() && e.shape.is_none() && e.model.is_none() {
            return Err(format!(
                "{source}: entity {:?}: [entity.light] is only valid on a plain shape entity (every instance carries one) or a glTF model entity; {} — remove the table{}",
                e.name,
                match e.kind.as_deref() {
                    Some("particles") => "a particle emitter has no single body to carry it",
                    Some("heightmap") => "a terrain has no single point to carry it",
                    _ => "a kit assembly is several parts with no common root",
                },
                if e.kind.as_deref() == Some("particles") {
                    " (a simulated emitter lights its particles with [entity.emitter] light_count)"
                } else {
                    ""
                }
            ));
        }
        let scale = e
            .scale
            .map(|s| [s[0].0, s[1].0, s[2].0])
            .unwrap_or([1.0, 1.0, 1.0]);
        entity_scale_check(source, &e.name, scale)?;
        let rotation = e
            .rotation
            .map(|r| [r[0].0, r[1].0, r[2].0])
            .unwrap_or([0.0, 0.0, 0.0]);
        let position = [e.position[0].0, e.position[1].0, e.position[2].0];

        // Material / texture system (loop 9): resolve the
        // `[entity.material]` table (ranges + integer rules are hard
        // errors naming the entity and the knob). The resolved value
        // is copied onto every expanded instance / kit part below.
        if let Some(m) = &e.material {
            pattern_texels_scene += m.pattern_texels();
            if pattern_texels_scene > crate::pattern::MAX_SCENE_PATTERN_TEXELS {
                return Err(format!(
                    "{source}: entity {:?}: [entity.material.pattern] brings the scene's pattern bakes to {pattern_texels_scene} texels (resolution^2 summed over every entity with a pattern), over the scene-wide {} limit (four bakes at resolution 2048); lower `resolution` or reuse fewer distinct patterns",
                    e.name,
                    crate::pattern::MAX_SCENE_PATTERN_TEXELS
                ));
            }
        }
        // A glTF model's table is resolved by `resolve_model_material`
        // below (its own key set and file-aware rules).
        let material = if e.model.is_some() {
            EntityMaterial::default()
        } else {
            resolve_material(e.material.as_ref(), &e.name, source, base_dir)?
        };
        // Displacement rebuilds one mesh per entity, so it applies to
        // plain shape entities only (kit parts, heightmaps, particles
        // and glTF models build their meshes elsewhere). The triangle
        // budget is checked here so a too-fine subdivision fails
        // validation, not the render.
        if let Some(d) = &material.displacement {
            let Some(shape) = &e.shape else {
                return Err(format!(
                    "{source}: entity {:?}: [entity.material.displacement] only applies to shape entities (shape = cube | sphere | disc | plane); remove it",
                    e.name
                ));
            };
            let base = match shape.as_str() {
                "cube" => Some(Mesh::from(Cuboid::new(1.0, 1.0, 1.0))),
                "sphere" => Some(Mesh::from(Sphere::new(1.0))),
                "disc" => Some(Mesh::from(Circle::new(1.0))),
                "plane" => Some(Mesh::from(Plane3d::new(Vec3::Y, Vec2::splat(0.5)))),
                _ => None,
            };
            if let Some(base) = base {
                let tris = crate::relief::triangle_count(&base) * (1usize << (2 * d.subdivisions));
                if tris > crate::relief::MAX_DISPLACED_TRIANGLES {
                    return Err(format!(
                        "{source}: entity {:?}: [entity.material.displacement] subdivisions = {} gives {tris} triangles on a {shape}, over the {} limit; lower subdivisions",
                        e.name,
                        d.subdivisions,
                        crate::relief::MAX_DISPLACED_TRIANGLES
                    ));
                }
                displaced_tris_scene = displaced_tris_scene.saturating_add(tris.saturating_mul(e.count as usize));
                if displaced_tris_scene > crate::relief::MAX_DISPLACED_TRIANGLES_SCENE {
                    return Err(format!(
                        "{source}: entity {:?}: [entity.material.displacement] brings the scene to {displaced_tris_scene} displaced triangles (each of the {} instances builds its own mesh), over the scene-wide {} limit; lower subdivisions or count",
                        e.name,
                        e.count,
                        crate::relief::MAX_DISPLACED_TRIANGLES_SCENE
                    ));
                }
            }
        }

        // Loop 12 (ui-state): resolve `[entity.gameplay]` — health is
        // only meaningful on a plain shape entity: a kit expands into
        // parts, a glTF model / heightmap / particles entity has no
        // single body to damage. An empty table is a hard error (the
        // only key is `health`; an empty table would be a silent
        // no-op). `health` must be finite and > 0.
        let entity_health: Option<f32> = match &e.gameplay {
            None => None,
            Some(g) => {
                if e.shape.is_none() {
                    return Err(format!(
                        "{source}: entity {:?}: [entity.gameplay] is only valid on a plain shape entity (shape = ...); kits, glTF models, heightmaps and particle emitters have no single body to damage — remove the [entity.gameplay] table",
                        e.name
                    ));
                }
                match g.health {
                    None => {
                        return Err(format!(
                            "{source}: entity {:?}: [entity.gameplay] has no `health` key — the only key in loop 12 is `health` (max health, finite and > 0); an empty table is a silent no-op",
                            e.name
                        ));
                    }
                    Some(h) if h.0.is_finite() && h.0 > 0.0 => Some(h.0),
                    Some(h) => {
                        return Err(format!(
                            "{source}: entity {:?}: [entity.gameplay] health must be finite and > 0, got {}",
                            e.name, h.0
                        ));
                    }
                }
            }
        };

        // glTF model entity (loop-4 spike): `size`/`color` mean nothing
        // here — geometry and materials come from the .glb — and
        // instancing is not implemented for models (`count` must be 1).
        if let Some(model_path) = &e.model {
            if e.particles.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (model {:?}): `[entity.particles]` is only valid on `kind = \"particles\"`; a glTF model is not a particle emitter — remove the [entity.particles] table",
                    e.name, model_path
                ));
            }
            if e.heightmap.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (model {:?}): `[entity.heightmap]` is only valid on `kind = \"heightmap\"`; a glTF model is not a terrain — remove the [entity.heightmap] table",
                    e.name, model_path
                ));
            }
            if e.count != 1 {
                return Err(format!(
                    "{source}: entity {:?} (model {:?}): count must be 1 for glTF models (instancing is not implemented for models), got {}",
                    e.name, model_path, e.count
                ));
            }
            if e.size.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (model {:?}): `size` is not used for glTF models (geometry comes from the .glb); use `scale` to resize",
                    e.name, model_path
                ));
            }
            if e.color.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (model {:?}): `color` is not used for glTF models (materials come from the .glb)",
                    e.name, model_path
                ));
            }
            let model_ref =
                validate_gltf_model(model_path, e.animation.as_deref(), source)?;
            if e.animation.is_some() {
                legacy_animated.insert(e.name.clone());
            }
            // WP-B2: `[entity.material]` on a model = StandardMaterial
            // scalar overrides on every material of the model.
            let model_material = match &e.material {
                None => crate::material::ModelOverrides::default(),
                Some(m) => resolve_model_material(m, &e.name, model_path, &model_ref, &dto.style, source)?,
            };
            if let Some(l) = &carried {
                entity_lights.push(AttachedLight {
                    target: e.name.clone(),
                    on_model: true,
                    disc_base: false,
                    shadows: l.shadows,
                    light: l.clone(),
                });
            }
            model_entities.push(GltfModelEntity {
                name: e.name.clone(),
                model: model_ref,
                position,
                scale,
                rotation_euler_deg: rotation,
                // glTF models default to outlined in toon (closed
                // meshes, same mechanism); `outline = false` opts out.
                outline: e.outline.unwrap_or(true),
                material: model_material,
                parent: e.parent.clone(),
                morph_add: pose_mode(e.morph_mode.as_deref(), "morph_mode", &e.name, source)?,
                bone_add: pose_mode(e.bone_mode.as_deref(), "bone_mode", &e.name, source)?,
                modes_from_fragment: e.from_fragment,
            });
            continue;
        }

        if let Some(shape_name) = &e.shape {
            if e.particles.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (shape {:?}): `[entity.particles]` is only valid on `kind = \"particles\"`; a shape is not a particle emitter — remove the [entity.particles] table",
                    e.name, shape_name
                ));
            }
            if e.heightmap.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (shape {:?}): `[entity.heightmap]` is only valid on `kind = \"heightmap\"`; a shape is not a terrain — remove the [entity.heightmap] table",
                    e.name, shape_name
                ));
            }
            let Some(shape) = Shape::from_name(shape_name) else {
                return Err(format!(
                    "{source}: entity {:?}: unknown shape {:?}; valid shapes: {VALID_SHAPES}",
                    e.name, shape_name
                ));
            };
            let size = match &e.size {
                // Generators take their dimensions from
                // [entity.geometry]; `size` there is a hard error
                // naming the fix (`scale` resizes any shape).
                Some(_) if shape.is_generator() => {
                    return Err(format!(
                        "{source}: entity {:?} (shape {:?}): `size` does not apply to a generated shape (its dimensions come from [entity.geometry]); remove size, and use `scale` to resize",
                        e.name, shape_name
                    ));
                }
                None if shape.is_generator() => Vec::new(),
                None => {
                    return Err(format!(
                        "{source}: entity {:?} (shape {:?}): size is required",
                        e.name, shape_name
                    ));
                }
                Some(s) => s.iter().map(|v| v.0).collect::<Vec<f32>>(),
            };
            let (want, ok_len) = size_rule(shape, size.len());
            if !ok_len {
                return Err(format!(
                    "{source}: entity {:?} (shape {:?}): size needs {want}, got {:?}",
                    e.name, shape_name, size
                ));
            }
            let color = match e.color {
                None => {
                    return Err(format!(
                        "{source}: entity {:?} (shape {:?}): color is required",
                        e.name, shape_name
                    ));
                }
                Some(c) => c,
            };
            // An outline shell is an inverted hull: it is only defined
            // for closed meshes. `outline = true` on a disc/plane is a
            // hard error naming the rule (the 1.06x shell would be
            // coplanar with the surface — z-fighting, or a spurious
            // black ring). `outline = false` is valid on every shape.
            if e.outline == Some(true) && matches!(shape, Shape::Disc | Shape::Plane) {
                return Err(format!(
                    "{source}: entity {:?} (shape {:?}): `outline = true` is only valid on closed meshes (cube, sphere); a disc/plane has no closed volume for an inverted-hull shell — remove `outline` or set it to false",
                    e.name, shape_name
                ));
            }
            // New shapes: the mesh is built (and validated) here, once
            // per `[[entity]]`; every instance shares it.
            let geometry = resolve_geometry(shape, &size, e.geometry.as_ref(), &e.name, source)?;
            if let Some(g) = &geometry {
                if e.outline == Some(true) && !g.closed {
                    return Err(format!(
                        "{source}: entity {:?} (shape {:?}): `outline = true` is only valid on closed meshes; this mesh has open edges (a partial lathe angle, a profile that does not reach the axis at both ends, or an open inline mesh), so an inverted-hull shell would show through — remove `outline` or set it to false",
                        e.name, shape_name
                    ));
                }
                if let Some(d) = &material.displacement {
                    let tris = crate::geometry::counts(&g.mesh).1 * (1usize << (2 * d.subdivisions));
                    if tris > crate::relief::MAX_DISPLACED_TRIANGLES {
                        return Err(format!(
                            "{source}: entity {:?}: [entity.material.displacement] subdivisions = {} gives {tris} triangles on this {shape_name}, over the {} limit; lower subdivisions or the [entity.geometry] segment counts",
                            e.name,
                            d.subdivisions,
                            crate::relief::MAX_DISPLACED_TRIANGLES
                        ));
                    }
                    displaced_tris_scene = displaced_tris_scene.saturating_add(tris.saturating_mul(e.count as usize));
                    if displaced_tris_scene > crate::relief::MAX_DISPLACED_TRIANGLES_SCENE {
                        return Err(format!(
                            "{source}: entity {:?}: [entity.material.displacement] brings the scene to {displaced_tris_scene} displaced triangles (each of the {} instances builds its own mesh), over the scene-wide {} limit; lower subdivisions or count",
                            e.name,
                            e.count,
                            crate::relief::MAX_DISPLACED_TRIANGLES_SCENE
                        ));
                    }
                }
            }
            // Physics (loop 12): resolve the collider / rigid-body
            // tables for this shape (pairing, shape/size defaults and
            // ranges are all hard errors — see
            // `resolve_entity_physics`). The resolved value is copied
            // onto every expanded instance below.
            let (collider, rigid_body) =
                resolve_entity_physics(e, shape, &size, physics.as_ref(), source)?;
            for i in 0..e.count {
                let inst = layout.instance(i);
                let (dx, dz, scale_mul, rot_y) = (inst.dx, inst.dz, inst.scale_mul, inst.rot_y);
                let name = if e.count == 1 {
                    e.name.clone()
                } else {
                    format!("{}#{i}", e.name)
                };
                if collider.is_some() {
                    physics_names.push(name.clone());
                }
                if let Some(l) = &carried {
                    entity_lights.push(AttachedLight {
                        target: name.clone(),
                        on_model: false,
                        disc_base: shape == Shape::Disc,
                        shadows: l.shadows,
                        light: l.clone(),
                    });
                }
                plain_shape_names.push(name.clone());
                entities.push(SceneEntity {
                    name,
                    shape,
                    size: size.clone(),
                    position: [position[0] + dx, inst.y(position[1]), position[2] + dz],
                    color,
                    scale: [
                        scale[0] * scale_mul,
                        scale[1] * scale_mul,
                        scale[2] * scale_mul,
                    ],
                    rotation_euler_deg: [rotation[0], rotation[1] + rot_y, rotation[2]],
                    outline: e.outline,
                    material: material.clone(),
                    collider: collider.clone(),
                    rigid_body: rigid_body.clone(),
                    gameplay_health: entity_health,
                    geometry: geometry.clone(),
                    parent: e.parent.clone(),
                });
            }
        } else {
            // Particle emitter (loop 10): `kind = "particles"` spawns
            // one emitter per instance (`count`, placed by the usual
            // grid/line/scatter rules); each emitter owns `particles`
            // particles. The visible swarm is ordinary `SceneEntity`
            // entries (unit meshes — the runtime scale carries the
            // size — named `{name}#p{global_index}`) carrying a
            // `Particle` component; `animate_particles` drives their
            // transforms from the frame index. The `#p` prefix keeps
            // particle names out of the emitter-instance namespace
            // (`{name}#{i}`), so a two-emitter scene cannot collide.
            if e.kind.as_deref() == Some("particles") && e.emitter.is_some() {
                // Simulated emitter (`particle_sim.rs`): one emitter,
                // one dynamic mesh. The preset table, instancing and
                // the shape-material tables do not apply to it, and
                // each is a hard error rather than a silent ignore.
                let reject = |what: &str| -> Result<(), String> {
                    Err(format!(
                        "{source}: entity {:?} (kind \"particles\" with [entity.emitter]): {what}",
                        e.name
                    ))
                };
                if e.particles.is_some() {
                    reject("`[entity.particles]` (the preset model) and `[entity.emitter]` (the simulated model) are two different emitters — give one")?;
                }
                if e.material.is_some() || e.heightmap.is_some() || e.gameplay.is_some() {
                    reject("[entity.material] / [entity.heightmap] / [entity.gameplay] do not apply to a simulated emitter (its look is the [entity.emitter] knobs)")?;
                }
                if e.outline == Some(true) {
                    reject("`outline = true` is not valid on particles")?;
                }
                if scale[0] != scale[1] || scale[1] != scale[2] {
                    reject("scale must be uniform (it multiplies the particle size)")?;
                }
                let ctx = crate::particle_sim::EntityContext {
                    source,
                    name: &e.name,
                    position,
                    rotation_deg: rotation,
                    uniform_scale: scale[0],
                    size: e.size.as_ref().map(|v| v.iter().map(|f| f.0).collect()),
                    color: e.color,
                    seed: e.seed,
                    style: &dto.style,
                    has_gameplay: dto.gameplay.is_some(),
                    base_dir,
                };
                sim_emitters.push(crate::particle_sim::resolve_emitter(
                    e.emitter.as_ref().expect("checked above"),
                    &ctx,
                )?);
                continue;
            }
            if e.kind.as_deref() == Some("particles") {
                if e.heightmap.is_some() {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): `[entity.heightmap]` is only valid on `kind = \"heightmap\"`; a particle emitter is not a terrain — remove the [entity.heightmap] table",
                        e.name
                    ));
                }
                let p = e.particles.as_ref();
                let effect_name = p
                    .and_then(|d| d.effect.clone())
                    .unwrap_or_else(|| "rain".to_string());
                let Some(effect) = ParticleEffect::from_name(&effect_name) else {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): unknown effect {effect_name:?}; valid effects: {}",
                        e.name,
                        crate::particles::VALID_EFFECTS
                    ));
                };
                let per_emitter = p.and_then(|d| d.particles).unwrap_or(
                    crate::particles::DEFAULT_PARTICLES,
                );
                if !(1..=crate::particles::MAX_PARTICLES_PER_EMITTER)
                    .contains(&per_emitter)
                {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): [entity.particles] particles must be an integer in 1..={} (particles per emitter), got {per_emitter}",
                        e.name,
                        crate::particles::MAX_PARTICLES_PER_EMITTER
                    ));
                }
                let height = p
                    .and_then(|d| d.height.map(|f| f.0))
                    .unwrap_or(crate::particles::DEFAULT_HEIGHT);
                if !height.is_finite() || height <= 0.0 {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): [entity.particles] height must be finite and > 0 (the fall/rise column in metres), got {height}",
                        e.name
                    ));
                }
                let speed = p
                    .and_then(|d| d.speed.map(|f| f.0))
                    .unwrap_or(crate::particles::DEFAULT_SPEED);
                if !speed.is_finite() || !(0.0..=10.0).contains(&speed) {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): [entity.particles] speed must be finite and in [0, 10], got {speed}",
                        e.name
                    ));
                }
                // `stretch`: omitted = the per-effect default (rain
                // 5.0, speedlines 12.0); explicit = finite and > 0
                // or a hard error; explicit on a non-streak effect
                // (whose default is None) is a hard error naming
                // the rule — a knob without its mechanism is an
                // error, never a silent ignore.
                let stretch = match p.and_then(|d| d.stretch.map(|f| f.0)) {
                    Some(v) => {
                        if !v.is_finite() || v <= 0.0 {
                            return Err(format!(
                                "{source}: entity {:?} (kind \"particles\"): stretch must be finite and > 0, got {v}",
                                e.name
                            ));
                        }
                        if effect.stretch_default().is_none() {
                            return Err(format!(
                                "{source}: entity {:?} (kind \"particles\"): `stretch` is set on effect \"{effect_name}\"; stretch is only valid on rain and speedlines",
                                e.name
                            ));
                        }
                        v
                    }
                    None => effect.stretch_default().unwrap_or(0.0),
                };
                // `size` is one value [s]: the base particle size in
                // metres. The entity `scale` multiplies it (and must
                // be uniform — a stretched swarm is a stretched
                // particle, and a non-uniform scale would silently
                // distort every streak/splat).
                let base_size = match &e.size {
                    None => crate::particles::DEFAULT_BASE_SIZE,
                    Some(s) if s.len() == 1 => s[0].0,
                    Some(s) => {
                        return Err(format!(
                            "{source}: entity {:?} (kind \"particles\"): size needs 1 value [base particle size in metres], got {:?}",
                            e.name,
                            s.iter().map(|v| v.0).collect::<Vec<f32>>()
                        ));
                    }
                };
                if !base_size.is_finite() || base_size <= 0.0 {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): size must be finite and > 0, got {base_size}",
                        e.name
                    ));
                }
                if scale[0] != scale[1] || scale[1] != scale[2] {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): scale must be uniform (all three equal) — it multiplies the particle size only (area/height stay world-space); got {scale:?}",
                        e.name
                    ));
                }
                // An outline shell is an inverted hull: it is only
                // defined for closed meshes, and a shell on every
                // particle would double the draw calls and read as
                // black blobs — `outline = true` on particles is a
                // hard error naming the rule.
                if e.outline == Some(true) {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"particles\"): `outline = true` is not valid on particles (a shell on every particle would double the draw calls and read as black blobs — remove `outline` or set it to false",
                        e.name
                    ));
                }
                let (_, shape, default_color) = effect.params();
                let color = e.color.unwrap_or(default_color);
                let mut first_index = particles
                    .iter()
                    .map(|em: &ParticleEmitter| em.count as usize)
                    .sum::<usize>() as u32;
                for i in 0..e.count {
                    let inst = layout.instance(i);
                    let (dx, dz, rot_y) = (inst.dx, inst.dz, inst.rot_y);
                    let origin = [position[0] + dx, inst.y(position[1]), position[2] + dz];
                    particles.push(ParticleEmitter {
                        name: e.name.clone(),
                        effect,
                        origin,
                        yaw_deg: rotation[1] + rot_y,
                        count: per_emitter,
                        seed: e.seed,
                        area,
                        height,
                        speed,
                        stretch,
                        base_size,
                        size_scale: scale[0],
                        first_index,
                        frame_dt: crate::particles::FRAME_DT,
                    });
                    for j in 0..per_emitter {
                        let global = first_index + j;
                        let pname = format!("{}#p{global}", e.name);
                        particle_names.push(pname.clone());
                        entities.push(SceneEntity {
                            name: pname,
                            shape,
                            size: match shape {
                                Shape::Cube => vec![1.0, 1.0, 1.0],
                                _ => vec![1.0],
                            },
                            position: origin,
                            color,
                            scale: [1.0, 1.0, 1.0],
                            rotation_euler_deg: [0.0, 0.0, 0.0],
                            // Toon would otherwise shell every
                            // particle (cube/sphere default to
                            // outlined); particles are explicitly
                            // un-outlined.
                            outline: Some(false),
                            material: material.clone(),
                            // Particles never carry physics (the
                            // particle system owns their transforms).
                            collider: None,
                            rigid_body: None,
                            gameplay_health: None,
                            geometry: None,
                            parent: None,
                        });
                    }
                    first_index += per_emitter;
                }
                continue;
            }
            // Heightmap terrain (loop 10): `kind = "heightmap"` is a
            // single custom mesh, not a primitive assembly — it is a
            // separate branch, not a `build_kit` kind. `count` must be
            // 1 (the glTF-model precedent); `size` is [width] or
            // [width, depth] (default [20, 20]); `color` defaults to
            // grass green. Entities do NOT snap to the terrain height
            // in this round (see `terrain.rs`) — a house or tree
            // placed on a heightmap sits at its authored y.
            if e.kind.as_deref() == Some("heightmap") {
                if e.particles.is_some() {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): `[entity.particles]` is only valid on `kind = \"particles\"`; a terrain is not a particle emitter — remove the [entity.particles] table",
                        e.name
                    ));
                }
                if e.count != 1 {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): count must be 1 for a heightmap (a terrain is one mesh, not an instanced assembly), got {}",
                        e.name, e.count
                    ));
                }
                let size: Vec<f32> = match &e.size {
                    None => vec![20.0, 20.0],
                    Some(s) => s.iter().map(|v| v.0).collect(),
                };
                if !(size.len() == 1 || size.len() == 2) {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): size needs 1 value [size] or 2 values [width, depth], got {:?}",
                        e.name, size
                    ));
                }
                let size = if size.len() == 1 {
                    [size[0], size[0]]
                } else {
                    [size[0], size[1]]
                };
                // Same closed-mesh rule as shapes: the heightmap is an
                // open mesh, so a shell would be coplanar with the
                // surface — `outline = true` is a hard error.
                if e.outline == Some(true) {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): `outline = true` is only valid on closed meshes (cube, sphere); a heightmap is an open mesh — remove `outline` or set it to false",
                        e.name
                    ));
                }
                let h = e.heightmap.as_ref();
                let amplitude = h
                    .and_then(|d| d.amplitude.map(|f| f.0))
                    .unwrap_or(crate::terrain::DEFAULT_AMPLITUDE);
                if !amplitude.is_finite() || amplitude < 0.0 {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): [entity.heightmap] amplitude must be finite and >= 0 (0 = flat), got {amplitude}",
                        e.name
                    ));
                }
                let resolution = h
                    .and_then(|d| d.resolution)
                    .unwrap_or(crate::terrain::DEFAULT_RESOLUTION);
                if !(crate::terrain::MIN_RESOLUTION..=crate::terrain::MAX_RESOLUTION)
                    .contains(&resolution)
                {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): [entity.heightmap] resolution must be an integer in {}..={} (segments per side), got {resolution}",
                        e.name,
                        crate::terrain::MIN_RESOLUTION,
                        crate::terrain::MAX_RESOLUTION
                    ));
                }
                let noise_scale = h
                    .and_then(|d| d.noise_scale)
                    .unwrap_or(crate::material::DEFAULT_NOISE_SCALE);
                if !(1..=32).contains(&noise_scale) {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): [entity.heightmap] noise_scale must be an integer in 1..=32 (cells across the terrain), got {noise_scale}",
                        e.name
                    ));
                }
                let noise_octaves = h
                    .and_then(|d| d.noise_octaves)
                    .unwrap_or(crate::material::DEFAULT_NOISE_OCTAVES);
                if !(1..=8).contains(&noise_octaves) {
                    return Err(format!(
                        "{source}: entity {:?} (kind \"heightmap\"): [entity.heightmap] noise_octaves must be an integer in 1..=8, got {noise_octaves}",
                        e.name
                    ));
                }
                heightmaps.push(HeightmapTerrain {
                    name: e.name.clone(),
                    position,
                    size,
                    scale,
                    rotation_euler_deg: rotation,
                    color: e.color.unwrap_or(crate::terrain::DEFAULT_TERRAIN_COLOR),
                    seed: e.seed,
                    noise_scale,
                    noise_octaves,
                    amplitude,
                    resolution,
                    material,
                });
                continue;
            }
            // Kit assembly.
            if e.particles.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (kind {:?}): `[entity.particles]` is only valid on `kind = \"particles\"`; a kit is not a particle emitter — remove the [entity.particles] table",
                    e.name,
                    e.kind.as_deref().unwrap()
                ));
            }
            if e.heightmap.is_some() {
                return Err(format!(
                    "{source}: entity {:?} (kind {:?}): `[entity.heightmap]` is only valid on `kind = \"heightmap\"`; a kit is not a terrain — remove the [entity.heightmap] table",
                    e.name,
                    e.kind.as_deref().unwrap()
                ));
            }
            let kind = match e.kind.as_deref().unwrap() {
                "terrain" => KitKind::Terrain,
                "tree" => KitKind::Tree,
                "house" => KitKind::House,
                "character" => KitKind::Character,
                other => {
                    return Err(format!(
                        "{source}: entity {:?}: unknown kind {other:?}; valid kinds: {VALID_KINDS}",
                        e.name
                    ));
                }
            };
                if kind == KitKind::Character {
                    character_names.push(e.name.clone());
                }
            let size: Vec<f32> = match &e.size {
                None => match kind {
                    KitKind::Terrain => vec![20.0, 20.0],
                    _ => vec![1.0],
                },
                Some(s) => s.iter().map(|v| v.0).collect(),
            };
            if (kind == KitKind::Terrain && !(size.len() == 1 || size.len() == 2))
                || (kind != KitKind::Terrain && size.len() != 1)
            {
                let want = if kind == KitKind::Terrain {
                    "1 value [size] or 2 values [width, depth]"
                } else {
                    "1 value [overall scale]"
                };
                return Err(format!(
                    "{source}: entity {:?} (kind {:?}): size needs {want}, got {:?}",
                    e.name,
                    e.kind.as_deref().unwrap(),
                    size
                ));
            }
            let color = e.color.unwrap_or_else(|| default_kit_color(kind));
            for i in 0..e.count {
                let inst = layout.instance(i);
                let (dx, dz, scale_mul, rot_y) = (inst.dx, inst.dz, inst.scale_mul, inst.rot_y);
                let origin = [position[0] + dx, inst.y(position[1]), position[2] + dz];
                let inst_rot = [rotation[0], rotation[1] + rot_y, rotation[2]];
                for part in build_kit(
                    kind, &size, color, origin, scale_mul, scale, inst_rot, e.seed, i,
                ) {
                    // Same closed-mesh rule as shapes: a kit part that
                    // is a disc/plane (terrain ground) cannot take a
                    // shell — `outline = true` on such an assembly is a
                    // hard error naming the part.
                    if e.outline == Some(true)
                        && matches!(part.shape, Shape::Disc | Shape::Plane)
                    {
                        return Err(format!(
                            "{source}: entity {:?} (kind {:?}): `outline = true` is only valid on closed meshes (cube, sphere); part {:?} is a {:?} — remove `outline` or set it to false",
                            e.name,
                            e.kind.as_deref().unwrap(),
                            part.suffix,
                            part.shape
                        ));
                    }
                    entities.push(SceneEntity {
                        name: format!("{}#{i}_{}", e.name, part.suffix),
                        shape: part.shape,
                        size: part.size,
                        position: part.position,
                        color: part.color,
                        scale: part.scale,
                        rotation_euler_deg: part.rotation_euler_deg,
                        outline: e.outline,
                        material: material.clone(),
                        // Kit parts never carry physics in this loop.
                        collider: None,
                        rigid_body: None,
                        gameplay_health: None,
                        geometry: None,
                        parent: None,
                    });
                }
            }
        }
    }

    // Hierarchy: `parent` must name another plain shape entity, with
    // no cycles and no physics on either side (see `hierarchy.rs`).
    let bone_parented = check_parents(&entities, &plain_shape_names, &model_entities, source)?;

    // Physics (loop 12): a `[physics]` table with no physics entity
    // would insert a solver that simulates nothing — a silent no-op,
    // so it is a hard error naming the rule.
    if physics.is_some() && physics_names.is_empty() {
        return Err(format!(
            "{source}: [physics] is present but no [[entity]] has [entity.collider] / [entity.rigid-body] — a physics table with nothing to simulate is a silent no-op; add a collider + rigid-body to an entity, or remove the [physics] table"
        ));
    }

    // glTF spike scope (loop 5): models render in PBR, toon, or flat.
    // Toon/flat re-material the loader's StandardMaterial after load
    // (see gltf_spike::rematerialize_gltf); `wire` on glTF meshes is
    // still out of scope — the wire look needs a line-color policy for
    // glTF materials, which was not decided, so it stays a hard error.
    if !model_entities.is_empty() && dto.style == "wire" {
        return Err(format!(
            "{source}: glTF models do not support style \"wire\" in the spike; use style = \"pbr\", \"toon\", or \"flat\"",
        ));
    }
    // WP-B2: a model's material extensions reach toon / flat only as far
    // as the re-materialing carries them (base colour, emissive and
    // their textures): KHR_materials_emissive_strength scales the
    // emissive factor and survives; clearcoat, ior, specular,
    // transmission and volume would be dropped, so they are a hard
    // error there rather than a silent loss.
    if dto.style == "toon" || dto.style == "flat" {
        for m in &model_entities {
            if let Some(ext) = m.model.extensions.iter().find(|e| {
                !crate::gltf_spike::TOON_FLAT_MATERIAL_EXTENSIONS.contains(&e.as_str())
            }) {
                return Err(format!(
                    "{source}: entity {:?} (model {:?}) uses {ext}, which only style \"pbr\" renders (the {} re-materialing keeps base colour and emissive only; {} survive it); use style = \"pbr\" or a model without the extension",
                    m.name,
                    m.model.path,
                    dto.style,
                    crate::gltf_spike::TOON_FLAT_MATERIAL_EXTENSIONS.join(", ")
                ));
            }
        }
    }

    // Material system (loop 9): wire has no material model — the look
    // is dark unlit faces + a line color, so every map and scalar in
    // `[entity.material]` would be a silent no-op there. Same
    // hard-error idiom as `[outline]` on a non-toon scene: a table
    // that can do nothing is an error, not an ignore.
    if dto.style == "wire" {
        if let Some(e) = entities.iter().find(|e| !e.material.is_default()) {
            return Err(format!(
                "{source}: entity {:?}: `[entity.material]` does not apply to style \"wire\" (wireframe is dark faces + a line color — there is no surface for a map or a roughness/metalness scalar to land on); remove the [entity.material] table or switch the scene to pbr, toon, or flat",
                e.name
            ));
        }
    }
    // Transparency / refraction (loop 10): PBR only. The toon/flat
    // custom shaders have no transmission/refraction model, so a
    // `transmission > 0` or `diffuse_transmission > 0` on those styles
    // would be silently meaningless — the same hard-error idiom as
    // `[gi]` on non-PBR (the albedo texture still works there, so
    // the check is on the transmission switches, not on the table).
    // (`wire` is already covered by the check above: transmission
    // makes the material non-default.)
    if dto.style != "pbr" {
        if let Some(e) = entities.iter().find(|e| {
            e.material.transmission > 0.0 || e.material.diffuse_transmission > 0.0
        }) {
            return Err(format!(
                "{source}: entity {:?}: `[entity.material]` transmission / diffuse_transmission only applies to style \"pbr\" (the toon/flat shaders have no refraction model); remove the transmission knobs or switch the scene to pbr",
                e.name
            ));
        }
    }

    // WP-B2: the StandardMaterial scalars (clearcoat, anisotropy,
    // emissive, reflectance / specular tint, culling, unlit, fog) are
    // fields of Bevy's PBR material; the toon and flat shaders have no
    // such layer, lobe or switch, so each is a hard error there rather
    // than a silent drop. (`wire` is covered above: the knobs make the
    // material non-default.)
    if dto.style == "toon" || dto.style == "flat" {
        let with_material = entities
            .iter()
            .map(|e| (&e.name, &e.material))
            .chain(heightmaps.iter().map(|h| (&h.name, &h.material)));
        for (name, material) in with_material {
            if let Some(key) = crate::material::first_standard_key(&material.standard) {
                return Err(format!(
                    "{source}: entity {:?}: [entity.material] {key} only applies to style \"pbr\" (it is a Bevy StandardMaterial field; the {} shader has no clearcoat, anisotropy, emissive, specular, culling, unlit or fog switch); remove it or switch the scene to pbr",
                    name, dto.style
                ));
            }
        }
    }

    // Texture input (`[entity.material.maps]`): pbr takes every slot.
    // The toon/flat shaders sample one base-colour texture at the raw
    // mesh UV — no normal, roughness, metallic, emissive or occlusion
    // model, and no UV transform — so any other slot, or a non-identity
    // uv_* placement, is a hard error there rather than a silent drop.
    // (`wire` is already covered above: maps make the material
    // non-default.)
    if dto.style == "toon" || dto.style == "flat" {
        let with_material = entities
            .iter()
            .map(|e| (&e.name, &e.material))
            .chain(heightmaps.iter().map(|h| (&h.name, &h.material)));
        for (name, material) in with_material {
            let Some(maps) = &material.maps else { continue };
            if material.parallax.is_some() {
                return Err(format!(
                    "{source}: entity {:?}: [entity.material.parallax] only applies to style \"pbr\" (it is Bevy StandardMaterial parallax mapping; the {} shader has no depth-map path); remove it or use [entity.material.displacement], which moves real geometry in every style",
                    name, dto.style
                ));
            }
            if let Some(m) = maps.maps.iter().find(|m| {
                m.slot != crate::texture::MapSlot::BaseColor
                    && !(m.slot == crate::texture::MapSlot::Height
                        && material.displacement.is_some())
            }) {
                return Err(format!(
                    "{source}: entity {:?}: [entity.material.maps.{}] only applies to style \"pbr\" (the {} shader samples a base-colour texture only — it has no normal, roughness, metallic, emissive or occlusion model); remove the map or switch the scene to pbr",
                    name,
                    m.slot.name(),
                    dto.style
                ));
            }
            if !maps.uv().is_identity() {
                return Err(format!(
                    "{source}: entity {:?}: [entity.material.maps] uv_scale / uv_offset / uv_rotation only apply to style \"pbr\" (the {} shader samples at the raw mesh UV); remove the uv_* knobs or switch the scene to pbr",
                    name, dto.style
                ));
            }
        }
    }

    // Lights: a point light is positioned (`position`, `intensity` in
    // candela-ish units); a directional light travels along `direction`
    // (`intensity` is then illuminance in lux) and may opt into shadows
    // (`shadows = true`, default false). The cross-fields are hard
    // errors, not silently ignored: a `direction` on a point light, a
    // `position` on a directional light, and a `shadows` key on a point
    // light (either value — point lights already always cast shadows
    // here, so the key would be meaningless) all name the offending
    // field and the rule, so a typo cannot silently change the light.
    // The same holds for the loop-9 `volumetric` key and the loop-10
    // CSM keys (`cascades`, `cascade_first_far`,
    // `cascade_max_distance`, `cascade_overlap`, `shadow_map_size`):
    // directional-only, and the CSM keys additionally require
    // `shadows = true` on the same light.
    // Spot lights and `[light.cookie]` (WP9): pbr, toon and flat
    // shade them — toon / flat through the general light loop (Bevy's
    // clustered point / spot / directional lights, their shadow maps
    // and light textures; see `StyleParams::light_loop`), which a spot
    // or a cookie switches on. Wire accepts them too: its faces are
    // unlit, so a spot / cookie lights them exactly as much as a point
    // or directional light does (not at all), and like those it still
    // reaches the frame through volumetric fog. `range` is point / spot
    // only; `inner_angle` / `outer_angle` spot only.
    let mut lights = Vec::with_capacity(dto.light.len());
    // The first light feature in this scene that only the toon / flat
    // light loop can serve (WP9) — `None` keeps those styles on the
    // pre-WP9 key-light path. Resolved against `[style-params] lights`
    // after the param tracks below.
    let mut light_loop_reason: Option<String> = None;
    let loop_style = dto.style == "toon" || dto.style == "flat";
    // WP-H2: entity lights are point / spot lights with their own
    // colour, range and radius — only the light loop shades them in
    // toon / flat (wire is refused in `resolve_entity_light`).
    if loop_style {
        if let Some(a) = entity_lights.first() {
            light_loop_reason = Some(format!("entity {:?} carries an [entity.light]", a.target));
        }
    }
    // WP-H3: particle lights are point lights too (wire is refused for
    // every simulated emitter).
    if loop_style && light_loop_reason.is_none() {
        if let Some(em) = sim_emitters.iter().find(|m| m.lights.is_some()) {
            light_loop_reason = Some(format!("entity {:?} carries particle lights ([entity.emitter] light_count)", em.name));
        }
    }
    let particle_lights: usize = sim_emitters
        .iter()
        .filter_map(|m| m.lights.as_ref())
        .map(|l| l.count as usize)
        .sum();
    if entity_lights.len() + particle_lights > MAX_ENTITY_LIGHTS {
        return Err(format!(
            "{source}: {} entity lights ([entity.light] on every instance of the carrying rows) + {particle_lights} particle lights ([entity.emitter] light_count) — at most {MAX_ENTITY_LIGHTS} per scene (the [[light]] row bound); lower the counts",
            entity_lights.len()
        ));
    }
    // Many lights: toon / flat honour the per-light keys through the
    // light loop (a set key switches it on); the wire style's faces are
    // unlit and it stays a hard error there. A `key_light` scalar track
    // writes ONE intensity to every light, which would erase
    // `intensity_variation`.
    let key_light_track = dto
        .track
        .iter()
        .any(|t| t.kind == "scalar" && t.target == "key_light");
    for (li, l) in dto.light.iter().enumerate() {
        if let Some(k) = l.unknown.keys().next() {
            return Err(format!(
                "{source}: light kind {:?}: unknown key {k:?}",
                l.kind
            ));
        }
        crate::scene_file::params::check_light_name(&dto.light, li, source)?;
        if let Some(k) = l.keys.set_keys().first() {
            if dto.style == "wire" {
                return Err(format!(
                    "{source}: light kind {:?}: `{k}` does not apply to style \"wire\" (the wire faces are unlit — no per-light colour, range, radius or extra lights reach them); remove it or switch the scene to pbr, toon or flat",
                    l.kind
                ));
            }
            if loop_style && light_loop_reason.is_none() {
                light_loop_reason = Some(format!("[[light]] #{li} sets `{k}`"));
            }
        }
        if key_light_track && l.keys.has_intensity_variation() {
            return Err(format!(
                "{source}: light kind {:?}: `intensity_variation` contradicts the scalar track targeting \"key_light\" (the track sets every light to one intensity each frame, erasing the variation) — remove one",
                l.kind
            ));
        }
        if loop_style && light_loop_reason.is_none() {
            if l.kind == "spot" {
                light_loop_reason = Some(format!("[[light]] #{li} is a spot light"));
            } else if l.cookie.is_some() {
                light_loop_reason = Some(format!("[[light]] #{li} has a [light.cookie]"));
            }
        }
        if l.kind != "spot" {
            for (key, present) in [
                ("inner_angle", l.inner_angle.is_some()),
                ("outer_angle", l.outer_angle.is_some()),
            ] {
                if present {
                    return Err(format!(
                        "{source}: light kind {:?}: `{key}` is only valid on a spot light (kind = \"spot\"); remove it",
                        l.kind
                    ));
                }
            }
        }
        // WP-B3 per-light keys: each applies to some kinds only, and a
        // key on the wrong kind is a hard error naming the rule (the
        // light component it would set does not have the field).
        if l.kind != "rect" {
            for (key, present) in [("width", l.width.is_some()), ("height", l.height.is_some())] {
                if present {
                    return Err(format!(
                        "{source}: light kind {:?}: `{key}` is only valid on a rect light (kind = \"rect\"); remove it",
                        l.kind
                    ));
                }
            }
        }
        if l.kind != "directional" {
            for (key, present) in [
                ("soft_shadow_size", l.soft_shadow_size.is_some()),
                ("sun_disk_angle", l.sun_disk_angle.is_some()),
                ("sun_disk_intensity", l.sun_disk_intensity.is_some()),
            ] {
                if present {
                    return Err(format!(
                        "{source}: light kind {:?}: `{key}` is only valid on a directional light{}; remove it",
                        l.kind,
                        if key == "soft_shadow_size" { " (point and spot lights take `soft_shadows = true`, sized by `radius`)" } else { " (Bevy's SunDisk belongs to the directional light that is the sun)" }
                    ));
                }
            }
        }
        if l.kind == "directional" && l.soft_shadows.is_some() {
            return Err(format!(
                "{source}: light kind \"directional\": `soft_shadows` is for point and spot lights (sized by `radius`); a directional light takes `soft_shadow_size = <light size>` instead"
            ));
        }
        let contact_shadows = l.contact_shadows.unwrap_or(false);
        if l.contact_shadows.is_some() && dto.style != "pbr" {
            return Err(format!(
                "{source}: light kind {:?}: `contact_shadows` only applies to style \"pbr\" (Bevy's contact-shadow ray march runs inside the PBR lighting loop; the {} shader never calls it), remove it or switch the scene to pbr",
                l.kind, dto.style
            ));
        }
        let soft_point = l.soft_shadows.unwrap_or(false);
        if soft_point {
            let radius = l.keys.radius.map(|r| r.0).unwrap_or(0.0);
            if radius <= 0.0 {
                return Err(format!(
                    "{source}: light kind {:?}: `soft_shadows = true` needs `radius` > 0 on the same light (Bevy sizes the penumbra by the light radius; the default 0 gives hard shadows, so the switch would do nothing)",
                    l.kind
                ));
            }
        }
        if dto.style == "wire" && (l.soft_shadows.is_some() || l.soft_shadow_size.is_some()) {
            return Err(format!(
                "{source}: light kind {:?}: soft shadows do not apply to style \"wire\" (the wire faces are unlit and receive no shadows); remove the key or switch the scene to pbr, toon or flat",
                l.kind
            ));
        }
        let range = match l.keys.range {
            None => None,
            Some(r) => Some(light_range_check(source, &l.kind, r.0)?),
        };
        let cookie_kind = match l.kind.as_str() {
            "point" => Some(crate::cookie::CookieLightKind::Point),
            "directional" => Some(crate::cookie::CookieLightKind::Directional),
            "spot" => Some(crate::cookie::CookieLightKind::Spot),
            _ => None,
        };
        let cookie = match (&l.cookie, cookie_kind) {
            (Some(c), Some(k)) => Some(std::sync::Arc::new(crate::cookie::resolve_cookie(
                c,
                k,
                base_dir,
                &format!("{source}: [[light]] #{li} [light.cookie]"),
            )?)),
            _ => None,
        };
        match l.kind.as_str() {
            "spot" => {
                if l.shadows.is_some() {
                    return Err(format!(
                        "{source}: light kind \"spot\": `shadows` is only valid on a directional light; spot lights always cast shadows in this engine, so the key is meaningless here — remove the key"
                    ));
                }
                let spot_volumetric = l.volumetric.unwrap_or(false);
                if cookie.as_ref().map(|c| c.occludes).unwrap_or(false) && !spot_volumetric {
                    return Err(format!(
                        "{source}: light kind \"spot\": `occludes = true` on [light.cookie] requires `volumetric = true` on the same light (the mask mesh exists to cut volumetric shafts; without fog there is no shaft to cut — the cookie already patterns direct light)"
                    ));
                }
                if cookie.as_ref().map(|c| c.occludes).unwrap_or(false)
                    && range.unwrap_or(20.0) <= 0.25
                {
                    return Err(format!(
                        "{source}: light kind \"spot\": `occludes = true` needs `range` > 0.25 m (the mask sits at d = clamp(0.1 * range, 0.25, 1.0) from the light; at range <= 0.25 it would sit at or beyond the light's reach and affect nothing)"
                    ));
                }
                for (key, present) in [
                    ("cascades", l.cascades.is_some()),
                    ("cascade_first_far", l.cascade_first_far.is_some()),
                    ("cascade_max_distance", l.cascade_max_distance.is_some()),
                    ("cascade_overlap", l.cascade_overlap.is_some()),
                    ("shadow_map_size", l.shadow_map_size.is_some()),
                ] {
                    if present {
                        return Err(format!(
                            "{source}: light kind \"spot\": `{key}` is only valid on a directional light (spot shadows are a single fixed-size perspective map) — remove it"
                        ));
                    }
                }
                let Some(pos) = l.position else {
                    return Err(format!(
                        "{source}: light kind \"spot\": `position` is required, e.g. position = [0.0, 6.0, 0.0]"
                    ));
                };
                let Some(dir) = l.direction else {
                    return Err(format!(
                        "{source}: light kind \"spot\": `direction` is required (the cone axis, the way the light points), e.g. direction = [0.0, -1.0, 0.0]"
                    ));
                };
                let p = [pos[0].0, pos[1].0, pos[2].0];
                if !p.iter().all(|v| v.is_finite()) {
                    return Err(format!(
                        "{source}: light kind \"spot\": position {p:?} must be finite"
                    ));
                }
                let unit_dir = light_direction_check(source, "spot", [dir[0].0, dir[1].0, dir[2].0])?;
                let outer = match l.outer_angle {
                    None => 45.0,
                    Some(a) => spot_outer_angle_check(source, a.0)?,
                };
                let inner = match l.inner_angle {
                    None => 0.0,
                    Some(a) => spot_inner_angle_check(source, a.0, outer)?,
                };
                if l.keys.shadow_priority.is_some() {
                    return Err(format!(
                        "{source}: light kind \"spot\": `shadow_priority` ranks point lights for the point-light shadow budget; a spot light always keeps its own shadow map — remove it"
                    ));
                }
                // Many lights: `count` + `placement`, `color`, `radius`
                // and the seeded variation expand a spot row exactly
                // like a point row (every instance shares the axis).
                for inst in crate::many_lights::resolve_point(
                    source,
                    "spot",
                    p,
                    l.intensity.0,
                    &l.keys,
                )? {
                    // WP-H1 `ring_align`: each instance's axis turned
                    // about +Y by its outward yaw.
                    let dir = match inst.align_yaw_deg {
                        None => unit_dir,
                        Some(yaw) => (Quat::from_rotation_y(yaw.to_radians())
                            * Vec3::from_array(unit_dir))
                        .to_array(),
                    };
                    lights.push(SceneLight {
                        kind: LightKind::Spot,
                        position: Some(inst.position),
                        direction: Some(dir),
                        intensity: inst.intensity,
                        shadows: false,
                        volumetric: spot_volumetric,
                        cascades: None,
                        cascade_first_far: None,
                        cascade_max_distance: None,
                        cascade_overlap: None,
                        shadow_map_size: None,
                        range,
                        inner_angle: Some(inner),
                        outer_angle: Some(outer),
                        cookie: cookie.clone(),
                        extras: inst.extras,
                        name: l.name.clone(),
                        rect_size: None,
                        contact_shadows,
                        soft_shadows: if soft_point { SoftShadows::On } else { SoftShadows::Off },
                        sun_disk: None,
                    });
                }
            }
            "point" => {
                if l.direction.is_some() {
                    return Err(format!(
                        "{source}: light kind \"point\": `direction` is only valid on a directional light; remove it (a point light is positioned with `position`)"
                    ));
                }
                if l.shadows.is_some() {
                    return Err(format!(
                        "{source}: light kind \"point\": `shadows` is only valid on a directional light; point lights always cast shadows in this engine, so the key is meaningless here — remove it"
                    ));
                }
                // Volumetric point lights: Bevy's fog raymarch loops
                // over the clustered point lights carrying the
                // VolumetricLight flag and samples each one's shadow
                // cubemap, so the shaft is carved by the light's own
                // shadow (point lights are shadowed by default).
                let point_volumetric = l.volumetric.unwrap_or(false);
                if cookie.as_ref().map(|c| c.occludes).unwrap_or(false) && !point_volumetric {
                    return Err(format!(
                        "{source}: light kind \"point\": `occludes = true` on [light.cookie] requires `volumetric = true` on the same light (the mask mesh exists to cut volumetric shafts; without fog there is no shaft to cut — the cookie already patterns direct light)"
                    ));
                }
                if cookie.as_ref().map(|c| c.occludes).unwrap_or(false)
                    && range.unwrap_or(20.0) <= 0.25
                {
                    return Err(format!(
                        "{source}: light kind \"point\": `occludes = true` needs `range` > 0.25 m (the mask sits at d = clamp(0.1 * range, 0.25, 1.0) from the light; at range <= 0.25 it would sit at or beyond the light's reach and affect nothing)"
                    ));
                }
                // CSM keys (loop 10) are directional-only too: a point
                // light's shadow map is a fixed 1024 cubemap whose
                // cascades do not exist, so every one of the five is
                // refused here, naming the key the author wrote.
                for (key, present) in [
                    ("cascades", l.cascades.is_some()),
                    ("cascade_first_far", l.cascade_first_far.is_some()),
                    ("cascade_max_distance", l.cascade_max_distance.is_some()),
                    ("cascade_overlap", l.cascade_overlap.is_some()),
                    ("shadow_map_size", l.shadow_map_size.is_some()),
                ] {
                    if present {
                        return Err(format!(
                            "{source}: light kind \"point\": `{key}` is only valid on a directional light; point-light shadows are Bevy's fixed cubemap (no cascades, no configurable map size) — remove it"
                        ));
                    }
                }
                let Some(pos) = l.position else {
                    return Err(format!(
                        "{source}: light kind \"point\": `position` is required, e.g. position = [4.0, 8.0, 4.0]"
                    ));
                };
                // Many lights: `count` + `placement` expand this row
                // into instances; `color` / `range` / `radius` /
                // variation / `shadow_priority` ride on each.
                for inst in crate::many_lights::resolve_point(
                    source,
                    "point",
                    [pos[0].0, pos[1].0, pos[2].0],
                    l.intensity.0,
                    &l.keys,
                )? {
                    lights.push(SceneLight {
                        kind: LightKind::Point,
                        position: Some(inst.position),
                        direction: None,
                        intensity: inst.intensity,
                        shadows: false,
                        volumetric: point_volumetric,
                        cascades: None,
                        cascade_first_far: None,
                        cascade_max_distance: None,
                        cascade_overlap: None,
                        shadow_map_size: None,
                        range,
                        inner_angle: None,
                        outer_angle: None,
                        cookie: cookie.clone(),
                        extras: inst.extras,
                        name: l.name.clone(),
                        rect_size: None,
                        contact_shadows,
                        soft_shadows: if soft_point { SoftShadows::On } else { SoftShadows::Off },
                        sun_disk: None,
                    });
                }
            }
            "directional" => {
                if l.position.is_some() {
                    return Err(format!(
                        "{source}: light kind \"directional\": `position` is only valid on a point light; remove it (a directional light has no position — give `direction` instead)"
                    ));
                }
                let Some(dir) = l.direction else {
                    return Err(format!(
                        "{source}: light kind \"directional\": `direction` is required, e.g. direction = [0.2, -0.25, 0.94] (the direction the light travels)"
                    ));
                };
                let unit_dir =
                    light_direction_check(source, "directional", [dir[0].0, dir[1].0, dir[2].0])?;
                // Volumetric light (loop 9): a `VolumetricLight` needs
                // the light's shadow map (Bevy samples it to carve the
                // shafts), so `volumetric = true` without
                // `shadows = true` on the same light is a hard error,
                // not a silently shaft-less render.
                let volumetric = l.volumetric.unwrap_or(false);
                let shadows = l.shadows.unwrap_or(false);
                if volumetric && !shadows {
                    return Err(format!(
                        "{source}: light kind \"directional\": `volumetric = true` requires `shadows = true` on the same light (Bevy's VolumetricLight needs a shadow map to attenuate the shafts — without one there is nothing to carve a shaft out of)"
                    ));
                }
                if cookie.as_ref().map(|c| c.occludes).unwrap_or(false) && !volumetric {
                    return Err(format!(
                        "{source}: light kind \"directional\": `occludes = true` on [light.cookie] requires `volumetric = true` on the same light (the mask mesh exists to cut volumetric shafts; without fog there is no shaft to cut — the cookie already patterns direct light)"
                    ));
                }
                if cookie.as_ref().map(|c| c.occludes).unwrap_or(false)
                    && cookie.as_ref().map(|c| c.tiled).unwrap_or(true)
                {
                    return Err(format!(
                        "{source}: light kind \"directional\": `occludes = true` with `tiled = true` on [light.cookie]: one mask quad cannot cover a repeating pattern — set `tiled = false` (a single tile centred on `center`)"
                    ));
                }
                // CSM keys (loop 10): without `shadows = true` there is
                // no shadow map to configure, so any CSM key on a
                // shadows-off light is a hard error, not a silently
                // ignored knob. The ranges mirror
                // `CascadeShadowConfigBuilder::build`'s own asserts
                // (num > 0; min 0.1 < first far; max > min; overlap in
                // [0, 1)) — checked here so a bad value is a parse
                // error naming the rule, never a builder panic — plus
                // the engine's own rules: at most 4 cascades (Bevy
                // MAX_CASCADES_PER_LIGHT), map size a power of two in
                // 256..=8192, and with a single cascade the first far
                // bound / overlap are meaningless (Bevy ignores them:
                // one cascade spans [0.1, max]) so setting them is a
                // hard error, not a silent no-op.
                let csm_set = l.cascades.is_some()
                    || l.cascade_first_far.is_some()
                    || l.cascade_max_distance.is_some()
                    || l.cascade_overlap.is_some()
                    || l.shadow_map_size.is_some();
                if csm_set && !shadows {
                    return Err(format!(
                        "{source}: light kind \"directional\": CSM keys (`cascades`, `cascade_first_far`, `cascade_max_distance`, `cascade_overlap`, `shadow_map_size`) require `shadows = true` on the same light (without a shadow map there is nothing to configure)"
                    ));
                }
                let cascades = l.cascades;
                if let Some(n) = cascades {
                    if n == 0 || n > 4 {
                        return Err(format!(
                            "{source}: light kind \"directional\": `cascades` must be 1..=4 (Bevy MAX_CASCADES_PER_LIGHT is 4), got {n}"
                        ));
                    }
                }
                let cascade_first_far = l.cascade_first_far.map(|v| v.0);
                if let Some(f) = cascade_first_far {
                    if !f.is_finite() || f <= 0.1 {
                        return Err(format!(
                            "{source}: light kind \"directional\": `cascade_first_far` must be finite and > 0.1 (Bevy's minimum_distance), got {f}"
                        ));
                    }
                }
                let cascade_max_distance = l.cascade_max_distance.map(|v| v.0);
                if let Some(m) = cascade_max_distance {
                    if !m.is_finite() || m <= 0.1 {
                        return Err(format!(
                            "{source}: light kind \"directional\": `cascade_max_distance` must be finite and > 0.1 (Bevy's minimum_distance), got {m}"
                        ));
                    }
                }
                if cascades == Some(1)
                    && (cascade_first_far.is_some() || l.cascade_overlap.is_some())
                {
                    return Err(format!(
                        "{source}: light kind \"directional\": `cascade_first_far` / `cascade_overlap` are meaningless with `cascades = 1` (one cascade spans the whole [0.1, maximum_distance] range — Bevy ignores both); remove them"
                    ));
                }
                if let (Some(n), Some(f), Some(m)) =
                    (cascades, cascade_first_far, cascade_max_distance)
                {
                    if n > 1 && m <= f {
                        return Err(format!(
                            "{source}: light kind \"directional\": `cascade_max_distance` ({m}) must be greater than `cascade_first_far` ({f}) when `cascades` > 1 (cascade bounds are exponentially spaced from the first far bound to the maximum distance)"
                        ));
                    }
                }
                let cascade_overlap = l.cascade_overlap.map(|v| v.0);
                if let Some(o) = cascade_overlap {
                    if !o.is_finite() || !(0.0..1.0).contains(&o) {
                        return Err(format!(
                            "{source}: light kind \"directional\": `cascade_overlap` must be finite and in [0, 1), got {o}"
                        ));
                    }
                }
                let shadow_map_size = l.shadow_map_size;
                if let Some(s) = shadow_map_size {
                    if !(256..=8192).contains(&s) || !s.is_power_of_two() {
                        return Err(format!(
                            "{source}: light kind \"directional\": `shadow_map_size` must be a power of two in 256..=8192, got {s}"
                        ));
                    }
                }
                let soft_shadows = match l.soft_shadow_size {
                    None => SoftShadows::Off,
                    Some(v) => {
                        if !shadows {
                            return Err(format!(
                                "{source}: light kind \"directional\": `soft_shadow_size` requires `shadows = true` on the same light (soft shadows filter the light's shadow map; without one there is nothing to soften)"
                            ));
                        }
                        SoftShadows::Size(soft_shadow_size_check(source, v.0)?)
                    }
                };
                let sun_disk = match (l.sun_disk_angle, l.sun_disk_intensity) {
                    (None, None) => None,
                    (a, i) => Some([
                        match a {
                            None => 0.533,
                            Some(v) => sun_disk_angle_check(source, v.0)?,
                        },
                        match i {
                            None => 1.0,
                            Some(v) => sun_disk_intensity_check(source, v.0)?,
                        },
                    ]),
                };
                lights.push(SceneLight {
                    kind: LightKind::Directional,
                    position: None,
                    // Normalize at parse so every consumer can rely on a
                    // unit direction (Bevy's `from_rotation_arc` and the
                    // toon/flat key-light uniform both assume one).
                    direction: Some(unit_dir),
                    intensity: l.intensity.0,
                    shadows,
                    volumetric,
                    cascades,
                    cascade_first_far,
                    cascade_max_distance,
                    cascade_overlap,
                    shadow_map_size,
                    extras: crate::many_lights::resolve_directional(source, &l.keys)?,
                    range: None,
                    inner_angle: None,
                    outer_angle: None,
                    cookie,
                    name: l.name.clone(),
                    rect_size: None,
                    contact_shadows,
                    soft_shadows,
                    sun_disk,
                });
            }
            "rect" => {
                // WP-B3: Bevy's `RectLight`. Its component has colour,
                // intensity (lumens), range, width and height, and
                // nothing else: no shadow maps ("objects illuminated
                // by a RectLight will not cast shadows", bevy_light
                // 0.20.1 rect_light.rs), no light texture, no
                // volumetric flag (the fog raymarch loops over point
                // and spot lights only), no radius, no instancing
                // keys here. Each of those is a hard error, as is any
                // style but pbr: the toon / flat light loop walks
                // point, spot and directional lights only.
                if dto.style != "pbr" {
                    return Err(format!(
                        "{source}: light kind \"rect\" only applies to style \"pbr\" (Bevy's area-light term runs in the PBR lighting loop; the toon / flat light loop walks point, spot and directional lights only, and wire faces are unlit); this scene uses style {:?}",
                        dto.style
                    ));
                }
                for (key, present, why) in [
                    ("shadows", l.shadows.is_some(), "Bevy 0.20.1 has no rect-light shadow maps"),
                    ("volumetric", l.volumetric.is_some(), "Bevy's volumetric fog loops over point, spot and directional lights only"),
                    ("cookie", l.cookie.is_some(), "Bevy has no rect-light texture component"),
                    ("contact_shadows", l.contact_shadows.is_some(), "contact shadows are shadow terms and a rect light casts none"),
                    ("soft_shadows", l.soft_shadows.is_some(), "a rect light casts no shadows"),
                    ("inner_angle", l.inner_angle.is_some(), "cone angles are spot-light keys"),
                    ("outer_angle", l.outer_angle.is_some(), "cone angles are spot-light keys"),
                    ("cascades", l.cascades.is_some(), "a rect light has no shadow map"),
                    ("cascade_first_far", l.cascade_first_far.is_some(), "a rect light has no shadow map"),
                    ("cascade_max_distance", l.cascade_max_distance.is_some(), "a rect light has no shadow map"),
                    ("cascade_overlap", l.cascade_overlap.is_some(), "a rect light has no shadow map"),
                    ("shadow_map_size", l.shadow_map_size.is_some(), "a rect light has no shadow map"),
                ] {
                    if present {
                        return Err(format!(
                            "{source}: light kind \"rect\": `{key}` does not apply ({why}); remove it"
                        ));
                    }
                }
                if let Some(k) = l.keys.set_keys().into_iter().find(|k| *k != "color" && *k != "range") {
                    return Err(format!(
                        "{source}: light kind \"rect\": `{k}` does not apply (a rect light takes position, direction, width, height, intensity, color and range; Bevy's RectLight has no radius, and rows are not expanded with count for rect lights)"
                    ));
                }
                let Some(pos) = l.position else {
                    return Err(format!(
                        "{source}: light kind \"rect\": `position` is required (the rectangle's centre), e.g. position = [0.0, 3.0, 0.0]"
                    ));
                };
                let Some(dir) = l.direction else {
                    return Err(format!(
                        "{source}: light kind \"rect\": `direction` is required (the way the lit face points), e.g. direction = [0.0, -1.0, 0.0]"
                    ));
                };
                let p = [pos[0].0, pos[1].0, pos[2].0];
                if !p.iter().all(|v| v.is_finite()) {
                    return Err(format!(
                        "{source}: light kind \"rect\": position {p:?} must be finite"
                    ));
                }
                let unit_dir = light_direction_check(source, "rect", [dir[0].0, dir[1].0, dir[2].0])?;
                if !l.intensity.0.is_finite() || l.intensity.0 < 0.0 {
                    return Err(format!(
                        "{source}: light kind \"rect\": `intensity` must be finite and >= 0 lumens, got {}",
                        l.intensity.0
                    ));
                }
                let width = match l.width {
                    None => 1.0,
                    Some(v) => rect_size_check(source, "width", v.0)?,
                };
                let height = match l.height {
                    None => 1.0,
                    Some(v) => rect_size_check(source, "height", v.0)?,
                };
                lights.push(SceneLight {
                    kind: LightKind::Rect,
                    position: Some(p),
                    direction: Some(unit_dir),
                    intensity: l.intensity.0,
                    shadows: false,
                    volumetric: false,
                    cascades: None,
                    cascade_first_far: None,
                    cascade_max_distance: None,
                    cascade_overlap: None,
                    shadow_map_size: None,
                    extras: crate::many_lights::LightExtras {
                        color: l.keys.color.map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]),
                        range,
                        // No shadow map: keeps the point-light shadow
                        // budget from ever counting a rect light.
                        shadow_maps: false,
                        ..crate::many_lights::LightExtras::default()
                    },
                    range,
                    inner_angle: None,
                    outer_angle: None,
                    cookie: None,
                    name: l.name.clone(),
                    rect_size: Some([width, height]),
                    contact_shadows: false,
                    soft_shadows: SoftShadows::Off,
                    sun_disk: None,
                });
            }
            other => {
                return Err(format!(
                    "{source}: unknown light kind {other:?}; valid kinds: {VALID_LIGHT_KINDS}"
                ));
            }
        }
    }

    // `shadow_map_size` is a GLOBAL resource (`DirectionalLightShadowMap`):
    // two directional lights asking for different sizes cannot both be
    // honoured, so a conflict is a hard error naming both values (the
    // same value twice is fine — it is one setting, not a conflict).
    {
        let mut sizes: Vec<u32> = lights.iter().filter_map(|l| l.shadow_map_size).collect();
        sizes.sort_unstable();
        sizes.dedup();
        if sizes.len() > 1 {
            return Err(format!(
                "{source}: conflicting `shadow_map_size` values across directional lights: {} and {} (the directional shadow map size is one global resource — give one value)",
                sizes[0], sizes[1]
            ));
        }
    }

    // Environment sun override: the preset's sun IS the key light. It
    // replaces the first light's position (and scales its intensity); a
    // scene with no light at all gets a synthetic sun light so the preset
    // still lights the scene. The full rule, for every light
    // combination, is documented in docs/mechanisms.md §3.3 ("Preset
    // sun") and proved by scenes/sun-*.toml (loop 8, workstream D):
    // only the FIRST light is ever touched, and only when it is a
    // point light; a first directional light keeps its authored
    // illuminance (it has no position to override), and later lights
    // are never moved. The first light — whichever kind — still takes
    // the preset's sun color at spawn time (see setup_scene_file).
    if environment.is_some() && !lights.is_empty() {
        // Many lights: the first light IS the preset sun (moved and
        // tinted below), so an authored colour or an expanded row
        // there would be silently overridden.
        // WP-G: name the light, since with `[[include]]` the first light
        // may come from a fragment (merged order: the root file's
        // [[light]] tables first, then each include's, nested includes
        // before the fragment that includes them).
        let sun = {
            let l = &lights[0];
            let who = match &l.name {
                Some(n) => format!("[[light]] name = {n:?}"),
                None => "unnamed [[light]]".to_string(),
            };
            let at = match l.position {
                Some(p) => format!(" at [{}, {}, {}]", p[0], p[1], p[2]),
                None => String::new(),
            };
            format!(
                "the first light ({who}, kind {:?}{at}; first in merged order: the root file's [[light]] tables, then each [[include]]'s)",
                l.kind.name()
            )
        };
        if lights[0].extras.color.is_some() {
            return Err(format!(
                "{source}: {sun} takes the [environment] preset's sun colour, so its `color` would be ignored — remove it, or declare another light first"
            ));
        }
        if lights[0].kind == LightKind::Point && lights[0].extras.instance.is_some() {
            return Err(format!(
                "{source}: {sun} is the [environment] preset's sun (its position is replaced), so it cannot be a `count` row — declare a single sun light first, then the array"
            ));
        }
    }
    if let Some(env) = &environment {
        if lights.is_empty() {
            lights.push(SceneLight {
                kind: LightKind::Point,
                position: Some(env.sun_position),
                direction: None,
                intensity: 1200.0 * env.sun_intensity_scale,
                shadows: false,
                volumetric: false,
                cascades: None,
                cascade_first_far: None,
                cascade_max_distance: None,
                cascade_overlap: None,
                shadow_map_size: None,
                extras: crate::many_lights::LightExtras::default(),
                range: None,
                inner_angle: None,
                outer_angle: None,
                cookie: None,
                name: None,
                rect_size: None,
                contact_shadows: false,
                soft_shadows: SoftShadows::Off,
                sun_disk: None,
            });
        } else if lights[0].kind == LightKind::Point {
            lights[0].position = Some(env.sun_position);
            lights[0].intensity *= env.sun_intensity_scale;
        }
        // else: the first light is directional — the preset sun has no
        // position to override, and its intensity scale is a point-light
        // concept; the directional light keeps its authored illuminance.
    }

    // Many lights: resolve `[lighting]` and apply the point-light
    // shadow budget (see `many_lights::apply_shadow_budget` for the
    // ranking rule). `shadow_priority` without a budget ranks nothing.
    let mut lighting = match &dto.lighting {
        Some(t) => Some(crate::many_lights::resolve_lighting(source, t)?),
        None => None,
    };
    // WP-G: the flat ambient light. Wire is unlit (lines in their own
    // colour), so an ambient term would change nothing.
    if lighting.as_ref().is_some_and(|l| l.sets_ambient()) && dto.style == "wire" {
        return Err(format!(
            "{source}: [lighting] ambient_color / ambient_brightness do not apply to style \"wire\" (the wire look is unlit lines; there is no shading for an ambient light to brighten) — remove them or switch the scene to pbr, toon or flat"
        ));
    }
    // Cookie occlusion (item 2): the `budget` binding is hoisted
    // above the bare block below because the V5 check after the block
    // needs it (it would be out of scope otherwise).
    let budget = lighting.as_ref().and_then(|l| l.max_shadowed_point_lights);
    {
        if budget.is_none() && dto.light.iter().any(|l| l.keys.shadow_priority.is_some()) {
            return Err(format!(
                "{source}: `shadow_priority` ranks point lights for the shadow budget, but [lighting] max_shadowed_point_lights is not set (every point light keeps its shadow) — set the budget or remove shadow_priority"
            ));
        }
        let mut ranked: Vec<(i32, &mut bool)> = lights
            .iter_mut()
            .filter(|l| l.kind == LightKind::Point)
            .map(|l| (l.extras.shadow_priority, &mut l.extras.shadow_maps))
            .collect();
        // WP-H2: shadowed entity point lights join the budget after
        // every [[light]] (priority 0, entity order).
        ranked.extend(
            entity_lights
                .iter_mut()
                .filter(|a| a.light.shadows && a.light.kind == EntityLightKind::Point)
                .map(|a| (0, &mut a.shadows)),
        );
        let dropped = crate::many_lights::apply_shadow_budget(source, budget, &mut ranked)?;
        if let Some(l) = lighting.as_mut() {
            l.shadows_dropped = dropped;
        }
    }

    // Cookie occlusion (item 2): an occluding point light NEEDS its
    // shadow map — without it the mask quads have no cubemap to write
    // to and the shaft stays uncut. The budget is the only thing that
    // can take the map away (shadow_maps defaults true; the budget
    // pass is its only writer), so a dropped occluding light is a
    // hard error, not a silent degradation. The author has three
    // fixes: raise the budget, give this light a higher
    // shadow_priority, or remove occludes. (Exempting occluding
    // lights from the budget was rejected: the budget is a cap the
    // author chose, and silently exceeding it is worse than a loud
    // error.)
    for (li, light) in lights.iter().enumerate() {
        if light.kind == LightKind::Point
            && light.cookie.as_ref().map(|c| c.occludes).unwrap_or(false)
            && !light.extras.shadow_maps
        {
            return Err(format!(
                "{source}: scene light #{li} (point, occludes = true) lost its shadow map to the [lighting] shadow budget (max_shadowed_point_lights = {}) — without a shadow cubemap the mask quads cannot cut the shaft; raise the budget, give this light a higher shadow_priority, or remove occludes",
                budget.unwrap_or(0)
            ));
        }
    }

    // Spot lights always render a shadow map and the point-light
    // budget does not rank them, so an expanded spot row (`count`)
    // must stay under the same unbudgeted cap the point lights have.
    let spot_count = lights.iter().filter(|l| l.kind == LightKind::Spot).count();
    if spot_count > crate::many_lights::UNBUDGETED_SHADOW_LIMIT {
        return Err(format!(
            "{source}: {spot_count} spot lights would each render a shadow map (more than {} — spot lights always cast shadows and [lighting] max_shadowed_point_lights does not rank them); lower the spot rows' count",
            crate::many_lights::UNBUDGETED_SHADOW_LIMIT
        ));
    }

    // Light cookies are bound through Bevy's clustered-decal texture
    // array, which the shaders declare with a fixed length. Instances
    // of one expanded row share one baked cookie (one image), so the
    // cap is on distinct cookies, not on lights.
    {
        let mut distinct: Vec<*const crate::cookie::LightCookie> = lights
            .iter()
            .filter_map(|l| l.cookie.as_ref().map(std::sync::Arc::as_ptr))
            .collect();
        distinct.sort();
        distinct.dedup();
        if distinct.len() > MAX_DISTINCT_COOKIES {
            return Err(format!(
                "{source}: {} distinct light cookies, more than {MAX_DISTINCT_COOKIES} (the shaders bind cookie images through a fixed {MAX_DISTINCT_COOKIES}-slot texture array); share a cookie across a light row with count, or use fewer cookie tables",
                distinct.len()
            ));
        }
    }

    // Volumetrics (loop 9): resolve the `[volumetrics]` table and
    // cross-check it against the lights. Bevy's extract gate strips
    // the whole volumetric pass when the scene has no `VolumetricLight`
    // at all (bevy_pbr 0.20.1 `extract_volumetric_fog`: with zero
    // volumetric lights it removes `VolumetricFog` from the view and
    // `FogVolume` from the render world), so an enabled table with no
    // volumetric light would render exactly like no table — a silent
    // no-op, and the engine hard-errors those. The mirror case
    // (a `volumetric = true` light with the table absent or disabled)
    // is the same no-op from the other side and errors the same way.
    // `enabled = false` with no volumetric light is inert and legal.
    let volumetrics = match &dto.volumetrics {
        None => None,
        Some(v) => {
            let enabled = v.enabled.unwrap_or(true);
            if !enabled {
                None
            } else {
                let fwd = |name: &str, val: f32| volumetrics_nonneg(source, name, val);
                let density = fwd("density", v.density.map(|f| f.0).unwrap_or(0.1))?;
                let absorption = fwd("absorption", v.absorption.map(|f| f.0).unwrap_or(0.3))?;
                let scattering = fwd("scattering", v.scattering.map(|f| f.0).unwrap_or(0.3))?;
                let g = volumetrics_asymmetry_check(
                    source,
                    v.scattering_asymmetry.map(|f| f.0).unwrap_or(0.5),
                )?;
                let light_intensity = fwd(
                    "light_intensity",
                    v.light_intensity.map(|f| f.0).unwrap_or(1.0),
                )?;
                let ambient_intensity = fwd(
                    "ambient_intensity",
                    v.ambient_intensity.map(|f| f.0).unwrap_or(0.1),
                )?;
                let step_count = v.step_count.unwrap_or(64);
                if step_count == 0 {
                    return Err(format!(
                        "{source}: [volumetrics] step_count must be >= 1, got 0"
                    ));
                }
                let jitter = match v.jitter.map(|f| f.0) {
                    None => 0.0,
                    Some(j) if j.is_finite() && j > 0.0 && j <= 1.0 => j,
                    Some(j) if j == 0.0 => {
                        return Err(format!(
                            "{source}: [volumetrics] jitter = 0 is the default (no dither) and would change nothing; remove it, or give a value in (0, 1]"
                        ));
                    }
                    Some(j) => {
                        return Err(format!(
                            "{source}: [volumetrics] jitter = {j} is out of range: it is a fraction of one march step, in (0, 1]"
                        ));
                    }
                };
                let center = v
                    .center
                    .map(|c| [c[0].0, c[1].0, c[2].0])
                    .unwrap_or([0.0, 2.0, 0.0]);
                if center.iter().any(|c| !c.is_finite()) {
                    return Err(format!(
                        "{source}: [volumetrics] center must be finite [x, y, z], got {center:?}"
                    ));
                }
                let size = v
                    .size
                    .map(|s| [s[0].0, s[1].0, s[2].0])
                    .unwrap_or([30.0, 8.0, 30.0]);
                if size.iter().any(|s| !s.is_finite() || *s <= 0.0) {
                    return Err(format!(
                        "{source}: [volumetrics] size must be finite and > 0 on every side (a zero/negative side is a degenerate box), got {size:?}"
                    ));
                }
                Some(Volumetrics {
                    density,
                    color: v.color.unwrap_or([255, 255, 255]),
                    absorption,
                    scattering,
                    scattering_asymmetry: g,
                    light_tint: v.light_tint.unwrap_or([255, 255, 255]),
                    light_intensity,
                    ambient_color: v.ambient_color.unwrap_or([255, 255, 255]),
                    ambient_intensity,
                    step_count,
                    jitter,
                    center,
                    size,
                    density_noise: match &v.density_noise {
                        Some(d) => Some(crate::fog_noise::resolve(source, d)?),
                        None => None,
                    },
                    volumes: resolve_fog_boxes(source, v.volumes.as_deref().unwrap_or(&[]))?,
                })
            }
        }
    };
    // `[volumetrics] enabled = false` is the documented off switch for
    // the whole effect (WP-G): it also switches off `volumetric = true`
    // on the lights, so a shared light fragment that marks its lights
    // volumetric can be included by a scene that turns the fog off.
    // Not silent: the author wrote the off switch. The lights then get
    // no `VolumetricLight` — byte-identical to the scene without the
    // markers. Only an ABSENT table next to a marker is still refused.
    let volumetrics_switched_off = dto
        .volumetrics
        .as_ref()
        .is_some_and(|v| v.enabled == Some(false));
    if volumetrics_switched_off {
        for l in lights.iter_mut() {
            l.volumetric = false;
        }
    }
    let has_volumetric_light = lights.iter().any(|l| l.volumetric);
    match (&volumetrics, has_volumetric_light) {
        (Some(_), false) => {
            return Err(format!(
                "{source}: [volumetrics] is enabled but no light has `volumetric = true` (no directional light, no point light, no spot light) — Bevy strips the volumetric pass entirely with no volumetric light, so the table would change nothing; add `volumetric = true` to a point or spot light, or (with `shadows = true`) to a directional light, or remove the table"
            ));
        }
        (None, true) => {
            return Err(format!(
                "{source}: a light (directional, point or spot) has `volumetric = true` but there is no [volumetrics] table — the marker does nothing without the volume, so it would be a silent no-op; add a [volumetrics] table (or `[volumetrics] enabled = false` to switch the markers off explicitly), or remove `volumetric = true`"
            ));
        }
        _ => {}
    }
    // Bevy 0.20.1 applies the Henyey-Greenstein phase only to
    // directional lights (point/spot inscattering is isotropic), so an
    // authored `scattering_asymmetry` with no volumetric directional
    // light would be a silent no-op.
    if let Some(v) = &dto.volumetrics {
        if volumetrics.is_some()
            && v.scattering_asymmetry.is_some()
            && !lights
                .iter()
                .any(|l| l.volumetric && l.kind == LightKind::Directional)
        {
            return Err(format!(
                "{source}: [volumetrics] scattering_asymmetry only shapes directional-light shafts (Bevy's point/spot-light fog scattering is isotropic) and no directional light has `volumetric = true` — remove it"
            ));
        }
    }

    // Cookie occlusion (item 2): a directional mask quad covers one
    // tile. The fog box, projected onto the quad plane along the light,
    // must fit inside that tile — otherwise fog outside the tile would
    // glow full-bright while the floor there is dark (the cookie is 0
    // outside an untiled tile). The projection preserves the light-local
    // (x, y) (the ray is parallel to the light axis in that frame), so
    // the check is over the eight fog-box corners in the light frame.
    // The placement itself (quad centre) is computed by the same
    // helper the spawn code calls (cookie.rs), so the two cannot drift.
    if let Some(fog) = &volumetrics {
        for (li, light) in lights.iter().enumerate() {
            if light.kind != LightKind::Directional {
                continue;
            }
            let Some(c) = light.cookie.as_ref() else {
                continue;
            };
            if !c.occludes {
                continue;
            }
            let (required, _) = crate::cookie::directional_occlusion_placement(
                c,
                light.direction.expect("directional light always has a direction"),
                fog.center,
                fog.size,
            );
            if required[0] > c.size[0] || required[1] > c.size[1] {
                return Err(format!(
                    "{source}: scene light #{li} (directional, occludes = true): the cookie tile [{}, {}] does not cover the [volumetrics] box as seen along the light (needs at least [{:.2}, {:.2}]) — fog outside the tile would glow unpatterned while the floor there is dark; enlarge `size` or shrink the fog box",
                    c.size[0], c.size[1], required[0], required[1]
                ));
            }
        }
    }

    let mut entity_names: Vec<&str> = entities.iter().map(|e| e.name.as_str()).collect();
    entity_names.extend(model_entities.iter().map(|m| m.name.as_str()));
    // Heightmaps are track targets too (they carry a TimelineTarget
    // at spawn, so a translation/rotation track can move a terrain).
    entity_names.extend(heightmaps.iter().map(|h| h.name.as_str()));

    // `fps` (frames to seconds for the knobs written in seconds; the
    // track noise rate is one of them).
    let fps = resolve_fps(dto.fps, source)?;
    // `[[camera]]` (static knobs; the animated ones bind after the
    // param tracks resolve, in `finish_cameras`).
    let (mut cameras, camera_sensor_explicit) = resolve_cameras(&dto.camera, source)?;
    let named_cameras: Vec<String> = cameras.iter().filter_map(|c| c.name.clone()).collect();
    let camera_list = || -> String {
        if named_cameras.is_empty() { "(none)".to_string() } else { named_cameras.join(", ") }
    };

    // Tracks.
    let mut tracks = Vec::with_capacity(dto.track.len());
    for t in &dto.track {
        let kind = match t.kind.as_str() {
            "translation" => TrackKind::Translation,
            "rotation_euler" => TrackKind::RotationEuler,
            "scalar" => TrackKind::Scalar,
            "camera_position" => TrackKind::CameraPosition,
            "camera_look_at" => TrackKind::CameraLookAt,
            "param" => TrackKind::Param,
            other => {
                return Err(format!(
                    "{source}: track {:?}: unknown kind {other:?}; valid kinds: {VALID_TRACK_KINDS}",
                    t.name.as_deref().unwrap_or(&t.target)
                ));
            }
        };
        // Target validation: camera tracks must target "camera";
        // translation/rotation target an entity by name; scalar targets
        // "key_light" (light intensity) or "camera" (fov).
        match kind {
            TrackKind::CameraPosition | TrackKind::CameraLookAt if named_cameras.is_empty() => {
                if t.target != "camera" {
                    return Err(format!(
                        "{source}: track {:?} (kind {:?}): camera tracks must have target = \"camera\", got {:?}{}",
                        t.name.as_deref().unwrap_or(""),
                        t.kind,
                        t.target,
                        if t.target.starts_with("camera.") {
                            " (target = \"camera.<name>\" addresses a named camera, and this scene declares none — add [[camera]] name = ...)"
                        } else {
                            ""
                        }
                    ));
                }
            }
            // Named cameras: a camera track names its camera.
            TrackKind::CameraPosition | TrackKind::CameraLookAt => {
                let cam = t.target.strip_prefix("camera.");
                if !cam.is_some_and(|c| named_cameras.iter().any(|n| n == c)) {
                    return Err(format!(
                        "{source}: track {:?} (kind {:?}): target {:?} is not a camera in this scene — this scene declares named cameras, so a camera track targets \"camera.<name>\"; cameras: {}",
                        t.name.as_deref().unwrap_or(""),
                        t.kind,
                        t.target,
                        camera_list()
                    ));
                }
            }
            TrackKind::Translation | TrackKind::RotationEuler => {
                if !entity_names.contains(&t.target.as_str()) {
                    return Err(format!(
                        "{source}: track {:?} (kind {:?}): target {:?} is not an entity in this scene; entities: {}",
                        t.name.as_deref().unwrap_or(""),
                        t.kind,
                        t.target,
                        if entity_names.is_empty() {
                            "(none)".to_string()
                        } else {
                            entity_names.join(", ")
                        }
                    ));
                }
                // The particle system owns its particles' transforms
                // (`animate_particles` sets them from the frame index
                // every frame) — a translation/rotation track on a
                // particle would be overwritten before it is ever
                // rendered, so it is a hard error naming the rule,
                // not a silent no-op. Emitters are static in this
                // round: shape the swarm with the [entity.particles]
                // knobs (speed, height, area) instead.
                if particle_names.iter().any(|n| n == &t.target) {
                    return Err(format!(
                        "{source}: track {:?} (kind {:?}): target {:?} is a particle — the particle system owns particle transforms (they are a pure function of the frame index), so a track on one would be overwritten before it is ever rendered; emitters are static in this round, shape the swarm with the [entity.particles] knobs instead",
                        t.name.as_deref().unwrap_or(""),
                        t.kind,
                        t.target
                    ));
                }
                // Physics owns its bodies' transforms the same way:
                // the solver writes them back every step, so a
                // timeline track on a physics entity would be
                // overwritten before it is ever rendered. (Kinematic
                // bodies driven by input/tracks are a later loop's
                // gameplay-logic job, not a timeline job.)
                if physics_names.iter().any(|n| n == &t.target) {
                    return Err(format!(
                        "{source}: track {:?} (kind {:?}): target {:?} is a physics body — the physics solver owns body transforms (it writes them back every step), so a track on one would be overwritten before it is ever rendered; drive the body with its [entity.rigid-body] velocity / gravity_scale instead",
                        t.name.as_deref().unwrap_or(""),
                        t.kind,
                        t.target
                    ));
                }
            }
            // Param addresses are resolved after the timeline is built
            // (they need the lights, entities and scene tables):
            // `params::resolve_param_tracks` below.
            TrackKind::Param => {}
            TrackKind::Scalar => {
                if t.target == "camera" && !named_cameras.is_empty() {
                    return Err(format!(
                        "{source}: track {:?} (kind \"scalar\"): target \"camera\" is ambiguous — this scene declares named cameras ({}); animate one camera's fov with kind = \"param\", target = \"camera.<name>.fov\"",
                        t.name.as_deref().unwrap_or(""),
                        camera_list()
                    ));
                }
                if t.target != "key_light" && t.target != "camera" {
                    return Err(format!(
                        "{source}: track {:?} (kind \"scalar\"): target {:?} is not valid; scalar tracks target \"key_light\" (light intensity) or \"camera\" (fov)",
                        t.name.as_deref().unwrap_or(""),
                        t.target
                    ));
                }
            }
        }
        if t.keyframes.is_empty() {
            return Err(format!(
                "{source}: track {:?} (target {:?}): no keyframes; a track needs at least one [[track.keyframes]] entry",
                t.name.as_deref().unwrap_or(""),
                t.target
            ));
        }
        let mut keyframes = Vec::with_capacity(t.keyframes.len());
        for k in &t.keyframes {
            let easing = resolve_easing(
                &k.easing,
                &format!(
                    "{source}: track {:?} keyframe at frame {}",
                    t.name.as_deref().unwrap_or(""),
                    k.frame
                ),
            )?;
            // The value variant must match the kind. `param` values
            // are coerced per address type in `params` (a number, an
            // [x, y, z] / [r, g, b] array or a bool, as the address
            // requires); every other kind refuses a bool here.
            if let ValueDto::Bool(b) = k.value {
                if kind != TrackKind::Param {
                    return Err(format!(
                        "{source}: track {:?} (kind {:?}) keyframe at frame {}: value {b} is a bool, but this kind needs {}",
                        t.name.as_deref().unwrap_or(""),
                        t.kind,
                        k.frame,
                        if kind == TrackKind::Scalar { "a single number" } else { "a [x, y, z] array" }
                    ));
                }
            }
            let value = match (kind, k.value) {
                (TrackKind::Param, ValueDto::Vec3(v)) => {
                    TrackValue::Vec3(Vec3::new(v[0].0, v[1].0, v[2].0))
                }
                (TrackKind::Param, ValueDto::Scalar(v)) => TrackValue::Scalar(v.0),
                (_, ValueDto::Bool(b)) => TrackValue::Bool(b),
                (
                    TrackKind::Translation
                    | TrackKind::RotationEuler
                    | TrackKind::CameraPosition
                    | TrackKind::CameraLookAt,
                    ValueDto::Vec3(v),
                ) => TrackValue::Vec3(Vec3::new(v[0].0, v[1].0, v[2].0)),
                (TrackKind::Scalar, ValueDto::Scalar(v)) => TrackValue::Scalar(v.0),
                (
                    TrackKind::Translation
                    | TrackKind::RotationEuler
                    | TrackKind::CameraPosition
                    | TrackKind::CameraLookAt,
                    ValueDto::Scalar(v),
                ) => {
                    return Err(format!(
                        "{source}: track {:?} (kind {:?}) keyframe at frame {}: value {} is a scalar, but this kind needs a [x, y, z] array",
                        t.name.as_deref().unwrap_or(""),
                        t.kind,
                        k.frame,
                        v.0
                    ));
                }
                (TrackKind::Scalar, ValueDto::Vec3(v)) => {
                    return Err(format!(
                        "{source}: track {:?} (kind \"scalar\") keyframe at frame {}: value {:?} is a [x, y, z] array, but scalar tracks need a single number",
                        t.name.as_deref().unwrap_or(""),
                        k.frame,
                        [v[0].0, v[1].0, v[2].0]
                    ));
                }
            };
            keyframes.push(Keyframe {
                frame: k.frame,
                value,
                easing,
            });
        }
        let name = t
            .name
            .clone()
            .unwrap_or_else(|| format!("{}_{}", t.target, t.kind));
        if tracks.iter().any(|x: &Track| x.name == name) {
            return Err(format!("{source}: duplicate track name {name:?}"));
        }
        let interpolation = match t.interpolation.as_deref() {
            None | Some("linear") => Interpolation::Linear,
            Some("catmull_rom") => Interpolation::CatmullRom,
            Some(other) => {
                return Err(format!(
                    "{source}: track {name:?}: unknown interpolation {other:?}; valid interpolations: {VALID_INTERPOLATIONS}"
                ));
            }
        };
        let vector = match kind {
            TrackKind::Param => None,
            TrackKind::Scalar => Some(false),
            _ => Some(true),
        };
        let noise = resolve_track_noise(t, vector, fps, &format!("{source}: track {name:?}"))?;
        let mut track = Track::new(&name, kind, &t.target, keyframes);
        track.noise = noise;
        // A param track's values are only coerced to their final
        // type (e.g. a uniform scale number -> [s, s, s]) in `params`,
        // which builds its spline there; every other kind builds it now.
        let track = if kind == TrackKind::Param {
            Track {
                interpolation,
                ..track
            }
        } else {
            track
                .with_interpolation(interpolation)
                .map_err(|e| format!("{source}: track {name:?} (kind {:?}): {e}", t.kind))?
        };
        tracks.push(track);
    }

    // Cuts: the named camera must be an existing camera_position track
    // (legacy), or a declared [[camera]] name (named cameras).
    let camera_tracks: Vec<&str> = tracks
        .iter()
        .filter(|t| t.kind == TrackKind::CameraPosition)
        .map(|t| t.name.as_str())
        .collect();
    let mut cuts = Vec::with_capacity(dto.cut.len());
    for c in &dto.cut {
        if !named_cameras.is_empty() {
            if !named_cameras.contains(&c.camera) {
                return Err(format!(
                    "{source}: cut at frame {}: camera {:?} is not a [[camera]] in this scene — with named cameras a cut names a camera (not a camera_position track); cameras: {}",
                    c.frame,
                    c.camera,
                    camera_list()
                ));
            }
            cuts.push(Cut::new(c.frame, &c.camera));
            continue;
        }
        if !camera_tracks.contains(&c.camera.as_str()) {
            return Err(format!(
                "{source}: cut at frame {}: camera {:?} is not a camera_position track in this scene; camera tracks: {}",
                c.frame,
                c.camera,
                if camera_tracks.is_empty() {
                    "(none)".to_string()
                } else {
                    camera_tracks.join(", ")
                }
            ));
        }
        cuts.push(Cut::new(c.frame, &c.camera));
    }

    let mut timeline = Timeline::new(dto.duration_frames, tracks, cuts);
    timeline.cameras = named_cameras.clone();
    // `duration_frames` is read here (via `Timeline::out_of_range_frame`):
    // a cut or keyframe no rendered frame can reach is dead authoring, not
    // a silent no-op — reject it naming the bad frame and the duration.
    // All shipped scenes pass (last keyframe at duration-1, cuts below
    // duration); a keyframe exactly at duration_frames is still allowed,
    // because it shapes the interpolation of earlier frames.
    if let Some((frame, what)) = timeline.out_of_range_frame() {
        return Err(format!(
            "{source}: {what} at frame {frame} is outside duration_frames {} (this scene renders frames 0..{})",
            timeline.duration_frames,
            timeline.duration_frames - 1
        ));
    }
    // Loop 8: a track that can never take effect is dead authoring, not
    // a valid scene — reject it naming the track and the rule (the same
    // hard-error idiom as the out-of-range check above). The runtime
    // (`timeline::apply_timeline`) wires every surviving track up, so a
    // track that passes validation always takes effect when its value
    // differs from the scene default.
    validate_tracks_effective(&timeline, &lights, source)?;
    // WP-B3: shadows, skybox, atmosphere (see `lights_sky`).
    let shadows = resolve_shadows(dto.shadows.as_ref(), &dto.style, &lights, source)?;
    for (li, l) in lights.iter().enumerate() {
        // Point soft shadows filter the light's shadow cubemap; the
        // shadow budget may have taken it away.
        if l.kind == LightKind::Point && l.soft_shadows == SoftShadows::On && !l.extras.shadow_maps {
            return Err(format!(
                "{source}: scene light #{li} (point, soft_shadows = true) lost its shadow map to the [lighting] shadow budget, so there is no shadow to soften — raise max_shadowed_point_lights, give it a higher shadow_priority, or remove soft_shadows"
            ));
        }
    }
    let skybox = resolve_skybox(dto.skybox.as_ref(), &dto.style, base_dir, source)?;
    let atmosphere = resolve_atmosphere(dto.atmosphere.as_ref(), &dto.style, &lights, source)?;
    check_sky_sources(
        source,
        environment.is_some(),
        sky.is_some(),
        skybox.is_some(),
        atmosphere.is_some(),
    )?;
    // WP-D1 `[entity.reflector]` tables (before the param tracks, which
    // check `entity.<name>.reflector.*` addresses against them).
    let mut reflectors = resolve_reflectors(&ReflectorCtx {
        source,
        style: &dto.style,
        entity_dtos: &dto.entity,
        entities: &entities,
        plain_shape_names: &plain_shape_names,
        cameras: &cameras,
        sim_emitters: &sim_emitters,
        ssr: reflections.ssr,
        volumetrics: volumetrics.is_some(),
        volumetrics_switched_off,
        blur_tracks: timeline
            .tracks
            .iter()
            .filter_map(|t| {
                t.target
                    .strip_prefix("entity.")
                    .and_then(|r| r.strip_suffix(".reflector.blur"))
                    .map(str::to_string)
            })
            .collect(),
    })?;
    // WP-B4 `[transparency]` and the alpha-mode rules (see
    // `transparency`).
    let transparency = resolve_transparency(dto.transparency.as_ref(), source)?;
    check_transparency(
        &transparency,
        &TransparencyCtx {
            source,
            style: &dto.style,
            materials: entities
                .iter()
                .map(|e| (e.name.as_str(), &e.material))
                .chain(heightmaps.iter().map(|h| (h.name.as_str(), &h.material)))
                .collect(),
            sim_emitters: &sim_emitters,
            msaa: aa.msaa,
            msaa_forced_off: if ao.enabled {
                Some("[ao]")
            } else if reflections.ssr {
                Some("[reflections] ssr")
            } else {
                None
            },
            reflector_entities: reflectors.iter().map(|r| r.entity.as_str()).collect(),
            any_transmission: entities.iter().any(|e| e.material.needs_transmission_pass())
                || water.as_ref().is_some_and(|w| w.transmission > 0.0)
                || model_entities.iter().any(|m| m.model.has_transmission),
        },
    )?;
    // WP-C1 / C2: `[[probe]]` (see `probes`).
    let mut history_tables: Vec<&'static str> = Vec::new();
    if dto.physics.is_some() {
        history_tables.push("[physics]");
    }
    if dto.gameplay.is_some() {
        history_tables.push("[gameplay]");
    }
    if dto.hud.is_some() {
        history_tables.push("[hud]");
    }
    if dto.input.is_some() {
        history_tables.push("[input]");
    }
    if dto.character.is_some() {
        history_tables.push("[character]");
    }
    if !dto.behaviour.is_empty() {
        history_tables.push("[[behaviour]]");
    }
    let probes = resolve_probes(
        &dto.probe,
        &ProbeContext {
            source,
            style: &dto.style,
            base_dir,
            duration: dto.duration_frames,
            legacy_reflection_probe: reflections.probe.is_some(),
            history_tables,
        },
    )?;
    // Generic `kind = "param"` tracks: all checks live in `params`.
    let params = crate::scene_file::params::resolve_param_tracks(
        &mut timeline.tracks,
        &crate::scene_file::params::ParamContext {
            source,
            style: &dto.style,
            duration: dto.duration_frames,
            entities: &entities,
            models: &model_entities,
            heightmaps: &heightmaps,
            particle_names: &particle_names,
            physics_names: &physics_names,
            character_names: &character_names,
            light_dtos: &dto.light,
            lights: &lights,
            post: &post,
            dof: &dof,
            ao: &ao,
            motion_blur: &motion_blur,
            aa: &aa,
            environment: environment.as_ref(),
            gi: gi.is_some(),
            lighting_ambient: lighting
                .as_ref()
                .map(|l| (l.ambient_color.is_some(), l.ambient_brightness.is_some()))
                .unwrap_or((false, false)),
            volumetrics: volumetrics.as_ref(),
            behaviour_set_track_value: set_track_value_targets(&dto.behaviour),
            cameras: &cameras,
            named_cameras: !named_cameras.is_empty(),
            shadows: &shadows,
            skybox: skybox.as_ref(),
            atmosphere: atmosphere.as_ref(),
            reflectors: &reflectors,
            probes: &probes,
        },
    )?;
    // WP-I1: a model whose colour / roughness / metalness a track writes
    // has its materials copied (the track's targets) even without a
    // static override (applied below, once `entity_names` is gone).
    let animated_models: Vec<String> = model_entities
        .iter()
        .filter(|m| {
            params.iter().any(|b| {
                matches!(&b.target, crate::scene_file::params::ParamTarget::Entity(n) if *n == m.name)
                    && matches!(
                        b.prop,
                        crate::scene_file::params::ParamProp::EntityColor
                            | crate::scene_file::params::ParamProp::MatRoughness
                            | crate::scene_file::params::ParamProp::MatMetalness
                    )
            })
        })
        .map(|m| m.name.clone())
        .collect();
    // A reflector whose StandardMaterial is animated refreshes the
    // extended material's base from it every frame.
    for r in reflectors.iter_mut() {
        r.material_animated = params.iter().any(|b| {
            matches!(&b.target, crate::scene_file::params::ParamTarget::Entity(n) if *n == r.entity)
                && matches!(
                    b.prop,
                    crate::scene_file::params::ParamProp::EntityColor
                        | crate::scene_file::params::ParamProp::MatRoughness
                        | crate::scene_file::params::ParamProp::MatMetalness
                        | crate::scene_file::params::ParamProp::MatIor
                        | crate::scene_file::params::ParamProp::MatThickness
                        | crate::scene_file::params::ParamProp::MatClearcoat
                        | crate::scene_file::params::ParamProp::MatClearcoatRoughness
                        | crate::scene_file::params::ParamProp::MatAnisotropyStrength
                        | crate::scene_file::params::ParamProp::MatAnisotropyRotation
                        | crate::scene_file::params::ParamProp::MatEmissive
                        | crate::scene_file::params::ParamProp::MatEmissiveExposureWeight
                        | crate::scene_file::params::ParamProp::MatReflectance
                        | crate::scene_file::params::ParamProp::MatSpecularTint
                )
        });
    }
    // WP9: the toon / flat light model. An animated light colour /
    // position / direction / range / radius / cone also needs the
    // light loop (the key-light path fixes its one direction at spawn).
    if loop_style && light_loop_reason.is_none() {
        if let Some(b) = params.iter().find(|b| {
            matches!(b.target, crate::scene_file::params::ParamTarget::Light { .. })
                && b.prop != crate::scene_file::params::ParamProp::LightIntensity
        }) {
            light_loop_reason = Some(format!("track {:?} animates {}", b.track, b.address));
        }
    }
    // WP-B1 camera exposure: Bevy's `Exposure` scales light radiance
    // (`view.exposure`). PBR applies it everywhere; the toon / flat
    // key-light path never reads it (its key light is a material
    // uniform), only their scene light loop does — so a camera
    // exposure switches the loop on, like a spot light. Wire faces
    // are unlit: an exposure there would silently do nothing.
    let exposure_reason = cameras
        .iter()
        .find(|c| c.ev100.is_some() || c.aperture_f_stops.is_some() || c.shutter_speed_s.is_some() || c.sensitivity_iso.is_some())
        .map(|c| match &c.name {
            Some(n) => format!("[[camera]] {n:?} sets an exposure"),
            None => "[[camera]] sets an exposure".to_string(),
        })
        .or_else(|| {
            use crate::scene_file::params::ParamProp as PP;
            params
                .iter()
                .find(|b| matches!(b.prop, PP::CameraEv100 | PP::CameraApertureFStops | PP::CameraShutterSpeedS | PP::CameraSensitivityIso))
                .map(|b| format!("track {:?} animates {}", b.track, b.address))
        });
    if let Some(reason) = &exposure_reason {
        if dto.style == "wire" {
            return Err(format!(
                "{source}: {reason}, but style \"wire\" is unlit (no light radiance for the exposure to scale) — remove the exposure keys, or use pbr, toon or flat"
            ));
        }
        if loop_style && light_loop_reason.is_none() {
            light_loop_reason = Some(reason.clone());
        }
    }
    style_params.light_loop = loop_style
        && match (lights_knob, &light_loop_reason) {
            (Some(LightsKnob::Key), Some(reason)) => {
                return Err(format!(
                    "{source}: [style-params] lights = \"key\" shades {} from the single key-light direction, but {reason}, which only the scene light loop renders — set lights = \"scene\" (or remove the key), or remove the light feature",
                    dto.style
                ));
            }
            (Some(LightsKnob::Key), None) => false,
            (Some(LightsKnob::Scene), _) => true,
            (None, reason) => reason.is_some(),
        };
    // B3: in toon the light loop quantises the SUMMED light into cel
    // bands, so a soft penumbra (PCSS) or a different PCF kernel ends
    // up as the same hard band step (verified: 53 changed pixels in a
    // 640x360 frame). The key-light path mixes the shadow factor into
    // the shadow colour directly and keeps the gradient, so the keys
    // work there; under the loop they are refused.
    if dto.style == "toon" && style_params.light_loop {
        let soft = lights.iter().any(|l| l.soft_shadows != SoftShadows::Off);
        if soft || shadows.filter.is_some() {
            let what = if soft { "soft shadows (`soft_shadows` / `soft_shadow_size`)" } else { "[shadows] filter" };
            return Err(format!(
                "{source}: {what} have no visible effect in style \"toon\" when the scene light loop is on ({}): the loop quantises the summed light into cel bands, so the penumbra collapses into the same hard band edge — remove the key, or drop the light-loop feature so toon uses its key-light path (where the shadow gradient is kept)",
                light_loop_reason.as_deref().unwrap_or("[style-params] lights = \"scene\"")
            ));
        }
    }
    // B3: the atmosphere environment map is rendered from the camera's
    // position and filtered one frame late (ATMOSPHERE_ENV_LAG), so a
    // moving or cutting camera would break shard == full. (Light and
    // ground_albedo tracks are refused in params.rs.)
    if atmosphere.as_ref().is_some_and(|a| a.environment.is_some()) {
        let moving = dto.track.iter().find(|t| t.kind == "camera_position").map(|t| format!("track {:?} moves the camera", t.name.as_deref().unwrap_or(&t.target)));
        let cutting = (dto.camera.len() > 1 || !dto.cut.is_empty()).then(|| "the scene has several cameras / [[cut]]s".to_string());
        if let Some(why) = moving.or(cutting) {
            return Err(format!(
                "{source}: [atmosphere] environment_light = true, but {why}: {ATMOSPHERE_ENV_LAG}"
            ));
        }
    }
    finish_cameras(
        &mut cameras,
        &camera_sensor_explicit,
        &timeline,
        &params,
        &CameraChecks {
            source,
            dof: &dof,
            dof_sensor_explicit,
            dof_aperture_explicit,
            ao: &ao,
            ssr: reflections.ssr,
            decals: decals.len(),
        },
    )?;

    // Loop 12 (Team 1): input / behaviours / zones / state / seed.
    // All references are checked here, at parse time, against the
    // resolved entity / track / template name sets — nothing in this
    // block can fail at runtime with an unknown name.
    let mut state_values: BTreeMap<String, f32> = BTreeMap::new();
    if let Some(state) = &dto.state {
        for (k, v) in &state.values {
            if k.is_empty() {
                return Err(format!(
                    "{source}: [state] values has an empty key — state names must be non-empty"
                ));
            }
            if !v.0.is_finite() {
                return Err(format!(
                    "{source}: [state] value {k:?} must be finite, got {}",
                    v.0
                ));
            }
            state_values.insert(k.clone(), v.0);
        }
    }
    let state_names: Vec<&str> = state_values.keys().map(|s| s.as_str()).collect();
    // A "single" entity is a `[[entity]]` with count = 1: the only
    // entities with one transform for input motion / zone tests to
    // drive. (All resolved entities — shapes, models, heightmaps —
    // come from `dto.entity`, so this covers every kind.)
    let entity_single = |name: &str| {
        dto.entity
            .iter()
            .any(|e| e.name == name && e.count == 1)
    };
    let input = match &dto.input {
        None => None,
        Some(i) => Some(resolve_input(
            i,
            dto.duration_frames,
            &entity_names,
            &entity_single,
            source,
        )?),
    };
    // Loop 13 (wave): the kinematic character controller, resolved
    // after input (it defaults its player to the input player) and
    // after entities + timeline (it cross-checks both).
    let jump_ticks_explicit = dto
        .input
        .as_ref()
        .and_then(|i| i.jump_ticks)
        .is_some();
    let character = resolve_character(
        dto.character.as_ref(),
        input.as_ref(),
        jump_ticks_explicit,
        &entities,
        &timeline,
        &entity_names,
        &entity_single,
        source,
    )?;
    let input_axes: Vec<String> = input
        .as_ref()
        .map(|i| i.axes.clone())
        .unwrap_or_default();
    let player = input.as_ref().and_then(|i| i.player.as_deref());
    let zones = resolve_zones(&dto.zone, &entity_names, &entity_single, player, source)?;
    let zone_names: Vec<&str> = zones.iter().map(|z| z.name.as_str()).collect();
    let track_names: Vec<&str> = timeline
        .tracks
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    let track_is_scalar =
        |name: &str| timeline.tracks.iter().any(|t| {
            t.name == name && t.kind == TrackKind::Scalar
        });
    // Runtime spawn templates (shape templates with size + color,
    // no material). The `spawn` validation below accepts exactly
    // these names — a kit/model/particle/heightmap template, or a
    // shape template missing size/color or carrying a material, is
    // rejected there with the rule.
    let spawn_templates = build_spawn_templates(&dto.template, source)?;
    let template_names: Vec<&str> = spawn_templates
        .keys()
        .map(|s| s.as_str())
        .collect();
    let behaviours = resolve_behaviours(
        &dto.behaviour,
        &state_names,
        &zone_names,
        &track_names,
        &track_is_scalar,
        &template_names,
        &entity_names,
        &input_axes,
        dto.seed,
        source,
    )?;
    // Loop 12 animation + IK: resolved after entities, models and
    // tracks exist, because they cross-check against all three
    // (animation targets must be models; IK joints/targets must be
    // entities; tracks on non-root IK joints are hard errors).
    let mut animations = resolve_animations(
        &dto.animation,
        &model_entities,
        &legacy_animated,
        dto.duration_frames,
        source,
    )?;
    // WP-E: clip tracks fold into their entries; the character plan
    // collects pose tracks, rest-pose resets and node attachments.
    bind_clip_tracks(&mut animations, &dto.animation, &params, &timeline, fps, dto.duration_frames, source)?;
    let rig = build_character_plan(
        &model_entities,
        &entities,
        &bone_parented,
        &animations,
        &params,
        &timeline,
        source,
    )?;
    let ik = resolve_ik(&dto.ik, &entities, &timeline, source)?;
    // WP-J1: spring chains, after the pose drivers they ride on.
    let mut rig = rig;
    let spring_block = [
        (dto.physics.is_some(), "[physics]"),
        (dto.gameplay.is_some(), "[gameplay]"),
        (!dto.behaviour.is_empty(), "[[behaviour]]"),
        (dto.character.is_some(), "[character]"),
    ]
    .iter()
    .find(|(on, _)| *on)
    .map(|(_, t)| *t);
    rig.springs = resolve_springs(&dto.spring, &model_entities, &entities, &params, &ik, spring_block, source)?;
    add_spring_models(&mut rig);
    // Audio (loop 12, Team 4): resolve the `[audio]` table. Needs
    // the entity/model names (trigger sources) and the duration
    // (trigger ticks), both built above.
    let audio = resolve_audio(dto.audio, source, dto.duration_frames, &entities, &model_entities)?;
    // Loop 12 (ui-state): resolve `[gameplay]` + `[hud]` last — they
    // cross-reference the expanded entity names (kits expanded to
    // name#i above) and the health map, so they must resolve after
    // the entity loop, not before it.
    let entity_names: HashSet<String> = entities.iter().map(|e| e.name.clone()).collect();
    let health_entities: HashSet<String> = entities
        .iter()
        .filter(|e| e.gameplay_health.is_some())
        .map(|e| e.name.clone())
        .collect();
    let gameplay = match &dto.gameplay {
        None => None,
        Some(g) => Some(resolve_gameplay(
            g,
            &entity_names,
            &health_entities,
            dto.duration_frames,
            source,
        )?),
    };
    let hud = match &dto.hud {
        None => None,
        Some(h) => resolve_hud(h, &entity_names, &health_entities, source)?,
    };

    // Simulated emitters: resolve `follow` (the entity's translation
    // track + static position — a pure function of the frame, so the
    // emitter path is too) and the sub-emitter links.
    for em in sim_emitters.iter_mut() {
        let Some(target) = em.follow_name.clone() else {
            continue;
        };
        let Some(ent) = entities.iter().find(|x| x.name == target) else {
            return Err(format!(
                "{source}: entity {:?} [entity.emitter] follow = {target:?}: not a shape entity in this scene (follow needs a plain shape entity, whose path is its position + translation track)",
                em.name
            ));
        };
        if ent.rigid_body.is_some() || physics_names.iter().any(|n| *n == target) {
            return Err(format!(
                "{source}: entity {:?} [entity.emitter] follow = {target:?}: the target is physics-driven; follow reads the timeline path (a pure function of the frame), which a solver-owned body does not have",
                em.name
            ));
        }
        let track = timeline
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Translation && t.target == target)
            .cloned();
        // WP8: the full world transform (target + ancestors) is needed
        // when the emitter follows rotation / scale, uses local space,
        // or follows a child (whose own transform is parent-relative).
        // Otherwise the chain stays empty and the pre-WP8
        // position-only path runs unchanged.
        let needs_chain =
            em.follow_rotation || em.follow_scale || em.follow_local || ent.parent.is_some();
        let mut chain = Vec::new();
        if needs_chain {
            let mut cur = ent;
            loop {
                if let Some(p) = cur.parent.as_deref().filter(|_| bone_parented.contains(&cur.name)) {
                    return Err(format!(
                        "{source}: entity {:?} [entity.emitter] follow = {target:?}: {:?} (the target or one of its parents) hangs from glTF node {p:?}; the emitter composes the followed transform from the scene's tracks and cannot see a node's animated pose — follow an entity that is not attached to a model, or drop the follow",
                        em.name, cur.name
                    ));
                }
                if ik.iter().any(|c| c.joints.iter().any(|j| *j == cur.name))
                    || character_names.iter().any(|n| *n == cur.name)
                {
                    return Err(format!(
                        "{source}: entity {:?} [entity.emitter] follow = {target:?}: {:?} (the target or one of its parents) is moved at run time by [[ik]] / [character], not by its tracks; follow_rotation / follow_scale / follow_space and following a child read the transform from the timeline — follow an entity outside the IK chain / character, or drop those keys",
                        em.name, cur.name
                    ));
                }
                let user_rot = Quat::from_euler(
                    EulerRot::XYZ,
                    cur.rotation_euler_deg[0].to_radians(),
                    cur.rotation_euler_deg[1].to_radians(),
                    cur.rotation_euler_deg[2].to_radians(),
                );
                // Same spawn rotation as `setup` (a disc's base
                // rotation lays it flat).
                let rotation = match cur.shape {
                    Shape::Disc => user_rot * Quat::from_rotation_x(-std::f32::consts::PI / 2.0),
                    _ => user_rot,
                };
                let scale_track = params
                    .iter()
                    .find(|b| {
                        b.prop == crate::scene_file::params::ParamProp::EntityScale
                            && matches!(&b.target, crate::scene_file::params::ParamTarget::Entity(n) if *n == cur.name)
                    })
                    .and_then(|b| timeline.track(&b.track).cloned());
                chain.push(crate::particle_sim::FollowNode {
                    name: cur.name.clone(),
                    position: Vec3::from_array(cur.position),
                    rotation,
                    scale: Vec3::from_array(cur.scale),
                    translation: timeline
                        .tracks
                        .iter()
                        .find(|t| t.kind == TrackKind::Translation && t.target == cur.name)
                        .cloned(),
                    rotation_euler: timeline
                        .tracks
                        .iter()
                        .find(|t| t.kind == TrackKind::RotationEuler && t.target == cur.name)
                        .cloned(),
                    scale_track,
                });
                let Some(p) = cur.parent.as_deref() else { break };
                let Some(next) = entities.iter().find(|x| x.name == p) else {
                    return Err(format!(
                        "{source}: entity {:?} [entity.emitter] follow = {target:?}: parent {p:?} not found (internal error — check_parents validates parents)",
                        em.name
                    ));
                };
                if chain.len() > entities.len() {
                    break; // cycles are refused by check_parents; belt and braces
                }
                cur = next;
            }
        }
        em.follow = Some(crate::particle_sim::FollowPath {
            target,
            base: Vec3::from_array(ent.position),
            track,
            chain,
        });
    }

    // Simulated emitters: resolve `collide_with` names into
    // SimColliders (step 1). Targets may be declared after the
    // emitter, so this runs after the entity loop, next to the
    // follow resolution above. Order is deterministic: names in
    // list order, instances in spawn order, appended after the
    // collide_ground plane and any hand-written
    // [[entity.emitter.collider]] entries. Overlapping expansions
    // deduplicate (first occurrence wins).
    let emitter_names: Vec<String> = sim_emitters.iter().map(|s| s.name.clone()).collect();
    let preset_names: Vec<String> = particles.iter().map(|p| p.name.clone()).collect();
    for em in sim_emitters.iter_mut() {
        if em.collide_with_names.is_empty() {
            continue;
        }
        let Some(col) = em.collision.as_mut() else {
            return Err(format!(
                "{source}: entity {:?} [entity.emitter]: collide_with is set but the emitter has no Collision (internal error — resolve_emitter must create one when collide_with is non-empty)",
                em.name
            ));
        };
        let mut seen: Vec<String> = Vec::new();
        for target in em.collide_with_names.clone() {
            // Emitter entities (and their particle meshes) have no
            // shape to collide with — simulated emitters
            // (`emitter_names`) and preset emitters (`preset_names`).
            if emitter_names.iter().any(|n| n == &target)
                || preset_names.iter().any(|n| n == &target)
                || is_particle_mesh_name(&target, &emitter_names)
                || is_particle_mesh_name(&target, &preset_names)
            {
                return Err(format!(
                    "{source}: entity {:?} [entity.emitter]: collide_with = {target:?}: an emitter entity has no shape to collide with",
                    em.name
                ));
            }
            // Heightmaps (step 3, not implemented) and glTF models
            // have no analytic shape. (A terrain KIT is not a
            // heightmap: its parts go through the normal rules
            // below — see D9.)
            if heightmaps.iter().any(|h| h.name == target) {
                return Err(format!(
                    "{source}: entity {:?} [entity.emitter]: collide_with = {target:?}: heightmap targets are step 3 (heightfield collision), not implemented in this item — use a hand-written [[entity.emitter.collider]] instead",
                    em.name
                ));
            }
            if model_entities.iter().any(|m| m.name == target) {
                return Err(format!(
                    "{source}: entity {:?} [entity.emitter]: collide_with = {target:?}: glTF model entities have no analytic shape to collide with — use a hand-written [[entity.emitter.collider]] instead",
                    em.name
                ));
            }
            // Character kits move under the character controller, so
            // their parse-time shape is not fixed. The guard matches
            // the kit base name or any `{base}#...` name.
            if character_names.iter().any(|n| target == *n || target.starts_with(&format!("{n}#"))) {
                return Err(format!(
                    "{source}: entity {:?} [entity.emitter]: collide_with = {target:?}: character-kit entities move under the character controller — only static entities are supported",
                    em.name
                ));
            }
            let instances: Vec<&SceneEntity> = entities
                .iter()
                .filter(|x| {
                    (x.name == target
                        || x.name.strip_prefix(&format!("{target}#")).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())))
                        && !is_particle_mesh_name(&x.name, &emitter_names)
                        && !is_particle_mesh_name(&x.name, &preset_names)
                })
                .collect();
            if instances.is_empty() {
                return Err(format!(
                    "{source}: entity {:?} [entity.emitter]: collide_with = {target:?}: no entity with that name in this scene",
                    em.name
                ));
            }
            for ent in instances {
                if seen.contains(&ent.name) {
                    continue;
                }
                seen.push(ent.name.clone());
                if let Some(rb) = &ent.rigid_body {
                    if !matches!(rb.kind, RigidBodyKind::Static) {
                        return Err(format!(
                            "{source}: entity {:?} [entity.emitter]: collide_with target {target:?} (instance {:?}) is physics-driven (rigid-body kind {:?}) — a moving body has no fixed shape to collide with; only static entities are supported",
                            em.name, ent.name, rb.kind
                        ));
                    }
                }
                if timeline.tracks.iter().any(|t| {
                    matches!(t.kind, TrackKind::Translation | TrackKind::RotationEuler)
                        && (t.target == target || t.target == ent.name)
                }) {
                    return Err(format!(
                        "{source}: entity {:?} [entity.emitter]: collide_with target {target:?} (instance {:?}) is driven by a track — a moving entity has no fixed shape to collide with; only static entities are supported",
                        em.name, ent.name
                    ));
                }
                // An explicit [entity.collider] wins over the visual
                // shape (physics and particles then agree); otherwise
                // derive from the visual shape.
                let (shape, size): (&str, &[f32]) = match &ent.collider {
                    Some(c) if c.sensor => {
                        return Err(format!(
                            "{source}: entity {:?} [entity.emitter]: collide_with target {target:?} (instance {:?}) has a sensor [entity.collider] — sensors never produce contacts",
                            em.name, ent.name
                        ));
                    }
                    Some(c) => match c.shape {
                        ColliderShape::Cuboid => ("cube", &c.size),
                        ColliderShape::Ball => ("sphere", &c.size),
                        ColliderShape::Capsule | ColliderShape::Cylinder => {
                            return Err(format!(
                                "{source}: entity {:?} [entity.emitter]: collide_with target {target:?} (instance {:?}) has an [entity.collider] shape {:?} — capsule/cylinder have no analytic SimCollider; use a cuboid or ball collider, or a hand-written [[entity.emitter.collider]]",
                                em.name, ent.name, c.shape
                            ));
                        }
                    },
                    None => match ent.shape {
                        Shape::Cube => ("cube", &ent.size),
                        Shape::Sphere => ("sphere", &ent.size),
                        Shape::Disc => ("disc", &ent.size),
                        Shape::Plane => ("plane", &ent.size),
                        other => {
                            return Err(format!(
                                "{source}: entity {:?} [entity.emitter]: collide_with target {target:?} (instance {:?}) is a {} — only cube / sphere / disc / plane have an analytic SimCollider; give the target an [entity.collider] (cuboid or ball), or use a hand-written [[entity.emitter.collider]]",
                                em.name, ent.name, other.name()
                            ));
                        }
                    },
                };
                let sim = crate::particle_sim::collider_for_entity(
                    shape,
                    size,
                    ent.position,
                    ent.scale,
                    ent.rotation_euler_deg,
                )
                .map_err(|m| format!("{source}: entity {:?} [entity.emitter]: collide_with target {target:?} (instance {:?}): {m}", em.name, ent.name))?;
                col.colliders.push(sim);
            }
        }
    }
    crate::particle_sim::resolve_links(&mut sim_emitters, source)?;

    // Hierarchy: features that read an entity's transform as world
    // space refuse a child (see `hierarchy.rs`).
    if entities.iter().any(|e| e.parent.is_some()) {
        let mut refs: Vec<(String, String)> = Vec::new();
        for z in &zones {
            refs.push((format!("[[zone]] {:?}", z.name), z.entity.clone()));
        }
        if let Some(g) = &gameplay {
            for t in &g.triggers {
                refs.push((format!("[gameplay.trigger] {:?}", t.name), t.target.clone()));
            }
        }
        if let Some(p) = input.as_ref().and_then(|i| i.player.clone()) {
            refs.push(("[input] player".to_string(), p));
        }
        if let Some(c) = &character {
            refs.push(("[character] player".to_string(), c.player.clone()));
        }
        for chain in &ik {
            for j in &chain.joints {
                refs.push((format!("[[ik]] {:?} joint", chain.name), j.clone()));
            }
            if let Some(t) = &chain.target_entity {
                refs.push((format!("[[ik]] {:?} target_entity", chain.name), t.clone()));
            }
        }
        if let Some(a) = &audio {
            for t in &a.triggers {
                if let Some(crate::audio::TriggerSource::Entity(n)) = &t.source {
                    refs.push((format!("[audio.trigger] for clip {:?}", t.clip), n.clone()));
                }
            }
        }
        for em in &sim_emitters {
            // `follow` is not listed (WP8): a child target is followed
            // through its composed world transform (`FollowPath::chain`).
            for c in &em.collide_with_names {
                // collide_with also expands a base name to its instances.
                for ent in entities.iter().filter(|x| {
                    x.name == *c || x.name.strip_prefix(&format!("{c}#")).is_some_and(|r| r.starts_with(|ch: char| ch.is_ascii_digit()))
                }) {
                    refs.push((format!("entity {:?} [entity.emitter] collide_with", em.name), ent.name.clone()));
                }
            }
        }
        check_child_references(&entities, &refs, source)?;
    }

    let images = collect_image_hashes(
        &entities,
        &heightmaps,
        &lights,
        &sim_emitters,
        skybox.as_ref().map(|s| s.resolved.as_path()),
        &probes,
        source,
    )?;
    // `fps` + `[output]`: frame rate (seconds per frame for the knobs
    // written in seconds) and output / encode settings.
    for em in sim_emitters.iter_mut() {
        em.frame_dt = fps.frame_dt_f32();
        em.fps = (fps.num, fps.den);
    }
    for em in particles.iter_mut() {
        em.frame_dt = fps.frame_dt_f32();
    }
    let output = resolve_output(dto.output, source, base_dir)?;
    if output.transparent_background {
        check_transparent_compat(
            source,
            &TransparentCtx {
                has_sky: sky.is_some(),
                has_skybox: skybox.is_some(),
                has_atmosphere: atmosphere.is_some(),
                post: &post,
                dof_enabled: dof.enabled,
                fxaa: aa.fxaa.is_some(),
                volumetrics: volumetrics.is_some(),
                water: water.is_some(),
                post_patch: shader_patch.as_ref().is_some_and(|p| !p.hook.is_material_hook()),
                sharpening: aa.cas.is_some(),
                grading_lifts_black: grading_lifts_black(&post, &params),
                transmissive: entities
                    .iter()
                    .filter(|e| e.material.transmission > 0.0)
                    .map(|e| e.name.clone())
                    .collect(),
                additive_emitters: sim_emitters
                    .iter()
                    .filter(|e| e.blend == crate::particle_sim::Blend::Additive)
                    .map(|e| e.name.clone())
                    .collect(),
                non_coverage_alpha_modes: entities
                    .iter()
                    .map(|e| (&e.name, &e.material))
                    .chain(heightmaps.iter().map(|h| (&h.name, &h.material)))
                    .filter_map(|(n, m)| {
                        use crate::material::AlphaModeKnob as A;
                        match m.standard.alpha_mode {
                            Some(k @ (A::Add | A::Premultiplied | A::Multiply)) => Some((n.clone(), k.name())),
                            _ => None,
                        }
                    })
                    .collect(),
            },
        )?;
    }
    // WP-H2: shadowed spot lights. Bevy renders each into a layer of
    // the directional / spot shadow-map array every frame and silently
    // drops the ones past the array's layer limit; once an entity spot
    // light asks for a shadow, the scene's shadowed spots are capped.
    let entity_spot_shadows = entity_lights
        .iter()
        .filter(|a| a.light.shadows && a.light.kind == EntityLightKind::Spot)
        .count();
    if entity_spot_shadows > 0 {
        let total = entity_spot_shadows + lights.iter().filter(|l| l.kind == LightKind::Spot).count();
        if total > MAX_SHADOWED_SPOT_LIGHTS {
            return Err(format!(
                "{source}: {total} shadowed spot lights ({entity_spot_shadows} from [entity.light] shadows = true, the rest [[light]] kind = \"spot\", which always cast shadows) — at most {MAX_SHADOWED_SPOT_LIGHTS} once an entity spot light casts a shadow (each is a full-size shadow map rendered every frame, and Bevy silently drops the ones past its shadow-array limit); remove shadows = true from some entity lights"
            ));
        }
    }
    for m in model_entities.iter_mut() {
        if animated_models.contains(&m.name) {
            m.material.animated = true;
        }
    }
    let parsed = ParsedScene {
        name: dto.name,
        style_name: dto.style,
        duration_frames: dto.duration_frames,
        width: dto.width,
        height: dto.height,
        fps,
        output,
        outline,
        entities,
        models: model_entities,
        entity_lights,
        animations,
        rig,
        ik,
        lights,
        timeline,
        environment,
        gi,
        sky,
        particles,
        sim_emitters,
        lighting,
        heightmaps,
        volumetrics,
        water,
        post,
        ao,
        dof,
        motion_blur,
        aa,
        reflections,
        style_params,
        shader_patch,
        audio,
        decals,
        culling,
        seed: dto.seed,
        input,
        character,
        behaviours,
        zones,
        state_values,
        includes,
        images,
        spawn_templates,
        physics,
        gameplay,
        hud,
        params,
        cameras,
        shadows,
        skybox,
        atmosphere,
        reflectors,
        probes,
        transparency,
    };
    check_scene_format(&parsed, source)?;
    Ok(parsed)
}

/// WP-B1 transparent-background rule: the first `[color-grading]`
/// knob that maps black to non-black (a section `lift` != 0 or
/// `contrast` != 1, static or animated), named as written.
fn grading_lifts_black(post: &PostSettings, params: &[ParamBinding]) -> Option<String> {
    let g = post.color_grading.as_ref()?;
    if post.channel_grade.is_some_and(|c| c.lift != [0.0; 3]) {
        return Some("channels.lift".to_string());
    }
    for (name, sec) in [("shadows", &g.shadows), ("midtones", &g.midtones), ("highlights", &g.highlights)] {
        if sec.lift != 0.0 {
            return Some(format!("{name}.lift"));
        }
        if sec.contrast != 1.0 {
            return Some(format!("{name}.contrast"));
        }
    }
    params
        .iter()
        .find(|b| b.address.starts_with("color-grading.") && (b.address.ends_with(".lift") || b.address.ends_with(".contrast")))
        .map(|b| format!("{} (track {:?})", b.address.trim_start_matches("color-grading."), b.track))
}
