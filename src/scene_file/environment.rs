use super::*;

/// A resolved environment preset: the "place" a scene is set in. One
/// `[environment] preset = "..."` line in the scene file produces one of
/// these, and `setup_scene_file` applies it on top of whatever style pack
/// is active — sky (clear color), sun position/intensity/color, fog and
/// ambient light are place properties, not material properties, so they
/// change in every style from the same scene file.
#[derive(Clone, Debug)]
pub struct Environment {
    pub sky: [u8; 3],
    pub sun_position: [f32; 3],
    pub sun_intensity_scale: f32,
    pub sun_light_color: [u8; 3],
    /// Exponential fog density; 0.0 = no fog component on the camera.
    /// The preset's value is only a default: a scene may override it
    /// with `[environment] fog_density` (loop 8) without changing the
    /// preset — see `EnvironmentDto` and `fog.density-override`.
    pub fog_density: f32,
    pub ambient_brightness: f32,
    /// Optional fog directional-light color (sRGB [r, g, b], opaque):
    /// when set, the fog color gains Bevy's directional-light
    /// inscattering term (`DistanceFog.directional_light_color`), so the
    /// fog glows where the view direction aligns with a directional
    /// light. `None` = Bevy's default (`Color::NONE`, transparent — the
    /// term is off). No shipped preset sets this; it is a per-scene
    /// override from the `[environment]` table (see `EnvironmentDto`).
    /// Note the term still needs a directional light in the view to do
    /// anything, so setting this alone changes nothing visible — pair it
    /// with a `kind = "directional"` light (see
    /// `scenes/fog-glow-dir.toml`); the toon/flat shaders replicate the
    /// term verbatim.
    pub fog_directional_light_color: Option<[u8; 3]>,
    pub sun_disc_color: [u8; 3],
    pub sun_disc_radius: f32,
}

/// A resolved volumetric-fog volume (loop 9): one `[volumetrics]`
/// table in the scene file produces one of these, and
/// `setup_scene_file` applies it as Bevy's `VolumetricFog` (on the
/// camera) + one `FogVolume` entity (a unit cube positioned/scaled by
/// `center`/`size`). The density field is uniform unless
/// `density_noise` attaches a baked, seeded 3D texture whose offset
/// is a pure function of the frame index (`fog_noise`), so the volume
/// is a function of these parameters and the frame alone: no random
/// input, no wall clock. `jitter` is 0.0 unless the table sets it
/// (WP-J3); the forked fog shader reads it as a fraction of one march
/// step and its noise has no frame input, so a set jitter is still a
/// function of the pixel alone.
/// `None` on `ParsedScene` = no `[volumetrics]` table, or
/// `enabled = false`: the camera gets no `VolumetricFog`, no
/// `FogVolume` spawns, and no light gets `VolumetricLight` — the
/// pre-loop-9 pipeline, bit-identical.
#[derive(Clone, Debug)]
pub struct Volumetrics {
    /// `FogVolume.density_factor`: how dark/thick the fog is.
    /// 0.0 = the volume contributes nothing visible (the pass still
    /// runs; `enabled = false` is the real off switch).
    pub density: f32,
    /// `FogVolume.fog_color`, sRGB.
    pub color: [u8; 3],
    /// `FogVolume.absorption`: fraction of light absorbed per step.
    pub absorption: f32,
    /// `FogVolume.scattering`: fraction of light scattered per step.
    pub scattering: f32,
    /// `FogVolume.scattering_asymmetry`: the Henyey-Greenstein `g`
    /// (-1 < g < 1; Bevy's default 0.5). Higher = shafts flare more
    /// when the camera looks toward the light source.
    pub scattering_asymmetry: f32,
    /// `FogVolume.light_tint`, sRGB (nonphysical color multiply).
    pub light_tint: [u8; 3],
    /// `FogVolume.light_intensity` (nonphysical light scale).
    pub light_intensity: f32,
    /// `VolumetricFog.ambient_color`, sRGB.
    pub ambient_color: [u8; 3],
    /// `VolumetricFog.ambient_intensity`.
    pub ambient_intensity: f32,
    /// `VolumetricFog.step_count`: raymarch steps per pixel.
    pub step_count: u32,
    /// WP-J3: `VolumetricFog.jitter` as the fork reads it: the start of
    /// each pixel's march is offset by `jitter` x one step x a static
    /// per-pixel noise (0 = no offset, the old march).
    pub jitter: f32,
    /// `FogVolume` transform translation: the box centre in world
    /// space (the volume is a unit cube scaled by `size`).
    pub center: [f32; 3],
    /// `FogVolume` transform scale: the box size in metres.
    pub size: [f32; 3],
    /// Seeded density texture (`[volumetrics.density_noise]`);
    /// `None` = uniform density, no texture (the old volume).
    pub density_noise: Option<crate::fog_noise::DensityNoise>,
    /// WP-I5: further `FogVolume` boxes (`[[volumetrics.volumes]]`), in
    /// file order, each with its own medium; the camera settings above
    /// are shared. Empty = the single box.
    pub volumes: Vec<FogBox>,
}

/// WP-I5: marker on the `FogVolume` entities of `[[volumetrics.volumes]]`
/// (param tracks on `volumetrics.*` drive the main box only).
#[derive(bevy::prelude::Component, Clone, Copy, Debug)]
pub struct ExtraFogVolume;

/// WP-I5: one extra `FogVolume` box of `[[volumetrics.volumes]]`.
#[derive(Clone, Debug, PartialEq)]
pub struct FogBox {
    pub center: [f32; 3],
    pub size: [f32; 3],
    pub density: f32,
    pub color: [u8; 3],
    pub absorption: f32,
    pub scattering: f32,
    pub scattering_asymmetry: f32,
    pub light_tint: [u8; 3],
    pub light_intensity: f32,
}

/// WP-I5: one `[[volumetrics.volumes]]` entry: a further Bevy
/// `FogVolume` box with its own medium. Same keys and defaults as the
/// box keys of `[volumetrics]`, `center` and `size` required. Unknown
/// keys are a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct FogBoxDto {
    /// Box centre [x, y, z]. Required.
    pub(super) center: [FlexF32; 3],
    /// Box size [x, y, z] in metres, each > 0. Required.
    pub(super) size: [FlexF32; 3],
    /// `FogVolume.density_factor`, default 0.1, >= 0.
    #[serde(default)]
    pub(super) density: Option<FlexF32>,
    /// `FogVolume.fog_color`, sRGB, default white.
    #[serde(default)]
    pub(super) color: Option<[u8; 3]>,
    /// `FogVolume.absorption`, default 0.3, >= 0.
    #[serde(default)]
    pub(super) absorption: Option<FlexF32>,
    /// `FogVolume.scattering`, default 0.3, >= 0.
    #[serde(default)]
    pub(super) scattering: Option<FlexF32>,
    /// `FogVolume.scattering_asymmetry`, default 0.5, in (-1, 1).
    #[serde(default)]
    pub(super) scattering_asymmetry: Option<FlexF32>,
    /// `FogVolume.light_tint`, sRGB, default white.
    #[serde(default)]
    pub(super) light_tint: Option<[u8; 3]>,
    /// `FogVolume.light_intensity`, default 1, >= 0.
    #[serde(default)]
    pub(super) light_intensity: Option<FlexF32>,
}

/// Most extra fog boxes per scene (each is one more fog pass per view).
pub(crate) const MAX_EXTRA_FOG_VOLUMES: usize = 8;

/// WP-I5: resolve `[[volumetrics.volumes]]`.
pub(super) fn resolve_fog_boxes(source: &str, dtos: &[FogBoxDto]) -> Result<Vec<FogBox>, String> {
    if dtos.len() > MAX_EXTRA_FOG_VOLUMES {
        return Err(format!(
            "{source}: [[volumetrics.volumes]] has {} entries; at most {MAX_EXTRA_FOG_VOLUMES} (each box is one more volumetric fog pass per camera)",
            dtos.len()
        ));
    }
    let mut out = Vec::new();
    for (i, d) in dtos.iter().enumerate() {
        let ctx = format!("{source}: [[volumetrics.volumes]] #{i}");
        let nonneg = |name: &str, v: Option<FlexF32>, def: f32| -> Result<f32, String> {
            let v = v.map(|f| f.0).unwrap_or(def);
            if !v.is_finite() || v < 0.0 {
                return Err(format!("{ctx} {name} must be finite and >= 0, got {v}"));
            }
            Ok(v)
        };
        let center = [d.center[0].0, d.center[1].0, d.center[2].0];
        if center.iter().any(|c| !c.is_finite()) {
            return Err(format!("{ctx} center must be finite [x, y, z], got {center:?}"));
        }
        let size = [d.size[0].0, d.size[1].0, d.size[2].0];
        if size.iter().any(|s| !s.is_finite() || *s <= 0.0) {
            return Err(format!("{ctx} size must be finite and > 0 on every side, got {size:?}"));
        }
        let g = d.scattering_asymmetry.map(|f| f.0).unwrap_or(0.5);
        if !g.is_finite() || g <= -1.0 || g >= 1.0 {
            return Err(format!("{ctx} scattering_asymmetry must be finite and in (-1, 1), got {g}"));
        }
        out.push(FogBox {
            center,
            size,
            density: nonneg("density", d.density, 0.1)?,
            color: d.color.unwrap_or([255, 255, 255]),
            absorption: nonneg("absorption", d.absorption, 0.3)?,
            scattering: nonneg("scattering", d.scattering, 0.3)?,
            scattering_asymmetry: g,
            light_tint: d.light_tint.unwrap_or([255, 255, 255]),
            light_intensity: nonneg("light_intensity", d.light_intensity, 1.0)?,
        });
    }
    Ok(out)
}

/// The `[environment]` table: preset + per-scene overrides. Unknown
/// keys are a hard error (`deny_unknown_fields`, like `[style-params]`
/// — a silently ignored knob would be a silently ignored place
/// decision; a typo'd `fog_density` falling back to the preset
/// density is exactly that failure).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct EnvironmentDto {
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PRESETS))))]
    pub(super) preset: String,
    /// Optional fog directional-light color, sRGB [r, g, b]. Omitted =
    /// the preset default (none — Bevy's transparent
    /// `DistanceFog.directional_light_color`). See `Environment`.
    #[serde(default)]
    pub(super) fog_directional_light_color: Option<[u8; 3]>,
    /// Optional fog density override (loop 8): replaces the preset's
    /// density without changing anything else about the preset (sky,
    /// sun, ambient all stay). Omitted = the preset density. Must be
    /// finite and >= 0 (validated in `convert`); 0.0 switches the fog
    /// off entirely (the `DistanceFog` component is only inserted
    /// when the resolved density is > 0). See `Environment`.
    #[serde(default)]
    pub(super) fog_density: Option<FlexF32>,
}

/// The `[gi]` table (loop 9): global illumination. Every field is
/// optional; each defaults independently (`mode = "sky"`,
/// `intensity = 1.0`). Unknown keys are a hard error
/// (`deny_unknown_fields`, like `[style-params]` / `[environment]` —
/// a silently ignored knob would be a silently ignored lighting
/// decision).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct GiDto {
    #[serde(default)]
    pub(super) mode: Option<String>,
    #[serde(default)]
    pub(super) intensity: Option<FlexF32>,
}

/// The `[reflections]` table (loop 10, wave 2): reflections. Every
/// field is optional; each defaults independently to Bevy's
/// `ScreenSpaceReflections::default` values (see
/// `ReflectionsSettings`). Unknown keys are a hard error
/// (`deny_unknown_fields`, like `[gi]` / `[ao]` — a silently ignored
/// knob would be a silently ignored lighting decision). SSR knobs
/// without `ssr = true` are a hard error naming the rule (the bloom
/// precedent: a set knob can never be silently ignored).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ReflectionsDto {
    #[serde(default)]
    ssr: Option<bool>,
    #[serde(default)]
    ssr_min_roughness: Option<[FlexF32; 2]>,
    #[serde(default)]
    ssr_max_roughness: Option<[FlexF32; 2]>,
    #[serde(default)]
    ssr_thickness: Option<FlexF32>,
    #[serde(default)]
    ssr_linear_steps: Option<u32>,
    #[serde(default)]
    ssr_linear_march_exponent: Option<FlexF32>,
    #[serde(default)]
    ssr_bisection_steps: Option<u32>,
    #[serde(default)]
    ssr_use_secant: Option<bool>,
    #[serde(default)]
    ssr_edge_fadeout: Option<[FlexF32; 2]>,
    #[serde(default)]
    probe: Option<ProbeDto>,
}

/// The `[reflections.probe]` sub-table (loop 10, wave 2): one
/// reflection probe. `preset` names the environment preset the probe
/// cubemap is built from; `position` / `size` are the probe box
/// centre and full extents (world units); `falloff` is the per-axis
/// blend ratio inside the box edges (scalar, splatted to all axes);
/// `intensity` is the `EnvironmentMapLight` scale. Unknown keys are
/// a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct ProbeDto {
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PRESETS))))]
    preset: Option<String>,
    #[serde(default)]
    position: Option<[FlexF32; 3]>,
    #[serde(default)]
    size: Option<[FlexF32; 3]>,
    #[serde(default)]
    falloff: Option<FlexF32>,
    #[serde(default)]
    intensity: Option<FlexF32>,
}

/// Resolved `[gi]` settings (loop 9): the scene's GI mode plus its
/// intensity scale. `None` on `ParsedScene` = no `[gi]` table.
#[derive(Clone, Debug)]
pub struct GiSettings {
    /// Only `"sky"` exists (view environment map from the preset);
    /// kept as a String so later modes (`"volume"`, `"ssgi"`) slot
    /// in without a format break.
    pub mode: String,
    /// `EnvironmentMapLight` intensity scale (cd/m^2). Default 1.0.
    pub intensity: f32,
}

/// The `[sky]` table (loop 10): procedural sky — a gradient sky dome
/// with clouds and a sun glow. Every field is optional; each defaults
/// independently (see [`SkySettings`]). Unknown keys are a hard error
/// (`deny_unknown_fields`, like `[style-params]` / `[environment]` —
/// a silently ignored knob would be a silently flat sky).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct SkyDto {
    /// Overhead sky colour, sRGB [r, g, b]. Omitted = the preset sky
    /// darkened by [`crate::sky::ZENITH_DARKEN`] in linear space.
    #[serde(default)]
    pub(super) zenith_color: Option<[u8; 3]>,
    /// Horizon sky colour, sRGB [r, g, b]. Omitted = the preset sky
    /// colour.
    #[serde(default)]
    pub(super) horizon_color: Option<[u8; 3]>,
    /// Sun-glow strength (0..=1). Default
    /// [`crate::sky::DEFAULT_SUN_GLOW`].
    #[serde(default)]
    pub(super) sun_glow: Option<FlexF32>,
    /// Cloud coverage (0..=1). Default
    /// [`crate::sky::DEFAULT_CLOUDS`] (no clouds).
    #[serde(default)]
    pub(super) clouds: Option<FlexF32>,
    /// Cloud noise seed. Default 0.
    #[serde(default)]
    pub(super) cloud_seed: Option<u64>,
    /// Cloud noise cells around the sky (1..=32, integer — the field
    /// tiles, so the seam wraps). Default 4.
    #[serde(default)]
    pub(super) cloud_scale: Option<u32>,
    /// Cloud fBm octaves (1..=8). Default 3.
    #[serde(default)]
    pub(super) cloud_octaves: Option<u32>,
    /// Cloud colour, sRGB [r, g, b]. Default white.
    #[serde(default)]
    pub(super) cloud_color: Option<[u8; 3]>,
}

/// The `[volumetrics]` table (loop 9): Bevy volumetric fog / light
/// shafts (`VolumetricFog` on the camera + one `FogVolume` box).
/// Every field is optional; each defaults independently to Bevy's
/// `FogVolume` / `VolumetricFog` defaults (see `Volumetrics`).
/// `enabled = false` is the off switch for the whole effect: the table
/// parses and is otherwise inert (its other keys and
/// `[[volumetrics.volumes]]` included), and it also switches off the
/// lights' `volumetric = true` markers and reflector `volumetrics`
/// (WP-G), so a shared fragment that marks them can be included by a
/// scene that turns the fog off. Only an ABSENT table next to such a
/// marker is a hard error.
/// Ranges are validated in `convert` with hard errors naming the
/// knob and the rule; unknown keys are a hard error
/// (`deny_unknown_fields` — a silently ignored knob would be a
/// silently ignored volume decision).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct VolumetricsDto {
    /// Master switch, default `true` (table present = on).
    #[serde(default)]
    pub(super) enabled: Option<bool>,
    /// `FogVolume.density_factor`, default 0.1. Finite and >= 0.
    #[serde(default)]
    pub(super) density: Option<FlexF32>,
    /// `FogVolume.fog_color`, sRGB [r, g, b], default white.
    #[serde(default)]
    pub(super) color: Option<[u8; 3]>,
    /// `FogVolume.absorption`, default 0.3. Finite and >= 0.
    #[serde(default)]
    pub(super) absorption: Option<FlexF32>,
    /// `FogVolume.scattering`, default 0.3. Finite and >= 0.
    #[serde(default)]
    pub(super) scattering: Option<FlexF32>,
    /// Henyey-Greenstein `g`, default 0.5. Finite and in (-1, 1):
    /// |g| >= 1 makes the phase denominator hit zero (NaN at
    /// exact alignment), so Bevy's own default range is the law.
    #[serde(default)]
    pub(super) scattering_asymmetry: Option<FlexF32>,
    /// `FogVolume.light_tint`, sRGB [r, g, b], default white.
    #[serde(default)]
    pub(super) light_tint: Option<[u8; 3]>,
    /// `FogVolume.light_intensity`, default 1.0. Finite and >= 0.
    #[serde(default)]
    pub(super) light_intensity: Option<FlexF32>,
    /// `VolumetricFog.ambient_color`, sRGB [r, g, b], default white.
    #[serde(default)]
    pub(super) ambient_color: Option<[u8; 3]>,
    /// `VolumetricFog.ambient_intensity`, default 0.1. Finite and >= 0.
    #[serde(default)]
    pub(super) ambient_intensity: Option<FlexF32>,
    /// `VolumetricFog.step_count`, default 64. Must be >= 1.
    #[serde(default)]
    pub(super) step_count: Option<u32>,
    /// WP-J3: per-pixel dither of the march start, as a fraction of one
    /// step, in (0, 1]. Absent = no dither (the old march). The noise is
    /// static per pixel (no frame input), so frames stay a function of
    /// the frame index.
    #[serde(default)]
    pub(super) jitter: Option<FlexF32>,
    /// `FogVolume` box centre [x, y, z], default [0, 2, 0].
    /// Each component must be finite.
    #[serde(default)]
    pub(super) center: Option<[FlexF32; 3]>,
    /// `FogVolume` box size [x, y, z] in metres, default [30, 8, 30].
    /// Each component must be finite and > 0 (a zero/negative side
    /// is a degenerate box).
    #[serde(default)]
    pub(super) size: Option<[FlexF32; 3]>,
    /// `[volumetrics.density_noise]`: seeded, scrolling 3D density
    /// texture (see `fog_noise`). Absent = uniform density.
    #[serde(default)]
    pub(super) density_noise: Option<crate::fog_noise::DensityNoiseDto>,
    /// WP-I5: `[[volumetrics.volumes]]`: further fog boxes, each with
    /// its own medium (Bevy renders every `FogVolume` a camera with
    /// `VolumetricFog` sees). Default none.
    #[serde(default)]
    pub(super) volumes: Option<Vec<FogBoxDto>>,
}

pub(super) const VALID_PRESETS: &str = "day, sunset, night, foggy";

/// Resolved reflections (loop 10, wave 2): the optional `[reflections]`
/// table. Plain data mirroring Bevy 0.20.1's `ScreenSpaceReflections`
/// fields; the component is built at the spawn site (see
/// [`ReflectionsSettings::ssr_component`]). `None` on `ParsedScene`
/// is impossible — the table is always resolved, default off — so a
/// scene without `[reflections]` renders bit-for-bit as before.
#[derive(Clone, Debug)]
pub struct ReflectionsSettings {
    /// SSR switch. `false` = no `ScreenSpaceReflections` component,
    /// no deferred rendering, no MSAA change.
    pub ssr: bool,
    /// SSR perceptual-roughness fade-in range. Bevy defaults
    /// 0.08..0.12.
    pub ssr_min_roughness: [f32; 2],
    /// SSR perceptual-roughness fade-out range. Bevy defaults
    /// 0.55..0.6.
    pub ssr_max_roughness: [f32; 2],
    /// SSR assumed surface thickness (world units). Bevy default 0.25.
    pub ssr_thickness: f32,
    /// SSR linear raymarch steps. Bevy default 10; must be >= 1.
    pub ssr_linear_steps: u32,
    /// SSR linear-march exponent. Bevy default 1.0.
    pub ssr_linear_march_exponent: f32,
    /// SSR bisection steps after the linear march. Bevy default 5.
    pub ssr_bisection_steps: u32,
    /// SSR secant root refinement. Bevy default true.
    pub ssr_use_secant: bool,
    /// SSR screen-edge fade-out range (fraction of screen dims).
    /// Bevy default 0.0..0.0 (off).
    pub ssr_edge_fadeout: [f32; 2],
    /// Reflection probe (Bevy `LightProbe` + `EnvironmentMapLight`).
    /// `None` = no probe entity.
    pub probe: Option<ProbeSettings>,
}

impl Default for ReflectionsSettings {
    fn default() -> Self {
        Self {
            ssr: false,
            ssr_min_roughness: [0.08, 0.12],
            ssr_max_roughness: [0.55, 0.6],
            ssr_thickness: 0.25,
            ssr_linear_steps: 10,
            ssr_linear_march_exponent: 1.0,
            ssr_bisection_steps: 5,
            ssr_use_secant: true,
            ssr_edge_fadeout: [0.0, 0.0],
            probe: None,
        }
    }
}

impl ReflectionsSettings {
    /// Build Bevy's `ScreenSpaceReflections` component for the
    /// camera from the resolved knobs. `None` when SSR is off — the
    /// caller then inserts nothing (no component, no `Msaa::Off`,
    /// no deferred prepass). Defaults are Bevy's own (see
    /// `ScreenSpaceReflections::default`).
    pub fn ssr_component(&self) -> Option<ScreenSpaceReflections> {
        if !self.ssr {
            return None;
        }
        Some(ScreenSpaceReflections {
            min_perceptual_roughness: self.ssr_min_roughness[0]..self.ssr_min_roughness[1],
            max_perceptual_roughness: self.ssr_max_roughness[0]..self.ssr_max_roughness[1],
            thickness: self.ssr_thickness,
            linear_steps: self.ssr_linear_steps,
            linear_march_exponent: self.ssr_linear_march_exponent,
            bisection_steps: self.ssr_bisection_steps,
            use_secant: self.ssr_use_secant,
            edge_fadeout: self.ssr_edge_fadeout[0]..self.ssr_edge_fadeout[1],
        })
    }
}

/// One reflection probe (loop 10, wave 2): a Bevy `LightProbe` box
/// carrying an `EnvironmentMapLight` cubemap authored from an
/// environment preset's sky colour (same builder as `[gi]`, see
/// `crate::gi::sky_environment_map`). The probe's transform scale IS
/// its box size (Bevy: the probe is a unit cube scaled by the
/// entity's transform); `falloff` is the per-axis blend ratio inside
/// the box edges (Bevy: 0.25 = a 0.75 core at full strength).
#[derive(Clone, Debug)]
pub struct ProbeSettings {
    /// Environment preset the probe cubemap is built from
    /// ("day" | "sunset" | "night" | "foggy"). May differ from the
    /// scene preset — that is the point: a probe can carry a
    /// contrasting sky into one region of the scene.
    pub preset: String,
    /// Probe box centre (world units).
    pub position: [f32; 3],
    /// Probe box size (world units, full extents).
    pub size: [f32; 3],
    /// Per-axis falloff ratio, [0, 0.5]. Default 0.25.
    pub falloff: [f32; 3],
    /// `EnvironmentMapLight` intensity scale (cd/m^2). Default 1.0.
    pub intensity: f32,
}

/// Resolve the optional `[reflections]` table into the
/// [`ReflectionsSettings`] the spawn site reads (loop 10, wave 2).
/// Every knob is validated with a hard error naming the knob and the
/// rule (the `[ao]` / `[gi]` idiom); SSR knobs without `ssr = true`
/// are a hard error, exactly like bloom knobs without `bloom = true`
/// (a set knob can never be silently ignored). Reflections are
/// PBR-only: SSR raymarches the deferred G-buffer the PBR prepass
/// writes, and probes feed the PBR shader's env-map path — the
/// toon/flat custom shaders sample neither, so the table on a
/// non-PBR scene would be silently meaningless. `scene_preset` is the
/// scene's `[environment]` preset name, if any: a probe without its
/// own `preset` inherits it, else "day".
pub(super) fn resolve_reflections(
    dto: Option<ReflectionsDto>,
    style: &str,
    source: &str,
    scene_preset: Option<&str>,
) -> Result<ReflectionsSettings, String> {
    let Some(dto) = dto else {
        return Ok(ReflectionsSettings::default());
    };
    if style != "pbr" {
        return Err(format!(
            "{source}: [reflections] only applies to style \"pbr\"; this scene uses style {style:?} — SSR reads the deferred G-buffer and probes feed the PBR env-map path, neither of which the toon/flat/wire shaders sample, so reflections would be silently meaningless there. Remove the [reflections] table or switch the scene to pbr"
        ));
    }
    let ssr = dto.ssr.unwrap_or(false);
    // Any SSR knob without the switch is a hard error naming the knob.
    let ssr_knob_set = dto.ssr_min_roughness.is_some()
        || dto.ssr_max_roughness.is_some()
        || dto.ssr_thickness.is_some()
        || dto.ssr_linear_steps.is_some()
        || dto.ssr_linear_march_exponent.is_some()
        || dto.ssr_bisection_steps.is_some()
        || dto.ssr_use_secant.is_some()
        || dto.ssr_edge_fadeout.is_some();
    if ssr_knob_set && !ssr {
        return Err(format!(
            "{source}: [reflections] SSR knobs (ssr_min_roughness, ssr_max_roughness, ssr_thickness, ssr_linear_steps, ssr_linear_march_exponent, ssr_bisection_steps, ssr_use_secant, ssr_edge_fadeout) need `ssr = true` — without the switch they would be silently ignored. Add `ssr = true` or remove the knobs"
        ));
    }
    let defaults = ReflectionsSettings::default();
    let range = |name: &str, v: [f32; 2]| -> Result<[f32; 2], String> {
        if !v[0].is_finite() || !v[1].is_finite() || !(0.0..=1.0).contains(&v[0]) || !(0.0..=1.0).contains(&v[1]) || v[0] > v[1] {
            return Err(format!(
                "{source}: [reflections] {name} must be a [lo, hi] pair in [0, 1] with lo <= hi, got [{}, {}]",
                v[0], v[1]
            ));
        }
        Ok(v)
    };
    let ssr_min_roughness = match dto.ssr_min_roughness {
        None => defaults.ssr_min_roughness,
        Some(v) => range("ssr_min_roughness", [v[0].0, v[1].0])?,
    };
    let ssr_max_roughness = match dto.ssr_max_roughness {
        None => defaults.ssr_max_roughness,
        Some(v) => range("ssr_max_roughness", [v[0].0, v[1].0])?,
    };
    let ssr_thickness = match dto.ssr_thickness.map(|f| f.0) {
        None => defaults.ssr_thickness,
        Some(v) if v.is_finite() && v >= 0.0 => v,
        Some(v) => {
            return Err(format!(
                "{source}: [reflections] ssr_thickness must be finite and >= 0 (Bevy: the assumed thickness of depth-buffer fragments, in world units), got {v}"
            ));
        }
    };
    let ssr_linear_steps = match dto.ssr_linear_steps {
        None => defaults.ssr_linear_steps,
        Some(v) if v >= 1 => v,
        Some(v) => {
            return Err(format!(
                "{source}: [reflections] ssr_linear_steps must be >= 1 (Bevy: the number of linear raymarch steps; zero would march nowhere), got {v}"
            ));
        }
    };
    let ssr_linear_march_exponent = match dto.ssr_linear_march_exponent.map(|f| f.0) {
        None => defaults.ssr_linear_march_exponent,
        Some(v) if v.is_finite() && v > 0.0 => v,
        Some(v) => {
            return Err(format!(
                "{source}: [reflections] ssr_linear_march_exponent must be finite and > 0 (Bevy: 1.0 = equidistant steps; higher compresses the early steps), got {v}"
            ));
        }
    };
    let ssr_bisection_steps = dto.ssr_bisection_steps.unwrap_or(defaults.ssr_bisection_steps);
    let ssr_use_secant = dto.ssr_use_secant.unwrap_or(defaults.ssr_use_secant);
    let ssr_edge_fadeout = match dto.ssr_edge_fadeout {
        None => defaults.ssr_edge_fadeout,
        Some(v) => range("ssr_edge_fadeout", [v[0].0, v[1].0])?,
    };
    let probe = match dto.probe {
        None => None,
        Some(p) => {
            let preset = match p.preset {
                Some(name) => {
                    if environment_preset(&name).is_none() {
                        return Err(format!(
                            "{source}: unknown [reflections.probe] preset {name:?}; valid presets: {VALID_PRESETS}"
                        ));
                    }
                    name
                }
                None => scene_preset.unwrap_or("day").to_string(),
            };
            let position = match p.position {
                None => [0.0, 1.0, 0.0],
                Some(v) => {
                    let v = [v[0].0, v[1].0, v[2].0];
                    if !v.iter().all(|x| x.is_finite()) {
                        return Err(format!(
                            "{source}: [reflections.probe] position must be finite, got [{}, {}, {}]",
                            v[0], v[1], v[2]
                        ));
                    }
                    v
                }
            };
            let size = match p.size {
                None => [4.0, 3.0, 4.0],
                Some(v) => {
                    let v = [v[0].0, v[1].0, v[2].0];
                    if !v.iter().all(|x| x.is_finite() && *x > 0.0) {
                        return Err(format!(
                            "{source}: [reflections.probe] size must be finite and > 0 on every axis (the probe box full extents, in world units), got [{}, {}, {}]",
                            v[0], v[1], v[2]
                        ));
                    }
                    v
                }
            };
            let falloff = match p.falloff.map(|f| f.0) {
                None => 0.25,
                Some(v) if v.is_finite() && (0.0..=0.5).contains(&v) => v,
                Some(v) => {
                    return Err(format!(
                        "{source}: [reflections.probe] falloff must be finite and in [0, 0.5] (Bevy: the blend ratio inside the box edges; 0.5 leaves no full-strength core), got {v}"
                    ));
                }
            };
            let intensity = match p.intensity.map(|f| f.0) {
                None => 1.0,
                Some(v) if v.is_finite() && v >= 0.0 => v,
                Some(v) => {
                    return Err(format!(
                        "{source}: [reflections.probe] intensity must be finite and >= 0, got {v}"
                    ));
                }
            };
            Some(ProbeSettings {
                preset,
                position,
                size,
                falloff: [falloff; 3],
                intensity,
            })
        }
    };
    Ok(ReflectionsSettings {
        ssr,
        ssr_min_roughness,
        ssr_max_roughness,
        ssr_thickness,
        ssr_linear_steps,
        ssr_linear_march_exponent,
        ssr_bisection_steps,
        ssr_use_secant,
        ssr_edge_fadeout,
        probe,
    })
}

/// Resolve an environment preset name. Sun positions sit on the -Z side
/// (behind the scene) so a camera looking from +Z sees the sun disc in
/// the sky; the disc itself is placed from this direction in setup.
pub(super) fn environment_preset(name: &str) -> Option<Environment> {
    match name {
        "day" => Some(Environment {
            sky: [135, 206, 235],
            sun_position: [5.0, 9.0, -4.0],
            sun_intensity_scale: 1.0,
            sun_light_color: [255, 244, 220],
            fog_density: 0.0,
            ambient_brightness: 80.0,
            fog_directional_light_color: None,
            sun_disc_color: [255, 244, 200],
            sun_disc_radius: 2.0,
        }),
        "sunset" => Some(Environment {
            sky: [255, 150, 80],
            sun_position: [-9.0, 2.5, -5.0],
            sun_intensity_scale: 1.1,
            sun_light_color: [255, 170, 90],
            fog_density: 0.008,
            ambient_brightness: 90.0,
            fog_directional_light_color: None,
            sun_disc_color: [255, 180, 60],
            sun_disc_radius: 2.4,
        }),
        "night" => Some(Environment {
            sky: [12, 16, 38],
            sun_position: [7.0, 8.0, -6.0],
            sun_intensity_scale: 0.35,
            sun_light_color: [190, 200, 255],
            fog_density: 0.008,
            ambient_brightness: 14.0,
            fog_directional_light_color: None,
            sun_disc_color: [220, 225, 255],
            sun_disc_radius: 1.7,
        }),
        "foggy" => Some(Environment {
            sky: [198, 205, 210],
            sun_position: [3.0, 9.0, -5.0],
            sun_intensity_scale: 0.55,
            sun_light_color: [235, 238, 240],
            fog_density: 0.06,
            ambient_brightness: 140.0,
            fog_directional_light_color: None,
            sun_disc_color: [240, 240, 235],
            sun_disc_radius: 2.0,
        }),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Knob validators, shared by `convert` and by `param` tracks
// (`scene_file::params`).
// ---------------------------------------------------------------------------

/// `[volumetrics]` density / absorption / scattering / intensities:
/// finite and >= 0.
pub(super) fn volumetrics_nonneg(source: &str, name: &str, val: f32) -> Result<f32, String> {
    if !val.is_finite() || val < 0.0 {
        return Err(format!(
            "{source}: [volumetrics] {name} must be finite and >= 0, got {val}"
        ));
    }
    Ok(val)
}

/// `[volumetrics] scattering_asymmetry`: finite and in (-1, 1).
pub(super) fn volumetrics_asymmetry_check(source: &str, g: f32) -> Result<f32, String> {
    if !g.is_finite() || g <= -1.0 || g >= 1.0 {
        return Err(format!(
            "{source}: [volumetrics] scattering_asymmetry must be finite and in (-1, 1) (Henyey-Greenstein g; |g| >= 1 makes the phase denominator hit zero), got {g}"
        ));
    }
    Ok(g)
}

/// `[environment] fog_density`: finite and >= 0.
pub(super) fn fog_density_check(source: &str, d: f32) -> Result<f32, String> {
    if !d.is_finite() || d < 0.0 {
        return Err(format!(
            "{source}: [environment] fog_density must be finite and >= 0 (0.0 = no fog), got {d}"
        ));
    }
    Ok(d)
}
