use super::*;

/// The `[outline]` table (loop 7): scene-level parameters for the
/// inverted-hull outline shells. Every field is optional; each defaults
/// independently (width 1.06, color black, enabled true). `width` is a
/// scale factor, so it must be > 1.0 (validated in `convert`, with a
/// hard error naming the rule); there is deliberately no upper bound —
/// a thick outline is a legitimate aesthetic choice for an agent.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct OutlineDto {
    #[serde(default)]
    pub(super) width: Option<FlexF32>,
    #[serde(default)]
    pub(super) color: Option<[u8; 3]>,
    #[serde(default)]
    pub(super) enabled: Option<bool>,
}

/// Optional `[style-params]` table (loop 7): the scalar knobs of the
/// toon/flat shaders. Every field is optional; an absent knob is its
/// default (the packs' hard-coded value — see
/// `style::style_param_defaults`). All values accept TOML integers
/// too (`FlexF32`, like `intensity`). Ranges and the shadow<mid
/// ordering rule are validated in `resolve_style_params`, with hard
/// errors naming the knob and the rule.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct StyleParamsDto {
    #[serde(default)]
    toon_shadow_boundary: Option<FlexF32>,
    #[serde(default)]
    toon_mid_boundary: Option<FlexF32>,
    #[serde(default)]
    toon_spec_threshold: Option<FlexF32>,
    #[serde(default)]
    toon_rim_strength: Option<FlexF32>,
    #[serde(default)]
    toon_rim_power: Option<FlexF32>,
    #[serde(default)]
    toon_emissive_strength: Option<FlexF32>,
    #[serde(default)]
    flat_ambient_floor: Option<FlexF32>,
    #[serde(default)]
    flat_diffuse_scale: Option<FlexF32>,
    /// WP9: which lights toon / flat shade from. `"key"` = the single
    /// key-light direction (the pre-WP9 model); `"scene"` = every
    /// scene light through Bevy's clustered light loop. Absent = `"key"`
    /// unless the scene uses a light feature only the loop serves
    /// (spot, cookie, per-light keys, animated light properties), which
    /// selects `"scene"`. Ignored by pbr / wire, like every knob here.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_STYLE_LIGHTS))))]
    lights: Option<String>,
}

/// Values of `[style-params] lights` (WP9).
pub(super) const VALID_STYLE_LIGHTS: &str = "key | scene";

/// The resolved `[style-params] lights` knob (WP9). `None` in
/// `resolve_style_params`' result = the knob is absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LightsKnob {
    Key,
    Scene,
}

/// The `[shader-patch]` table (loop 11): one hook + WGSL snippet +
/// declared uniforms. Unknown keys are a hard error
/// (`deny_unknown_fields`, like `[style-params]` — a typo'd `hook`
/// falling back to no patch would be a silently ignored patch).
/// `uniforms` is a raw TOML table (not `BTreeMap<String, f32>`) so a
/// non-number value gets a named error in `resolve_shader_patch`
/// instead of a bare serde type error, and so an integer value
/// (`tint = 1`) parses exactly like `1.0` (the `FlexF32` idiom).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ShaderPatchDto {
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::shader_patch::KNOWN_HOOKS)))]
    hook: String,
    code: String,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(with = "std::collections::BTreeMap<String, FlexF32>"))]
    uniforms: std::collections::BTreeMap<String, toml::Value>,
}

/// Resolve the optional `[style-params]` table into the [`StyleParams`]
/// the packs read (loop 7). Every knob is range-validated with a hard
/// error naming the knob and the rule; the two band boundaries are
/// also ordering-validated against their RESOLVED values (a knob set
/// alone still has to sit on the right side of the other knob's
/// default). Non-finite values (`inf` / `nan`) are rejected the same
/// way — a TOML float that is not a usable number is not a usable knob.
/// Resolve the optional `[shader-patch]` table (loop 11): convert the
/// TOML uniform values to f32, then hand the whole patch to
/// `shader_patch::validate_patch` (hook, code, uniforms, style). A
/// non-number uniform value is a hard error naming the uniform; an
/// integer value (`tint = 1`) parses exactly like `1.0`.
pub(super) fn resolve_shader_patch(
    dto: Option<ShaderPatchDto>,
    style: &str,
    source: &str,
) -> Result<Option<crate::shader_patch::ShaderPatch>, String> {
    let Some(dto) = dto else {
        return Ok(None);
    };
    let mut uniforms = Vec::new();
    for (name, value) in &dto.uniforms {
        let v = match value {
            toml::Value::Integer(i) => *i as f32,
            toml::Value::Float(f) => *f as f32,
            other => {
                return Err(format!(
                    "{source}: [shader-patch.uniforms] {name:?} must be a number, got {}",
                    other.type_str()
                ));
            }
        };
        uniforms.push((name.clone(), v));
    }
    crate::shader_patch::validate_patch(&dto.hook, &dto.code, &uniforms, style)
        .map(Some)
        .map_err(|e| format!("{source}: {e}"))
}

pub(super) fn resolve_style_params(
    dto: Option<StyleParamsDto>,
    source: &str,
) -> Result<(StyleParams, Option<LightsKnob>), String> {
    use crate::style::style_param_defaults as d;
    let Some(dto) = dto else {
        return Ok((StyleParams::default(), None));
    };
    let lights = match dto.lights.as_deref() {
        None => None,
        Some("key") => Some(LightsKnob::Key),
        Some("scene") => Some(LightsKnob::Scene),
        Some(other) => {
            return Err(format!(
                "{source}: [style-params] lights must be \"key\" (one key-light direction) or \"scene\" (every scene light), got {other:?}"
            ));
        }
    };
    // One knob, one rule: `lo..=hi` (inclusive) unless the message
    // says otherwise. `label` is the TOML key, so the error names the
    // exact line to fix.
    let ranged = |label: &str, v: Option<FlexF32>, lo: f32, hi: f32| -> Result<Option<f32>, String> {
        let Some(v) = v.map(|f| f.0) else {
            return Ok(None);
        };
        if !v.is_finite() || v < lo || v > hi {
            return Err(format!(
                "{source}: [style-params] {label} must be in [{lo}, {hi}], got {v}"
            ));
        }
        Ok(Some(v))
    };
    let toon_shadow_boundary =
        ranged("toon_shadow_boundary", dto.toon_shadow_boundary, 0.0, 1.0)?;
    let toon_mid_boundary =
        ranged("toon_mid_boundary", dto.toon_mid_boundary, 0.0, 1.0)?;
    let toon_spec_threshold =
        ranged("toon_spec_threshold", dto.toon_spec_threshold, 0.0, 1.0)?;
    let toon_rim_strength =
        ranged("toon_rim_strength", dto.toon_rim_strength, 0.0, 1.0)?;
    // Rim power is a falloff exponent: 0 would divide by zero in the
    // shader's pow, so the range is open at the bottom, (0, 64].
    let toon_rim_power = match dto.toon_rim_power.map(|f| f.0) {
        None => None,
        Some(v) if v.is_finite() && v > 0.0 && v <= 64.0 => Some(v),
        Some(v) => {
            return Err(format!(
                "{source}: [style-params] toon_rim_power must be in (0, 64], got {v}"
            ));
        }
    };
    let toon_emissive_strength = ranged(
        "toon_emissive_strength",
        dto.toon_emissive_strength,
        0.0,
        1.0,
    )?;
    let flat_ambient_floor =
        ranged("flat_ambient_floor", dto.flat_ambient_floor, 0.0, 1.0)?;
    let flat_diffuse_scale =
        ranged("flat_diffuse_scale", dto.flat_diffuse_scale, 0.0, 2.0)?;
    // Ordering, on resolved values (an unset knob is its default):
    // the shadow band must end where the mid band begins, i.e. below it.
    let shadow = toon_shadow_boundary.unwrap_or(d::TOON_SHADOW_BOUNDARY);
    let mid = toon_mid_boundary.unwrap_or(d::TOON_MID_BOUNDARY);
    if shadow >= mid {
        return Err(format!(
            "{source}: [style-params] toon_shadow_boundary ({shadow}) must be < toon_mid_boundary ({mid}); the shadow band must end where the mid band begins"
        ));
    }
    Ok((
        StyleParams {
            toon_shadow_boundary,
            toon_mid_boundary,
            toon_spec_threshold,
            toon_rim_strength,
            toon_rim_power,
            toon_emissive_strength,
            flat_ambient_floor,
            flat_diffuse_scale,
            // Final value set in `convert` once the lights are known.
            light_loop: false,
        },
        lights,
    ))
}
