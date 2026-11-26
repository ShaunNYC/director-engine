use super::*;

/// The `[water]` table (loop 10): a water surface — a subdivided
/// plane displaced per frame by CPU Gerstner waves, with a
/// `StandardMaterial` using Bevy's screen-space specular transmission
/// (ior 1.33) for refraction and the PBR specular term for reflection.
/// Every field is optional; each defaults independently to
/// `WaterSettings::default()` (see `water.rs`). `enabled = false` is
/// the off switch: the table parses and is otherwise inert. Ranges are
/// validated in `resolve_water` with hard errors naming the knob and
/// the rule; unknown keys are a hard error (`deny_unknown_fields` — a
/// silently ignored knob would be a silently ignored water decision).
/// PBR only (see `resolve_water`): the toon/flat custom shaders have
/// no transmission/refraction model, so a `[water]` table on a non-PBR
/// scene is a hard error, never a silent flat plane.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct WaterDto {
    /// Master switch, default `true` (table present = on).
    #[serde(default)]
    enabled: Option<bool>,
    /// Water surface centre [x, y, z], default [0, 0, 0]. Each
    /// component must be finite.
    #[serde(default)]
    center: Option<[FlexF32; 3]>,
    /// Water surface size: [size] (square) or [x, z] in metres,
    /// default [20, 20]. Each side must be finite and > 0.
    #[serde(default)]
    size: Option<Vec<FlexF32>>,
    /// Grid subdivisions per side, default 64. Must be an integer in
    /// 8..=128 (fewer = faceted waves; more = slower CPU update).
    #[serde(default)]
    segments: Option<u32>,
    /// Deep-water color, sRGB [r, g, b], default [10, 60, 74] (dark
    /// teal). Tints the transmitted light.
    #[serde(default)]
    color: Option<[u8; 3]>,
    /// `StandardMaterial::perceptual_roughness`, default 0.08.
    /// Finite and in [0, 1].
    #[serde(default)]
    roughness: Option<FlexF32>,
    /// `StandardMaterial::specular_transmission`, default 1.0.
    /// Finite and in [0, 1]. 0 = the surface is opaque (still wavy —
    /// a still-useful dark-water look, but it no longer refracts).
    #[serde(default)]
    transmission: Option<FlexF32>,
    /// `StandardMaterial::thickness` in metres, default 0.6. Finite
    /// and >= 0.
    #[serde(default)]
    thickness: Option<FlexF32>,
    /// `StandardMaterial::ior`, default 1.33 (water). Finite and > 0.
    #[serde(default)]
    ior: Option<FlexF32>,
    /// `StandardMaterial::attenuation_color`, sRGB [r, g, b]. Default
    /// = the water `color` (transmitted light is tinted toward it).
    #[serde(default)]
    attenuation_color: Option<[u8; 3]>,
    /// `StandardMaterial::attenuation_distance` in metres. Default
    /// 2.0. Finite and > 0. `None` in the resolved settings means
    /// Bevy's default (infinity — no absorption); there is no TOML
    /// spelling for infinity, so the knob cannot select it.
    #[serde(default)]
    attenuation_distance: Option<FlexF32>,
    /// Primary wave amplitude in metres, default 0.12. Finite and
    /// >= 0 (0 = flat water — the surface still refracts, it just
    /// does not move).
    #[serde(default)]
    wave_amplitude: Option<FlexF32>,
    /// Primary wavelength in metres, default 2.5. Finite and > 0.
    #[serde(default)]
    wave_length: Option<FlexF32>,
    /// Wave phase speed in metres per second, default 1.2. Finite
    /// and >= 0 (0 = frozen waves).
    #[serde(default)]
    wave_speed: Option<FlexF32>,
    /// Primary wave travel direction [x, z], default [1.0, 0.3].
    /// Must be finite and non-zero (normalized at resolve).
    #[serde(default)]
    wave_direction: Option<[FlexF32; 2]>,
}

/// Resolve the optional `[water]` table into the [`WaterSettings`]
/// the spawn code reads (loop 10). `None` (or `enabled = false`) =
/// no water. PBR only: the toon/flat custom shaders have no
/// transmission/refraction model and no env-map sampling, so a table
/// on a non-PBR scene is a hard error (the `[gi]`-on-non-PBR
/// precedent), never a silent flat plane. Every knob is range-validated
/// with a hard error naming the knob and the rule.
pub(super) fn resolve_water(
    dto: Option<WaterDto>,
    style: &str,
    source: &str,
) -> Result<Option<WaterSettings>, String> {
    let Some(dto) = dto else {
        return Ok(None);
    };
    if style != "pbr" {
        return Err(format!(
            "{source}: [water] only applies to style \"pbr\"; this scene uses style {style:?} — the toon/flat shaders have no transmission/refraction model, so a water surface would be silently meaningless there. Remove the [water] table or switch the scene to pbr"
        ));
    }
    if !dto.enabled.unwrap_or(true) {
        return Ok(None);
    }
    let mut s = WaterSettings::default();
    let ranged = |label: &str, v: Option<FlexF32>, lo: f32, hi: f32| -> Result<Option<f32>, String> {
        let Some(v) = v.map(|f| f.0) else {
            return Ok(None);
        };
        if !v.is_finite() || v < lo || v > hi {
            return Err(format!(
                "{source}: [water] {label} must be finite and in [{lo}, {hi}], got {v}"
            ));
        }
        Ok(Some(v))
    };
    if let Some(c) = dto.center {
        let c = [c[0].0, c[1].0, c[2].0];
        if c.iter().any(|v| !v.is_finite()) {
            return Err(format!(
                "{source}: [water] center must be finite [x, y, z], got {c:?}"
            ));
        }
        s.center = c;
    }
    if let Some(size) = dto.size {
        let size: Vec<f32> = size.iter().map(|f| f.0).collect();
        let resolved = match size.as_slice() {
            [v] => [*v, *v],
            [x, z] => [*x, *z],
            _ => {
                return Err(format!(
                    "{source}: [water] size needs 1 value [size] or 2 values [x, z], got {size:?}"
                ));
            }
        };
        if resolved.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(format!(
                "{source}: [water] size must be finite and > 0 on every side (a zero/negative side is a degenerate plane), got {resolved:?}"
            ));
        }
        s.size = resolved;
    }
    if let Some(seg) = dto.segments {
        if !(8..=128).contains(&seg) {
            return Err(format!(
                "{source}: [water] segments must be an integer in 8..=128 (grid subdivisions per side), got {seg}"
            ));
        }
        s.segments = seg;
    }
    if let Some(c) = dto.color {
        s.color = c;
    }
    if let Some(v) = ranged("roughness", dto.roughness, 0.0, 1.0)? {
        s.roughness = v;
    }
    if let Some(v) = ranged("transmission", dto.transmission, 0.0, 1.0)? {
        s.transmission = v;
    }
    if let Some(v) = dto.thickness.map(|f| f.0) {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: [water] thickness must be finite and >= 0, got {v}"
            ));
        }
        s.thickness = v;
    }
    if let Some(v) = dto.ior.map(|f| f.0) {
        if !v.is_finite() || v <= 0.0 {
            return Err(format!(
                "{source}: [water] ior must be finite and > 0, got {v}"
            ));
        }
        s.ior = v;
    }
    // Attenuation color defaults to the (resolved) water color.
    s.attenuation_color = dto.attenuation_color.unwrap_or(s.color);
    if let Some(v) = dto.attenuation_distance.map(|f| f.0) {
        if !v.is_finite() || v <= 0.0 {
            return Err(format!(
                "{source}: [water] attenuation_distance must be finite and > 0, got {v}"
            ));
        }
        s.attenuation_distance = Some(v);
    }
    if let Some(v) = dto.wave_amplitude.map(|f| f.0) {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: [water] wave_amplitude must be finite and >= 0, got {v}"
            ));
        }
        s.wave_amplitude = v;
    }
    if let Some(v) = dto.wave_length.map(|f| f.0) {
        if !v.is_finite() || v <= 0.0 {
            return Err(format!(
                "{source}: [water] wave_length must be finite and > 0, got {v}"
            ));
        }
        s.wave_length = v;
    }
    if let Some(v) = dto.wave_speed.map(|f| f.0) {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: [water] wave_speed must be finite and >= 0, got {v}"
            ));
        }
        s.wave_speed = v;
    }
    if let Some(d) = dto.wave_direction {
        let d = [d[0].0, d[1].0];
        let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if !len.is_finite() || len == 0.0 {
            return Err(format!(
                "{source}: [water] wave_direction {d:?} is not a usable direction; give a non-zero, finite [x, z]"
            ));
        }
        s.wave_direction = [d[0] / len, d[1] / len];
    }
    Ok(Some(s))
}
