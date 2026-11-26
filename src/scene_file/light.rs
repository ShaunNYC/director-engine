use super::*;

/// Distinct light cookie images a scene may use: Bevy's clustered-decal
/// texture array, which carries cookies, is declared `binding_array<_, 8u>`
/// in `mesh_view_bindings.wesl` and in the forked fog shader.
pub(super) const MAX_DISTINCT_COOKIES: usize = 8;

/// Light kind, from the TOML `kind` string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightKind {
    Point,
    Directional,
    /// A cone light: `position` + `direction` (the cone axis), with
    /// `range`, `inner_angle`, `outer_angle`. Style "pbr" only.
    Spot,
    /// WP-B3: Bevy's rectangular area light (`bevy_light::RectLight`):
    /// `position` + `direction` (the way the lit face points), `width`
    /// / `height` in metres, `intensity` in lumens, `color`, `range`.
    /// No shadows (Bevy 0.20.1 has no rect-light shadow maps). Style
    /// "pbr" only.
    Rect,
}

impl LightKind {
    /// The TOML `kind` string.
    pub fn name(&self) -> &'static str {
        match self {
            LightKind::Point => "point",
            LightKind::Directional => "directional",
            LightKind::Spot => "spot",
            LightKind::Rect => "rect",
        }
    }
}

/// WP-B3: Bevy's percentage-closer soft shadows on one light
/// (`experimental_pbr_pcss`). `Off` = hard shadows (Bevy's default).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum SoftShadows {
    #[default]
    Off,
    /// Point / spot: `soft_shadows_enabled`; the penumbra follows the
    /// light's `radius`.
    On,
    /// Directional: `soft_shadow_size`, the light's size (Bevy: in
    /// world units of the light's shadow projection).
    Size(f32),
}

/// One `[[light]]` after validation. A point light is positioned
/// (`position`) and its `intensity` is in candela-ish units like the
/// demo's 600; a directional light has no position — it shines along
/// `direction` (the direction the light travels, unit-normalized at
/// parse; see the header docs) — and its `intensity` is illuminance in
/// lux (Bevy `DirectionalLight::illuminance`; 10000 is Bevy's default
/// daylight). The unused field is `None` on each kind, never a dummy
/// value, so no consumer can mistake a placeholder for a position.
/// `shadows` is directional-only: `true` enables Bevy cascaded shadow
/// maps on that light (`DirectionalLight::shadow_maps_enabled`),
/// `false` (the default) is the old behavior. On a point light the key
/// is a parse-time hard error (see `convert`): point lights already
/// always cast shadows in this engine, so the field would be
/// meaningless there.
///
/// `volumetric` is directional-only too (loop 9): `true` marks the
/// light as a volumetric light (`bevy_light::VolumetricLight`), so it
/// scatters inside the `[volumetrics]` fog volume and draws light
/// shafts. It requires `shadows = true` on the same light (Bevy's
/// `VolumetricLight` needs a shadow map to attenuate the shafts —
/// without one there is nothing to carve the shaft out of) and a
/// `[volumetrics]` table with `enabled` (the default) — otherwise
/// the marker would be a silent no-op, and both cases are hard
/// errors in `convert`. On a point light `volumetric = true` needs
/// only the enabled table: point lights are shadowed by default and
/// the fog raymarch samples their cubemaps (see `fog_noise` docs and
/// docs/mechanisms.md "Volumetric point lights and density noise").
///
/// `cascades` / `cascade_first_far` / `cascade_max_distance` /
/// `cascade_overlap` / `shadow_map_size` are directional-only too
/// (loop 10): they steer Bevy's cascaded shadow maps on that light.
/// All five are `None` when absent (Bevy defaults stand — the
/// `#[require]` `CascadeShadowConfig` and the init-resourced
/// `DirectionalLightShadowMap` are left untouched); a `Some` value
/// is used verbatim at spawn. `shadow_map_size` is a GLOBAL resource,
/// so `convert` proves at most one distinct value is set across all
/// directional lights (a conflict is a hard error). On a point light
/// every one of the five is a parse-time hard error.
#[derive(Clone, Debug)]
pub struct SceneLight {
    pub kind: LightKind,
    pub position: Option<[f32; 3]>,
    pub direction: Option<[f32; 3]>,
    pub intensity: f32,
    pub shadows: bool,
    pub volumetric: bool,
    pub cascades: Option<u32>,
    pub cascade_first_far: Option<f32>,
    pub cascade_max_distance: Option<f32>,
    pub cascade_overlap: Option<f32>,
    pub shadow_map_size: Option<u32>,
    /// Many-lights extras (colour, range, radius, shadow budget
    /// verdict, instance index); `Default` = the old light.
    pub extras: crate::many_lights::LightExtras,
    /// Point / spot: Bevy `range` in metres (`None` = Bevy default 20).
    pub range: Option<f32>,
    /// Spot only: cone angles in DEGREES (`None` on other kinds).
    pub inner_angle: Option<f32>,
    pub outer_angle: Option<f32>,
    /// `[light.cookie]`: the baked projected mask (`None` = no cookie).
    pub cookie: Option<std::sync::Arc<crate::cookie::LightCookie>>,
    /// `[[light]] name` (the row's name; instances of a `count` row
    /// share it and differ by `extras.instance`). `None` = unnamed
    /// (not addressable by `param` tracks).
    pub name: Option<String>,
    /// WP-B3, rect only: `[width, height]` in metres (`None` on other
    /// kinds).
    pub rect_size: Option<[f32; 2]>,
    /// WP-B3: Bevy `contact_shadows_enabled` on this light (needs the
    /// camera's `[shadows] contact = true`).
    pub contact_shadows: bool,
    /// WP-B3: percentage-closer soft shadows on this light.
    pub soft_shadows: SoftShadows,
    /// WP-B3, directional only: Bevy `SunDisk` for `[atmosphere]`
    /// (`[angular size in degrees, intensity]`); `None` = Bevy's
    /// default (`SunDisk::EARTH`).
    pub sun_disk: Option<[f32; 2]>,
}

/// Runtime marker on a spawned light that has a `name`: the row name
/// plus the instance index for an expanded `count` row (`None` for a
/// single light). `param` tracks find their lights through it.
#[derive(Component, Clone, Debug)]
pub struct SceneLightName {
    pub row: String,
    pub instance: Option<u32>,
}

/// One `[[light]]` table (see `SceneLight` for the per-kind rules).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
// `convert` rejects any key left in `unknown`, so the table denies
// unknown keys in effect; the schema says so.
#[cfg_attr(not(target_arch = "wasm32"), schemars(deny_unknown_fields))]
pub(super) struct LightDto {
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_LIGHT_KINDS))))]
    pub(super) kind: String,
    /// Point, spot and rect lights: world position [x, y, z] (the
    /// centre of a `count` row). A directional light has no position:
    /// giving one is a hard error.
    #[serde(default)]
    pub(super) position: Option<[FlexF32; 3]>,
    /// Directional, spot and rect lights: the direction the light
    /// travels / points [x, y, z] (non-zero; normalised). Required on a
    /// spot; a hard error on a point light.
    #[serde(default)]
    pub(super) direction: Option<[FlexF32; 3]>,
    pub(super) intensity: FlexF32,
    /// Directional lights only: `true` = cast shadows (Bevy cascaded
    /// shadow maps). Default `false`. Point and spot lights always
    /// cast shadows (point lights subject to `[lighting]
    /// max_shadowed_point_lights`), so the key on them is a hard error,
    /// not silently ignored (see `convert`).
    #[serde(default)]
    pub(super) shadows: Option<bool>,
    /// Directional, point and spot lights: `true` = this light is a
    /// volumetric light (`VolumetricLight`) that scatters inside the
    /// `[volumetrics]` fog volume. Default `false`. Needs a
    /// `[volumetrics]` table (hard error when absent; `[volumetrics]
    /// enabled = false` switches every marker off); a directional light
    /// also needs `shadows = true` on the same light.
    #[serde(default)]
    pub(super) volumetric: Option<bool>,
    /// Directional lights only (loop 10): cascaded-shadow-map
    /// configuration. All five default to Bevy's defaults when
    /// absent (`cascades` 4, first far bound 10, max distance 150,
    /// overlap 0.2, map size 2048) and are hard errors on a point
    /// light, and hard errors without `shadows = true` on the same
    /// light (without a shadow map there is nothing to configure).
    /// Ranges are validated in `convert` (see there); they mirror
    /// `CascadeShadowConfigBuilder`'s own asserts, surfaced as
    /// parse errors instead of panics.
    #[serde(default)]
    pub(super) cascades: Option<u32>,
    #[serde(default)]
    pub(super) cascade_first_far: Option<FlexF32>,
    #[serde(default)]
    pub(super) cascade_max_distance: Option<FlexF32>,
    #[serde(default)]
    pub(super) cascade_overlap: Option<FlexF32>,
    #[serde(default)]
    pub(super) shadow_map_size: Option<u32>,
    /// Spot lights only: cone angles in degrees, measured from the
    /// spot's axis. `outer_angle` in (0, 90) (default 45), `inner_angle`
    /// in [0, outer_angle] (default 0); full intensity inside the inner
    /// cone, smooth falloff to zero at the outer cone.
    #[serde(default)]
    pub(super) inner_angle: Option<FlexF32>,
    #[serde(default)]
    pub(super) outer_angle: Option<FlexF32>,
    /// WP-B3, rect lights only: the rectangle's size in metres along
    /// its local X (`width`) and Y (`height`), each finite and > 0.
    /// Default 1.0 each (Bevy's `RectLight` default).
    #[serde(default)]
    pub(super) width: Option<FlexF32>,
    #[serde(default)]
    pub(super) height: Option<FlexF32>,
    /// WP-B3: point / spot / directional: `true` = Bevy contact
    /// shadows from this light (screen-space ray march toward the
    /// light). Needs `[shadows] contact = true`; pbr only.
    #[serde(default)]
    pub(super) contact_shadows: Option<bool>,
    /// WP-B3: point / spot: `true` = percentage-closer soft shadows
    /// whose penumbra follows the light's `radius` (which must be
    /// > 0).
    #[serde(default)]
    pub(super) soft_shadows: Option<bool>,
    /// WP-B3: directional: percentage-closer soft shadows with this
    /// light size (finite and > 0); needs `shadows = true`.
    #[serde(default)]
    pub(super) soft_shadow_size: Option<FlexF32>,
    /// WP-B3: directional, with `[atmosphere]`: the visible sun disk's
    /// angular diameter in degrees, [0, 10] (Bevy `SunDisk`; default
    /// Earth's 0.533).
    #[serde(default)]
    pub(super) sun_disk_angle: Option<FlexF32>,
    /// WP-B3: directional, with `[atmosphere]`: the sun disk's
    /// brightness multiplier, finite and >= 0 (0 hides the disk;
    /// default 1.0).
    #[serde(default)]
    pub(super) sun_disk_intensity: Option<FlexF32>,
    /// Any light kind, any style (toon / flat via the light loop; inert
    /// on wire's unlit faces): `[light.cookie]`, a projected
    /// mask (see `crate::cookie`).
    #[serde(default)]
    pub(super) cookie: Option<crate::cookie::CookieDto>,
    /// Optional name, unique among the scene's lights, so `param`
    /// tracks can address this light (`light.<name>.<property>`).
    /// Must be non-empty and must not contain `#` (reserved for the
    /// instance suffix: a `count` row named "lamps" expands to
    /// "lamps#0", "lamps#1", ...; `light.lamps.*` addresses the whole
    /// row, `light.lamps#2.*` one instance). Declared before the two
    /// flattened fields below, so serde claims the key here.
    #[serde(default)]
    pub(super) name: Option<String>,
    /// Many-lights knobs (`color`, `range`, `radius`, `count` +
    /// `placement`, variation, `shadow_priority`): see `many_lights`.
    #[serde(flatten)]
    pub(super) keys: crate::many_lights::LightKeysDto,
    /// Every key no field above claimed (serde hands flattened entries
    /// to `keys` first); non-empty is a hard error in `convert`.
    #[serde(flatten)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(skip))]
    pub(super) unknown: std::collections::BTreeMap<String, toml::Value>,
}

pub(super) const VALID_LIGHT_KINDS: &str = "point, directional, spot, rect";

// ---------------------------------------------------------------------------
// Knob validators, shared by `convert` and by `param` tracks
// (`scene_file::params`).
// ---------------------------------------------------------------------------

/// `[[light]] range`: finite and > 0 metres.
pub(super) fn light_range_check(source: &str, kind: &str, r: f32) -> Result<f32, String> {
    if !r.is_finite() || r <= 0.0 {
        return Err(format!(
            "{source}: light kind {kind:?}: `range` must be finite and > 0 metres, got {r}"
        ));
    }
    Ok(r)
}

/// `[[light]] direction` (directional / spot): non-zero and finite;
/// returns the unit direction (`d / |d|`, the form every consumer gets).
pub(super) fn light_direction_check(source: &str, kind: &str, d: [f32; 3]) -> Result<[f32; 3], String> {
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !len.is_finite() || len == 0.0 {
        return Err(format!(
            "{source}: light kind {kind:?}: direction {d:?} is not a usable direction; give a non-zero, finite [x, y, z]"
        ));
    }
    Ok([d[0] / len, d[1] / len, d[2] / len])
}

/// Spot `outer_angle`: in (0, 90) degrees.
pub(super) fn spot_outer_angle_check(source: &str, a: f32) -> Result<f32, String> {
    if a.is_finite() && a > 0.0 && a < 90.0 {
        return Ok(a);
    }
    Err(format!(
        "{source}: light kind \"spot\": `outer_angle` must be in (0, 90) degrees, got {a}"
    ))
}

/// Spot `inner_angle`: in [0, outer] degrees.
pub(super) fn spot_inner_angle_check(source: &str, a: f32, outer: f32) -> Result<f32, String> {
    if a.is_finite() && a >= 0.0 && a <= outer {
        return Ok(a);
    }
    Err(format!(
        "{source}: light kind \"spot\": `inner_angle` must be in [0, outer_angle = {outer}] degrees, got {a}"
    ))
}

/// Rect `width` / `height`: finite and > 0 metres.
pub(super) fn rect_size_check(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && v > 0.0 {
        return Ok(v);
    }
    Err(format!(
        "{source}: light kind \"rect\": `{key}` must be finite and > 0 metres, got {v}"
    ))
}

/// Directional `soft_shadow_size`: finite and > 0.
pub(super) fn soft_shadow_size_check(source: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && v > 0.0 {
        return Ok(v);
    }
    Err(format!(
        "{source}: light kind \"directional\": `soft_shadow_size` must be finite and > 0 (the light's size; 0 would be hard shadows — remove the key instead), got {v}"
    ))
}

/// Directional `sun_disk_angle`: degrees in [0, 10].
pub(super) fn sun_disk_angle_check(source: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && (0.0..=10.0).contains(&v) {
        return Ok(v);
    }
    Err(format!(
        "{source}: light kind \"directional\": `sun_disk_angle` must be in [0, 10] degrees (the sun disk's angular diameter; Earth's sun is 0.533), got {v}"
    ))
}

/// Directional `sun_disk_intensity`: finite and >= 0.
pub(super) fn sun_disk_intensity_check(source: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && v >= 0.0 {
        return Ok(v);
    }
    Err(format!(
        "{source}: light kind \"directional\": `sun_disk_intensity` must be finite and >= 0 (0 hides the disk), got {v}"
    ))
}
