use super::*;

/// The `[entity.material]` table (loop 9): per-entity material /
/// texture system. Every field is optional; each defaults
/// independently (see `EntityMaterial::default`). Unknown keys are a
/// hard error (`deny_unknown_fields`, like `[style-params]` — a
/// silently ignored map knob would be a silently flat surface).
/// `noise_scale` / `noise_octaves` are INTEGERS, not floats: the
/// lattice wraps modulo `noise_scale`, so a fractional scale cannot
/// tile exactly (a `4.0` here is a TOML type error naming the field,
/// not a silent rounding).
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct MaterialDto {
    #[serde(default)]
    noise_seed: Option<u64>,
    #[serde(default)]
    noise_scale: Option<u32>,
    #[serde(default)]
    noise_octaves: Option<u32>,
    #[serde(default)]
    albedo_noise: Option<FlexF32>,
    #[serde(default)]
    normal_strength: Option<FlexF32>,
    /// WP8: V orientation of the noise normal map (needs
    /// `normal_strength` > 0). `"legacy"` (default) = the loop-9 map,
    /// whose V slope has the opposite sign of the noise height (bumps
    /// along V read as dents); `"height"` = the slope of the noise
    /// height, the convention of `[entity.material.maps.height]` and
    /// displacement.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_NOISE_NORMAL_V))))]
    noise_normal_v: Option<String>,
    #[serde(default)]
    roughness: Option<FlexF32>,
    #[serde(default)]
    roughness_map: Option<bool>,
    #[serde(default)]
    metalness: Option<FlexF32>,
    #[serde(default)]
    metalness_map: Option<bool>,
    /// Diffuse transmission (loop 10): Bevy's
    /// `StandardMaterial::diffuse_transmission` — a second, flipped
    /// Lambertian lobe, an inexpensive translucency approximation
    /// (skin, wax, leaves). 0..=1, 0 = off. PBR only (the toon/flat
    /// shaders have no transmission model and ignore it).
    /// Specular transmission 0..=1 (loop 10): Bevy's screen-space
    /// refraction. 0 = off (default).
    #[serde(default)]
    transmission: Option<FlexF32>,
    /// Thickness in metres, >= 0 (loop 10). Default 0 (thin film).
    #[serde(default)]
    thickness: Option<FlexF32>,
    /// Index of refraction, > 0 (loop 10). Default 1.5 (Bevy's).
    #[serde(default)]
    ior: Option<FlexF32>,
    /// Attenuation color, sRGB [r, g, b] (loop 10). Default white.
    #[serde(default)]
    attenuation_color: Option<[u8; 3]>,
    /// Attenuation distance in metres, > 0 (loop 10). Default None
    /// (Bevy's infinity — no absorption).
    #[serde(default)]
    attenuation_distance: Option<FlexF32>,
    #[serde(default)]
    diffuse_transmission: Option<FlexF32>,
    /// WP-B2: `StandardMaterial::clearcoat`, [0, 1]. Strength of a
    /// second, thin, smooth specular layer on top of the base layer
    /// (car paint, varnish). Default 0 (no layer). PBR only; on a glTF
    /// model it overrides every material of the model.
    #[serde(default)]
    clearcoat: Option<FlexF32>,
    /// WP-B2: `StandardMaterial::clearcoat_perceptual_roughness`,
    /// [0, 1]. Default 0.5 (Bevy's). Needs `clearcoat > 0`.
    #[serde(default)]
    clearcoat_perceptual_roughness: Option<FlexF32>,
    /// WP-B2: `StandardMaterial::anisotropy_strength`, [0, 1]. Stretches
    /// the specular highlight along the mesh tangent (brushed metal,
    /// hair). Default 0. Shape entities get mesh tangents generated.
    #[serde(default)]
    anisotropy_strength: Option<FlexF32>,
    /// WP-B2: `StandardMaterial::anisotropy_rotation`, RADIANS about the
    /// normal, relative to the mesh tangent. Default 0. Needs
    /// `anisotropy_strength > 0`.
    #[serde(default)]
    anisotropy_rotation: Option<FlexF32>,
    /// WP-B2: `StandardMaterial::emissive`, LINEAR [r, g, b] radiance
    /// (Bevy's `LinearRgba`, nits), each in [0, 100000]. Default black.
    /// Not with `[entity.material.maps.emissive]` (which sets the
    /// emissive factor from its `strength`).
    #[serde(default)]
    emissive: Option<[FlexF32; 3]>,
    /// WP-B2: `StandardMaterial::emissive_exposure_weight`, [0, 1]: 0 =
    /// the emission ignores the camera exposure (Bevy's default), 1 =
    /// it is scaled by the exposure like reflected light. Needs an
    /// emission (`emissive`, an emissive map, or a glTF model).
    #[serde(default)]
    emissive_exposure_weight: Option<FlexF32>,
    /// WP-B2: `StandardMaterial::reflectance`, [0, 1]: specular
    /// intensity of non-metals. Default 0.5 (4 % at normal incidence).
    #[serde(default)]
    reflectance: Option<FlexF32>,
    /// WP-B2: `StandardMaterial::specular_tint`, sRGB [r, g, b]: colour of
    /// the non-metal specular. Default white.
    #[serde(default)]
    specular_tint: Option<[u8; 3]>,
    /// WP-B2: `StandardMaterial::double_sided`: flip the normal on back
    /// faces when lighting them. Default false. Needs `cull_mode` =
    /// "none" or "front" (back faces are culled otherwise).
    #[serde(default)]
    double_sided: Option<bool>,
    /// WP-B2: `StandardMaterial::cull_mode`: "back" (Bevy's default),
    /// "front" or "none" (draw both sides).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::material::CullMode::VALID))))]
    cull_mode: Option<String>,
    /// WP-B2: `StandardMaterial::unlit`: output the base colour only (no
    /// lighting, shadows or ambient). Default false. Every shading knob
    /// next to it is a hard error.
    #[serde(default)]
    unlit: Option<bool>,
    /// WP-B2: `StandardMaterial::fog_enabled`: distance fog applies to
    /// this material. Default true.
    #[serde(default)]
    fog_enabled: Option<bool>,
    /// WP-B4: `StandardMaterial::alpha_mode` (Bevy's `AlphaMode`):
    /// "opaque" (Bevy's default), "mask" (cut at `alpha_cutoff`),
    /// "blend", "premultiplied", "alpha_to_coverage" (needs MSAA),
    /// "add", "multiply". The alpha comes from `alpha` and, when the
    /// mode is not opaque, from the base_color map's own alpha.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::material::AlphaModeKnob::VALID))))]
    alpha_mode: Option<String>,
    /// WP-B4: alpha of the base colour, [0, 1] (default 1). Needs a
    /// non-opaque `alpha_mode` (Bevy forces alpha to 1 when opaque).
    #[serde(default)]
    alpha: Option<FlexF32>,
    /// WP-B4: the `AlphaMode::Mask` threshold, (0, 1] (default 0.5).
    /// Needs `alpha_mode = "mask"`.
    #[serde(default)]
    alpha_cutoff: Option<FlexF32>,
    /// WP-B4: `StandardMaterial::depth_bias`, finite, in [-100000,
    /// 100000]. Added to the view distance the transparent and
    /// transmissive phases sort by (positive = drawn as if nearer), and,
    /// truncated to an integer, to the pipeline's constant depth bias
    /// (depth-buffer units). Default 0.
    #[serde(default)]
    depth_bias: Option<FlexF32>,
    /// Texture input: `[entity.material.maps.<slot>]` image maps (see
    /// `crate::texture`). Slots: base_color, normal, height,
    /// roughness, metallic, emissive, occlusion.
    #[serde(default)]
    maps: Option<crate::texture::MapsDto>,
    /// Procedural pattern: `[entity.material.pattern]` (see
    /// `crate::pattern`), baked on the CPU at parse time. Inert unless
    /// a map reads one of its outputs (`pattern = "<output>"`), which
    /// is a hard error otherwise.
    #[serde(default)]
    pattern: Option<crate::pattern::PatternDto>,
    /// Height-driven relief: `[entity.material.parallax]` (see
    /// `crate::relief`). Needs a height map.
    #[serde(default)]
    parallax: Option<crate::relief::ParallaxDto>,
    /// Height-driven relief: `[entity.material.displacement]` (see
    /// `crate::relief`). Needs a height map; shape entities only.
    #[serde(default)]
    displacement: Option<crate::relief::DisplacementDto>,
    /// WP-I1, glTF models only: base colour FACTOR, sRGB [r, g, b]
    /// (`StandardMaterial::base_color`, alpha kept). Bevy multiplies it
    /// by the material's base-colour texture; `base_color_texture =
    /// "drop"` makes it the flat colour. A shape's colour is the entity
    /// `color`.
    #[serde(default)]
    base_color: Option<[u8; 3]>,
    /// WP-I1, glTF models only: "keep" (default: `base_color` multiplies
    /// the file's base-colour texture) or "drop" (the texture is removed).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_TEXTURE_MODES))))]
    base_color_texture: Option<String>,
    /// WP-I1, glTF models only: "keep" (default: `roughness` /
    /// `metalness` multiply the file's metallic-roughness texture, G /
    /// B channels) or "drop" (the texture is removed).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_TEXTURE_MODES))))]
    metallic_roughness_texture: Option<String>,
    /// WP-I1, glTF models only: overrides for single materials of the
    /// model, keyed by glTF material name or `"#<index>"`. Each takes the
    /// same keys as the model's `[entity.material]` (not `per_material`)
    /// and wins over it for that material.
    #[serde(default)]
    per_material: Option<std::collections::BTreeMap<String, MaterialDto>>,
}

/// WP-I1: values of `base_color_texture` / `metallic_roughness_texture`.
pub(crate) const VALID_TEXTURE_MODES: &str = "keep, drop";

/// Valid `noise_normal_v` values (WP8).
pub(crate) const VALID_NOISE_NORMAL_V: &str = "legacy, height";

impl MaterialDto {
    /// The keys of this table that are set, in declaration order
    /// (WP-B2: a glTF model accepts only the `StandardMaterial` scalar
    /// overrides, and names any other key it finds).
    pub(super) fn set_keys(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        let mut k = |set: bool, name: &'static str| {
            if set {
                keys.push(name);
            }
        };
        k(self.noise_seed.is_some(), "noise_seed");
        k(self.noise_scale.is_some(), "noise_scale");
        k(self.noise_octaves.is_some(), "noise_octaves");
        k(self.albedo_noise.is_some(), "albedo_noise");
        k(self.normal_strength.is_some(), "normal_strength");
        k(self.noise_normal_v.is_some(), "noise_normal_v");
        k(self.roughness.is_some(), "roughness");
        k(self.roughness_map.is_some(), "roughness_map");
        k(self.metalness.is_some(), "metalness");
        k(self.metalness_map.is_some(), "metalness_map");
        k(self.transmission.is_some(), "transmission");
        k(self.thickness.is_some(), "thickness");
        k(self.ior.is_some(), "ior");
        k(self.attenuation_color.is_some(), "attenuation_color");
        k(self.attenuation_distance.is_some(), "attenuation_distance");
        k(self.diffuse_transmission.is_some(), "diffuse_transmission");
        k(self.clearcoat.is_some(), "clearcoat");
        k(self.clearcoat_perceptual_roughness.is_some(), "clearcoat_perceptual_roughness");
        k(self.anisotropy_strength.is_some(), "anisotropy_strength");
        k(self.anisotropy_rotation.is_some(), "anisotropy_rotation");
        k(self.emissive.is_some(), "emissive");
        k(self.emissive_exposure_weight.is_some(), "emissive_exposure_weight");
        k(self.reflectance.is_some(), "reflectance");
        k(self.specular_tint.is_some(), "specular_tint");
        k(self.double_sided.is_some(), "double_sided");
        k(self.cull_mode.is_some(), "cull_mode");
        k(self.unlit.is_some(), "unlit");
        k(self.fog_enabled.is_some(), "fog_enabled");
        k(self.alpha_mode.is_some(), "alpha_mode");
        k(self.alpha.is_some(), "alpha");
        k(self.alpha_cutoff.is_some(), "alpha_cutoff");
        k(self.depth_bias.is_some(), "depth_bias");
        k(self.maps.is_some(), "maps");
        k(self.pattern.is_some(), "pattern");
        k(self.parallax.is_some(), "parallax");
        k(self.displacement.is_some(), "displacement");
        k(self.base_color.is_some(), "base_color");
        k(self.base_color_texture.is_some(), "base_color_texture");
        k(self.metallic_roughness_texture.is_some(), "metallic_roughness_texture");
        k(self.per_material.is_some(), "per_material");
        keys
    }

    /// Visit every image-file path of this table (`[entity.material.maps.<slot>] path`).
    pub(super) fn for_each_image_path(&mut self, f: &mut dyn FnMut(&mut String)) {
        if let Some(m) = self.maps.as_mut() {
            for slot in m.slots_mut() {
                if let Some(p) = slot.as_mut().and_then(|d| d.path.as_mut()) {
                    f(p);
                }
            }
        }
    }

    /// Texels (resolution^2) the `[entity.material.pattern]` bake of
    /// this table would cost, 0 without one. Read before resolving so
    /// the scene-wide bake budget fails before the bake runs.
    pub(super) fn pattern_texels(&self) -> u64 {
        self.pattern.as_ref().map_or(0, |p| {
            let r = p.resolution.unwrap_or(crate::pattern::DEFAULT_RESOLUTION) as u64;
            r * r
        })
    }
}

/// Resolve a `[entity.material]` table into the [`EntityMaterial`]
/// the packs read (loop 9). Every knob is range-validated with a hard
/// error naming the entity, the knob, and the rule. Absent = the
/// flat-color defaults, so a scene without the table renders
/// bit-for-bit as before.
pub(super) fn resolve_material(
    dto: Option<&MaterialDto>,
    entity_name: &str,
    source: &str,
    base_dir: Option<&Path>,
) -> Result<EntityMaterial, String> {
    let Some(dto) = dto else {
        return Ok(EntityMaterial::default());
    };
    let model_only: Vec<&str> = dto
        .set_keys()
        .into_iter()
        .filter(|k| matches!(*k, "base_color" | "base_color_texture" | "metallic_roughness_texture" | "per_material"))
        .collect();
    if !model_only.is_empty() {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] {} only applies to a glTF model (it overrides the file's materials); a shape's base colour is the entity `color`, and its textures are [entity.material.maps.<slot>]",
            model_only.join(", ")
        ));
    }
    let ranged = |label: &str, v: Option<FlexF32>, lo: f32, hi: f32| -> Result<Option<f32>, String> {
        let Some(v) = v.map(|f| f.0) else {
            return Ok(None);
        };
        material_ranged(source, entity_name, label, v, lo, hi).map(Some)
    };
    // Integer knobs: range-checked with the same hard-error idiom.
    // `noise_scale` is the lattice period (the texture tiles with
    // `scale` cells across), so 0 would divide by zero in the wrap;
    // `noise_octaves` 0 would be an empty fBm sum.
    let noise_scale = match dto.noise_scale {
        None => crate::material::DEFAULT_NOISE_SCALE,
        Some(v) if (1..=32).contains(&v) => v,
        Some(v) => {
            return Err(format!(
                "{source}: entity {entity_name:?} [entity.material] noise_scale must be an integer in 1..=32 (cells across the texture), got {v}"
            ));
        }
    };
    let noise_octaves = match dto.noise_octaves {
        None => crate::material::DEFAULT_NOISE_OCTAVES,
        Some(v) if (1..=8).contains(&v) => v,
        Some(v) => {
            return Err(format!(
                "{source}: entity {entity_name:?} [entity.material] noise_octaves must be an integer in 1..=8, got {v}"
            ));
        }
    };
    let albedo_noise = ranged("albedo_noise", dto.albedo_noise, 0.0, 1.0)?.unwrap_or(0.0);
    let normal_strength =
        ranged("normal_strength", dto.normal_strength, 0.0, 4.0)?.unwrap_or(0.0);
    let normal_v_from_height = match dto.noise_normal_v.as_deref() {
        None => false,
        Some(_) if normal_strength == 0.0 => {
            return Err(format!(
                "{source}: entity {entity_name:?} [entity.material] noise_normal_v only orients the noise normal map, and there is none (normal_strength is 0 or absent) — set normal_strength > 0 or remove noise_normal_v"
            ));
        }
        Some("legacy") => false,
        Some("height") => true,
        Some(other) => {
            return Err(format!(
                "{source}: entity {entity_name:?} [entity.material] unknown noise_normal_v {other:?}; valid: {VALID_NOISE_NORMAL_V}"
            ));
        }
    };
    let roughness = match dto.roughness {
        Some(v) => Some(material_roughness_check(source, entity_name, v.0)?),
        None => None,
    };
    let metalness = match dto.metalness {
        Some(v) => Some(material_metalness_check(source, entity_name, v.0)?),
        None => None,
    };
    // Transparency / refraction (loop 10): Bevy's screen-space
    // transmission. `transmission` / `diffuse_transmission` are the
    // switches; the other knobs are inert without them, and the
    // codebase idiom is to hard-error an inert knob rather than
    // silently ignore it (the bloom-knobs-without-`bloom = true`
    // rule). `thickness` / attenuation apply to either switch (Bevy:
    // thickness is "typically used in conjunction with
    // specular_transmission and ior, or with diffuse_transmission");
    // `ior` is specular-only (refraction + Fresnel — the diffuse
    // transmission lobe never reads it); attenuation needs a volume
    // to travel through, i.e. `thickness > 0` (at thickness 0 the
    // ray exits immediately and the attenuation factor is exactly 1).
    let transmission =
        ranged("transmission", dto.transmission, 0.0, 1.0)?.unwrap_or(0.0);
    let diffuse_transmission =
        ranged("diffuse_transmission", dto.diffuse_transmission, 0.0, 1.0)?.unwrap_or(0.0);
    let thickness = match dto.thickness.map(|f| f.0) {
        None => 0.0,
        Some(v) => material_thickness_check(source, entity_name, v)?,
    };
    let ior = match dto.ior.map(|f| f.0) {
        None => 1.5,
        Some(v) => material_ior_check(source, entity_name, v)?,
    };
    let attenuation_distance = match dto.attenuation_distance.map(|f| f.0) {
        None => None,
        Some(v) if v.is_finite() && v > 0.0 => Some(v),
        Some(v) => {
            return Err(format!(
                "{source}: entity {entity_name:?} [entity.material] attenuation_distance must be finite and > 0, got {v}"
            ));
        }
    };
    let has_transmission_switch = transmission > 0.0 || diffuse_transmission > 0.0;
    if dto.thickness.is_some() && !has_transmission_switch {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] thickness is inert without transmission > 0 or diffuse_transmission > 0 (it shapes the transmitted ray, and there is no transmitted ray); set a transmission switch or remove thickness"
        ));
    }
    if dto.ior.is_some() && transmission == 0.0 {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] ior is inert without transmission > 0 (it shapes specular refraction only — the diffuse transmission lobe never reads it); set transmission > 0 or remove ior"
        ));
    }
    if (dto.attenuation_color.is_some() || dto.attenuation_distance.is_some())
        && !has_transmission_switch
    {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] attenuation_color / attenuation_distance are inert without transmission > 0 or diffuse_transmission > 0 (they tint transmitted light, and there is no transmitted light); set a transmission switch or remove them"
        ));
    }
    if (dto.attenuation_color.is_some() || dto.attenuation_distance.is_some())
        && thickness == 0.0
    {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] attenuation_color / attenuation_distance are inert with thickness = 0 (the ray exits immediately, so the attenuation factor is exactly 1); set thickness > 0 or remove them"
        ));
    }
    // Texture input: `[entity.material.maps]`. Files are read and
    // decoded here, so a missing / undecodable file fails validation,
    // not the render. A slot is fed by ONE source: the loop-9 noise
    // map for the same slot is a contradiction, not a blend.
    // Procedural pattern: validated + baked here (pure function of its
    // knobs), then read by maps through `pattern = "<output>"`.
    let pattern_images = match &dto.pattern {
        None => None,
        Some(p) => {
            let ctx = format!("{source}: entity {entity_name:?} [entity.material.pattern]");
            let spec = crate::pattern::resolve_pattern(p, &ctx)?;
            let reads = dto.maps.as_ref().is_some_and(|m| {
                m.slots()
                    .iter()
                    .any(|(_, s)| s.as_ref().is_some_and(|d| d.pattern.is_some()))
            });
            if !reads {
                return Err(format!(
                    "{ctx} is inert: no [entity.material.maps.<slot>] reads it — add e.g. [entity.material.maps.base_color] pattern = \"color\" (outputs: {}) or remove the table",
                    crate::pattern::VALID_OUTPUTS
                ));
            }
            Some(spec.bake())
        }
    };
    let maps = match &dto.maps {
        None => None,
        Some(m) => {
            let ctx = format!("{source}: entity {entity_name:?} [entity.material.maps");
            let maps = crate::texture::resolve_maps(m, base_dir, pattern_images.as_ref(), &ctx)?;
            use crate::texture::MapSlot;
            let clash = |slot: MapSlot, knob: &str| -> Result<(), String> {
                if maps.has(slot) {
                    return Err(format!(
                        "{source}: entity {entity_name:?} [entity.material] {knob} and [entity.material.maps.{}] both feed the {} slot; one slot takes one source — remove one of them",
                        slot.name(),
                        slot.name()
                    ));
                }
                Ok(())
            };
            if albedo_noise > 0.0 {
                clash(MapSlot::BaseColor, "albedo_noise")?;
            }
            if normal_strength > 0.0 {
                clash(MapSlot::Normal, "normal_strength")?;
                clash(MapSlot::Height, "normal_strength (a height map derives the normal map)")?;
            }
            if dto.roughness_map == Some(true) || dto.metalness_map == Some(true) {
                // One metallic_roughness texture: noise and image maps
                // cannot share it.
                clash(MapSlot::Roughness, "roughness_map / metalness_map (noise)")?;
                clash(MapSlot::Metallic, "roughness_map / metalness_map (noise)")?;
            }
            if maps.has(MapSlot::Height)
                && maps.has(MapSlot::Normal)
                && dto.parallax.is_none()
                && dto.displacement.is_none()
            {
                return Err(format!(
                    "{source}: entity {entity_name:?} [entity.material.maps] height is inert next to an explicit normal map without parallax or displacement (its only other effect is the bump normal it derives, and the normal map already fills that slot); add [entity.material.parallax] / [entity.material.displacement] or remove one of the maps"
                ));
            }
            Some(std::sync::Arc::new(maps))
        }
    };
    // Height-driven relief: both read the height slot, so both need it.
    let has_height = maps
        .as_ref()
        .is_some_and(|m| m.has(crate::texture::MapSlot::Height));
    let parallax = match &dto.parallax {
        None => None,
        Some(p) => {
            let ctx = format!("{source}: entity {entity_name:?} [entity.material.parallax]");
            if !has_height {
                return Err(format!(
                    "{ctx} needs a height map ([entity.material.maps.height] with a path or pattern = \"height\") — parallax offsets UVs by the height"
                ));
            }
            Some(crate::relief::resolve_parallax(p, &ctx)?)
        }
    };
    let displacement = match &dto.displacement {
        None => None,
        Some(d) => {
            let ctx = format!("{source}: entity {entity_name:?} [entity.material.displacement]");
            if !has_height {
                return Err(format!(
                    "{ctx} needs a height map ([entity.material.maps.height] with a path or pattern = \"height\") — displacement moves vertices by the height"
                ));
            }
            Some(crate::relief::resolve_displacement(d, &ctx)?)
        }
    };
    // WP-B2: the remaining StandardMaterial scalars, and the rules
    // that tie them to the knobs above.
    let standard = resolve_standard_knobs(dto, entity_name, source)?;
    let maps_has = |slot: crate::texture::MapSlot| maps.as_ref().is_some_and(|m| m.has(slot));
    // A clearcoat map with the scalar unset switches the layer on (the
    // scalar becomes 1.0), so the partner knobs are not inert then.
    check_layer_partners(
        &standard,
        entity_name,
        source,
        maps_has(crate::texture::MapSlot::Clearcoat),
        false,
    )?;
    {
        use crate::texture::MapSlot;
        let knob_err = |rule: String| -> Result<(), String> {
            Err(format!("{source}: entity {entity_name:?} [entity.material] {rule}"))
        };
        let layer_on = standard.clearcoat_on()
            || (standard.clearcoat.is_none() && maps_has(MapSlot::Clearcoat));
        for slot in [MapSlot::Clearcoat, MapSlot::ClearcoatRoughness, MapSlot::ClearcoatNormal] {
            if maps_has(slot) && !layer_on {
                knob_err(format!(
                    "[entity.material.maps.{}] is inert without the clearcoat layer (clearcoat = 0, or no clearcoat scalar and no clearcoat map); set clearcoat > 0 or remove the map",
                    slot.name()
                ))?;
            }
        }
        if standard.emissive.is_some() && maps_has(MapSlot::Emissive) {
            knob_err("emissive and [entity.material.maps.emissive] both set the emissive factor (the map sets it to white * strength); one slot takes one source — use the map's strength, or remove the map and set emissive".into())?;
        }
        let emits = standard.emissive.is_some_and(|c| c.iter().any(|v| *v > 0.0))
            || maps_has(MapSlot::Emissive);
        if standard.emissive_exposure_weight.is_some() && !emits {
            knob_err("emissive_exposure_weight is inert without an emission (it scales the emitted light by the camera exposure, and nothing emits); set emissive > 0 or an [entity.material.maps.emissive], or remove emissive_exposure_weight".into())?;
        }
        if standard.double_sided == Some(true)
            && standard.cull_mode.unwrap_or(crate::material::CullMode::Back) == crate::material::CullMode::Back
        {
            knob_err("double_sided = true is inert with cull_mode \"back\" (Bevy's default: back faces are culled, so there is no back face to flip the normal of); set cull_mode = \"none\" (or \"front\") or remove double_sided".into())?;
        }
        // A pure metal has no dielectric specular to scale or tint.
        let pure_metal = metalness == Some(1.0)
            && !dto.metalness_map.unwrap_or(false)
            && !maps_has(MapSlot::Metallic);
        if pure_metal && (standard.reflectance.is_some() || standard.specular_tint.is_some()) {
            knob_err("reflectance / specular_tint are inert with metalness = 1 (they shape the specular of non-metals; a metal's specular colour is its base colour); lower metalness or remove them".into())?;
        }
        if standard.is_unlit() {
            // Bevy: "Normals, occlusion textures, roughness, metallic,
            // reflectance, emissive, shadows, alpha mode and ambient
            // light are ignored if this is set to `true`."
            let mut shading: Vec<&str> = dto
                .set_keys()
                .into_iter()
                .filter(|k| {
                    !matches!(
                        *k,
                        "unlit" | "fog_enabled" | "cull_mode" | "noise_seed" | "noise_scale"
                            | "noise_octaves" | "albedo_noise" | "maps" | "pattern" | "displacement"
                            | "alpha_mode" | "alpha" | "alpha_cutoff" | "depth_bias"
                    )
                })
                .collect();
            if let Some(m) = maps.as_ref() {
                for map in &m.maps {
                    if map.slot != MapSlot::BaseColor
                        && !(map.slot == MapSlot::Height && displacement.is_some())
                    {
                        shading.push(map.slot.name());
                    }
                }
            }
            if !shading.is_empty() {
                knob_err(format!(
                    "unlit = true outputs the base colour only (Bevy ignores normals, roughness, metallic, reflectance, emissive, transmission, clearcoat, anisotropy and lighting), so {} would do nothing; remove them or unlit",
                    shading.join(", ")
                ))?;
            }
        }
    }
    Ok(EntityMaterial {
        noise_seed: dto.noise_seed.unwrap_or(0),
        noise_scale,
        noise_octaves,
        albedo_noise,
        normal_strength,
        normal_v_from_height,
        roughness,
        roughness_map: dto.roughness_map.unwrap_or(false),
        metalness,
        metalness_map: dto.metalness_map.unwrap_or(false),
        transmission,
        thickness,
        ior,
        attenuation_color: dto.attenuation_color.unwrap_or([255, 255, 255]),
        attenuation_distance,
        diffuse_transmission,
        maps,
        parallax,
        displacement,
        standard,
    })
}

/// WP-B2: range-check and parse the `StandardMaterial` scalar knobs of
/// one `[entity.material]` table (shape entity or glTF model). Rules
/// that only hold on a shape's own material (a knob inert next to
/// another one of the same table) are checked by the callers.
pub(super) fn resolve_standard_knobs(
    dto: &MaterialDto,
    entity_name: &str,
    source: &str,
) -> Result<crate::material::StandardKnobs, String> {
    let unit = |label: &str, v: Option<FlexF32>| -> Result<Option<f32>, String> {
        v.map(|f| material_ranged(source, entity_name, label, f.0, 0.0, 1.0))
            .transpose()
    };
    let clearcoat = unit("clearcoat", dto.clearcoat)?;
    let clearcoat_perceptual_roughness =
        unit("clearcoat_perceptual_roughness", dto.clearcoat_perceptual_roughness)?;
    let anisotropy_strength = unit("anisotropy_strength", dto.anisotropy_strength)?;
    let anisotropy_rotation = dto
        .anisotropy_rotation
        .map(|f| material_anisotropy_rotation_check(source, entity_name, f.0))
        .transpose()?;
    let emissive = match dto.emissive {
        None => None,
        Some(c) => Some(material_emissive_check(source, entity_name, [c[0].0, c[1].0, c[2].0])?),
    };
    let emissive_exposure_weight = unit("emissive_exposure_weight", dto.emissive_exposure_weight)?;
    let reflectance = unit("reflectance", dto.reflectance)?;
    let cull_mode = match dto.cull_mode.as_deref() {
        None => None,
        Some(s) => Some(crate::material::CullMode::parse(s).ok_or_else(|| {
            format!(
                "{source}: entity {entity_name:?} [entity.material] unknown cull_mode {s:?}; valid: {}",
                crate::material::CullMode::VALID
            )
        })?),
    };
    // WP-B4: alpha mode, alpha, cutoff, depth bias.
    use crate::material::AlphaModeKnob;
    let mut alpha_mode = match dto.alpha_mode.as_deref() {
        None => None,
        Some(s) => Some(AlphaModeKnob::parse(s).ok_or_else(|| {
            format!(
                "{source}: entity {entity_name:?} [entity.material] unknown alpha_mode {s:?}; valid: {}",
                AlphaModeKnob::VALID
            )
        })?),
    };
    let alpha = unit("alpha", dto.alpha)?;
    if let Some(c) = dto.alpha_cutoff.map(|f| f.0) {
        let Some(AlphaModeKnob::Mask(_)) = alpha_mode else {
            return Err(format!(
                "{source}: entity {entity_name:?} [entity.material] alpha_cutoff is the alpha_mode = \"mask\" threshold and is inert with alpha_mode {:?}; set alpha_mode = \"mask\" or remove alpha_cutoff",
                alpha_mode.map_or("opaque (default)", |m| m.name())
            ));
        };
        if !c.is_finite() || c <= 0.0 || c > 1.0 {
            return Err(format!(
                "{source}: entity {entity_name:?} [entity.material] alpha_cutoff must be finite and in (0, 1] (a cutoff of 0 keeps every fragment, like opaque), got {c}"
            ));
        }
        alpha_mode = Some(AlphaModeKnob::Mask(c));
    }
    if alpha.is_some() && !alpha_mode.is_some_and(|m| m.reads_alpha()) {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] alpha is inert with alpha_mode \"opaque\" (Bevy forces the alpha of an opaque material to 1); set alpha_mode (valid: {}) or remove alpha",
            AlphaModeKnob::VALID
        ));
    }
    let depth_bias = match dto.depth_bias.map(|f| f.0) {
        None => None,
        Some(v) => Some(material_ranged(source, entity_name, "depth_bias", v, -100_000.0, 100_000.0)?),
    };
    let knobs = crate::material::StandardKnobs {
        alpha_mode,
        alpha,
        depth_bias,
        clearcoat,
        clearcoat_perceptual_roughness,
        anisotropy_strength,
        anisotropy_rotation,
        emissive,
        emissive_exposure_weight,
        reflectance,
        specular_tint: dto.specular_tint,
        double_sided: dto.double_sided,
        cull_mode,
        unlit: dto.unlit,
        fog_enabled: dto.fog_enabled,
    };
    Ok(knobs)
}

/// WP-B2 / WP-I1: the keys a glTF model's `[entity.material]` accepts:
/// the StandardMaterial scalars, plus (WP-I1, owner-approved) the base
/// colour / roughness / metalness factors, the switches that drop the
/// textures those factors multiply, and `per_material`. Keys that would
/// replace other parts of the file's materials (emissive, transmission,
/// sidedness, image maps, noise) stay the file's.
pub(crate) const MODEL_MATERIAL_KEYS: &str = "base_color, base_color_texture, roughness, metalness, metallic_roughness_texture, clearcoat, clearcoat_perceptual_roughness, anisotropy_strength, anisotropy_rotation, emissive_exposure_weight, reflectance, specular_tint, unlit, fog_enabled, per_material";

/// WP-I1: the keys a model's `[entity.material]` accepts in toon / flat:
/// their re-materialing derives the bands from the base colour and the
/// base-colour texture only.
pub(crate) const MODEL_MATERIAL_KEYS_TOON_FLAT: &str = "base_color, base_color_texture, per_material";

/// WP-I1: a `per_material` key, resolved to a glTF material index: the
/// material's name, or `"#<index>"`.
fn resolve_material_selector(
    key: &str,
    model: &GltfModelRef,
    entity_name: &str,
    model_path: &str,
    source: &str,
) -> Result<usize, String> {
    let listing = || {
        model
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| match &m.name {
                Some(n) => format!("{n:?} (#{i})"),
                None => format!("#{i} (unnamed)"),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let by_name: Vec<usize> = model
        .materials
        .iter()
        .enumerate()
        .filter(|(_, m)| m.name.as_deref() == Some(key))
        .map(|(i, _)| i)
        .collect();
    match by_name.len() {
        1 => return Ok(by_name[0]),
        0 => {}
        _ => {
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): [entity.material.per_material.{key:?}] matches {} materials of that name (#{}); name one by index (\"#<index>\")",
                by_name.len(),
                by_name.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", #")
            ));
        }
    }
    if let Some(i) = key.strip_prefix('#').and_then(|i| i.parse::<usize>().ok()) {
        if i < model.materials.len() {
            return Ok(i);
        }
    }
    Err(format!(
        "{source}: entity {entity_name:?} (model {model_path:?}): [entity.material.per_material] names no material {key:?}; the model's materials (name or \"#<index>\"): {}",
        if model.materials.is_empty() { "(none: every primitive uses the glTF default material)".to_string() } else { listing() }
    ))
}

/// WP-I1: parse the factor keys of one model table (whole model or one
/// material). `targets` = the glTF materials the table reaches (for the
/// texture rules).
fn resolve_factor_override(
    dto: &MaterialDto,
    entity_name: &str,
    model_path: &str,
    model: &GltfModelRef,
    targets: &[usize],
    table: &str,
    source: &str,
) -> Result<crate::material::FactorOverride, String> {
    let err = |rule: String| format!("{source}: entity {entity_name:?} (model {model_path:?}): {table} {rule}");
    let mode = |key: &str, v: &Option<String>| -> Result<Option<bool>, String> {
        match v.as_deref() {
            None => Ok(None),
            Some("keep") => Ok(Some(false)),
            Some("drop") => Ok(Some(true)),
            Some(other) => Err(err(format!("unknown {key} {other:?}; valid: {VALID_TEXTURE_MODES}"))),
        }
    };
    let drop_bc = mode("base_color_texture", &dto.base_color_texture)?;
    let drop_mr = mode("metallic_roughness_texture", &dto.metallic_roughness_texture)?;
    let names = |pred: &dyn Fn(&crate::gltf_spike::GltfMaterialInfo) -> bool| -> Vec<usize> {
        targets.iter().copied().filter(|i| model.materials.get(*i).is_some_and(pred)).collect()
    };
    if dto.base_color_texture.is_some() && names(&|m| m.base_color_texture).is_empty() {
        return Err(err(format!(
            "base_color_texture = {:?} does nothing: no targeted material has a base-colour texture (base_color is already the flat colour there); remove it",
            dto.base_color_texture.as_deref().unwrap_or("")
        )));
    }
    if dto.metallic_roughness_texture.is_some() && names(&|m| m.metallic_roughness_texture).is_empty() {
        return Err(err(format!(
            "metallic_roughness_texture = {:?} does nothing: no targeted material has a metallic-roughness texture; remove it",
            dto.metallic_roughness_texture.as_deref().unwrap_or("")
        )));
    }
    let roughness = dto.roughness.map(|v| material_roughness_check(source, entity_name, v.0)).transpose()?;
    let metalness = dto.metalness.map(|v| material_metalness_check(source, entity_name, v.0)).transpose()?;
    Ok(crate::material::FactorOverride {
        base_color: dto.base_color,
        roughness,
        metalness,
        drop_base_color_texture: drop_bc,
        drop_metallic_roughness_texture: drop_mr,
    })
}

/// WP-B2 / WP-I1: resolve `[entity.material]` on a glTF model entity.
pub(super) fn resolve_model_material(
    dto: &MaterialDto,
    entity_name: &str,
    model_path: &str,
    model: &GltfModelRef,
    style: &str,
    source: &str,
) -> Result<crate::material::ModelOverrides, String> {
    let toon_flat = style != "pbr";
    let allowed_list = if toon_flat { MODEL_MATERIAL_KEYS_TOON_FLAT } else { MODEL_MATERIAL_KEYS };
    let allowed: Vec<&str> = allowed_list.split(", ").collect();
    let check_keys = |d: &MaterialDto, table: &str| -> Result<(), String> {
        if let Some(key) = d.set_keys().into_iter().find(|k| !allowed.contains(k)) {
            if toon_flat && MODEL_MATERIAL_KEYS.split(", ").any(|k| k == key) {
                return Err(format!(
                    "{source}: entity {entity_name:?} (model {model_path:?}): {table} {key} only applies to style \"pbr\" (the {style} re-materialing derives its bands from the base colour and base-colour texture and keeps no other StandardMaterial field); in {style} a model takes only: {MODEL_MATERIAL_KEYS_TOON_FLAT}"
                ));
            }
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): {table} {key} does not apply to a glTF model (its emissive, transmission, sidedness and image maps come from the .glb); a model takes only these overrides: {allowed_list}"
            ));
        }
        Ok(())
    };
    check_keys(dto, "[entity.material]")?;
    let all_targets: Vec<usize> = (0..model.materials.len()).collect();
    let resolve_one = |d: &MaterialDto, targets: &[usize], table: &str| -> Result<crate::material::MaterialOverride, String> {
        let knobs = resolve_standard_knobs(d, entity_name, source)?;
        check_layer_partners(&knobs, entity_name, source, model.has_clearcoat, model.has_anisotropy)?;
        if knobs.anisotropy_on() && !model.primitives_without_tangents.is_empty() {
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): {table} anisotropy_strength needs mesh tangents, and {} of the model's primitives have none (no TANGENT attribute and no normal texture, so Bevy's loader generates none): {}; re-export the model with tangents or remove anisotropy_strength",
                model.primitives_without_tangents.len(),
                model.primitives_without_tangents.join(", ")
            ));
        }
        if knobs.emissive_exposure_weight.is_some() && !model.has_emission {
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): {table} emissive_exposure_weight is inert: no material of the model emits (every emissiveFactor is zero); remove it"
            ));
        }
        if knobs.is_unlit() {
            let others: Vec<&str> = d
                .set_keys()
                .into_iter()
                .filter(|k| !matches!(*k, "unlit" | "fog_enabled" | "base_color" | "base_color_texture" | "per_material"))
                .collect();
            if !others.is_empty() {
                return Err(format!(
                    "{source}: entity {entity_name:?} (model {model_path:?}): {table} unlit = true outputs the base colour only, so {} would do nothing; remove them or unlit",
                    others.join(", ")
                ));
            }
        }
        let factors = resolve_factor_override(d, entity_name, model_path, model, targets, table, source)?;
        Ok(crate::material::MaterialOverride { knobs, factors })
    };
    let all = resolve_one(dto, &all_targets, "[entity.material]")?;
    let mut per_material: Vec<(usize, crate::material::MaterialOverride)> = Vec::new();
    for (key, sub) in dto.per_material.iter().flatten() {
        let table = format!("[entity.material.per_material.{key:?}]");
        let index = resolve_material_selector(key, model, entity_name, model_path, source)?;
        if sub.per_material.is_some() {
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): {table} cannot nest per_material (it already targets one material)"
            ));
        }
        check_keys(sub, &table)?;
        if sub.set_keys().is_empty() {
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): {table} is empty; set at least one key or remove it"
            ));
        }
        if let Some((_, _)) = per_material.iter().find(|(i, _)| *i == index) {
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): {table} targets material #{index}, which another per_material entry already targets (a name and its \"#<index>\" are the same material); merge them"
            ));
        }
        per_material.push((index, resolve_one(sub, &[index], &table)?));
    }
    per_material.sort_by_key(|(i, _)| *i);
    let out = crate::material::ModelOverrides { all, per_material, animated: false };
    // The merged table of every material must hold the layer rules too
    // (a per-material unlit next to a table-wide roughness, ...).
    for (i, m) in &out.per_material {
        let merged = out.for_material(Some(*i));
        if merged.knobs.is_unlit() && (merged.factors.roughness.is_some() || merged.factors.metalness.is_some() || merged.factors.drop_metallic_roughness_texture.is_some()) {
            return Err(format!(
                "{source}: entity {entity_name:?} (model {model_path:?}): material #{i} ends up unlit = true with roughness / metalness / metallic_roughness_texture set (table-wide or per material), which unlit ignores; remove one of them"
            ));
        }
        let _ = m;
    }
    Ok(out)
}

/// WP-B2: the inert-knob rules shared by shape materials and glTF
/// overrides: a knob that only shapes a layer which is off in the same
/// table is a hard error. `file_may_have` = the model's own materials
/// may switch the layer on (a glTF file with the extension), so the
/// partner knob is not inert there.
pub(super) fn check_layer_partners(
    knobs: &crate::material::StandardKnobs,
    entity_name: &str,
    source: &str,
    file_has_clearcoat: bool,
    file_has_anisotropy: bool,
) -> Result<(), String> {
    if knobs.clearcoat_perceptual_roughness.is_some()
        && !knobs.clearcoat_on()
        && !(file_has_clearcoat && knobs.clearcoat.is_none())
    {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] clearcoat_perceptual_roughness is inert without clearcoat > 0 (it shapes the clearcoat layer, and there is none); set clearcoat > 0 or remove clearcoat_perceptual_roughness"
        ));
    }
    if knobs.anisotropy_rotation.is_some()
        && !knobs.anisotropy_on()
        && !(file_has_anisotropy && knobs.anisotropy_strength.is_none())
    {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] anisotropy_rotation is inert without anisotropy_strength > 0 (it turns the stretched highlight, and there is none); set anisotropy_strength > 0 or remove anisotropy_rotation"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scalar knob validators, shared by `resolve_material` and by `param`
// tracks on `entity.<name>.material.<key>` (`scene_file::params`).
// ---------------------------------------------------------------------------

/// A `[entity.material]` knob that must be finite and in [lo, hi].
pub(super) fn material_ranged(
    source: &str,
    entity_name: &str,
    label: &str,
    v: f32,
    lo: f32,
    hi: f32,
) -> Result<f32, String> {
    if !v.is_finite() || v < lo || v > hi {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] {label} must be finite and in [{lo}, {hi}], got {v}"
        ));
    }
    Ok(v)
}

/// `[entity.material] roughness`: [0, 1].
pub(super) fn material_roughness_check(source: &str, entity_name: &str, v: f32) -> Result<f32, String> {
    material_ranged(source, entity_name, "roughness", v, 0.0, 1.0)
}

/// `[entity.material] metalness`: [0, 1].
pub(super) fn material_metalness_check(source: &str, entity_name: &str, v: f32) -> Result<f32, String> {
    material_ranged(source, entity_name, "metalness", v, 0.0, 1.0)
}

/// `[entity.material] anisotropy_rotation`: radians, finite and in
/// [-2 pi, 2 pi] (a value outside that range is almost certainly
/// degrees).
pub(super) fn material_anisotropy_rotation_check(source: &str, entity_name: &str, v: f32) -> Result<f32, String> {
    let tau = std::f32::consts::TAU;
    if !v.is_finite() || !(-tau..=tau).contains(&v) {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] anisotropy_rotation is in RADIANS (Bevy's unit) and must be finite and in [-2 pi, 2 pi], got {v}"
        ));
    }
    Ok(v)
}

/// Upper bound of each `emissive` channel (the emissive map's
/// `strength` bound).
pub(super) const MAX_EMISSIVE: f32 = 100_000.0;

/// `[entity.material] emissive`: linear RGB, each finite and in
/// [0, MAX_EMISSIVE].
pub(super) fn material_emissive_check(source: &str, entity_name: &str, c: [f32; 3]) -> Result<[f32; 3], String> {
    if c.iter().any(|v| !v.is_finite() || *v < 0.0 || *v > MAX_EMISSIVE) {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] emissive is LINEAR RGB radiance (Bevy LinearRgba); every channel must be finite and in [0, {MAX_EMISSIVE}], got {c:?}"
        ));
    }
    Ok(c)
}

/// `[entity.material] thickness`: finite and >= 0.
pub(super) fn material_thickness_check(source: &str, entity_name: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] thickness must be finite and >= 0, got {v}"
        ));
    }
    Ok(v)
}

/// `[entity.material] ior`: finite and > 0.
pub(super) fn material_ior_check(source: &str, entity_name: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!(
            "{source}: entity {entity_name:?} [entity.material] ior must be finite and > 0, got {v}"
        ));
    }
    Ok(v)
}
