//! Generic parameter animation: `[[track]] kind = "param"`.
//!
//! A `param` track names one property by a dot path, in the spirit of
//! Godot's AnimationPlayer property paths (`NodePath:property`):
//!
//! * `entity.<name>.<prop>`            — scale, visible, color
//! * `entity.<name>.material.<key>`    — roughness, metalness, ior, thickness
//! * `light.<name>.<prop>`             — intensity, color, position, direction,
//!   range, radius, inner_angle, outer_angle (`<name>#<i>` = one instance
//!   of a `count` row; the bare row name drives every instance)
//! * `camera.<prop>`                   — fov, focal_length, roll,
//!   ortho_height (`camera.<name>.<prop>` for a named `[[camera]]`)
//! * `<table>.<key>`                   — `post.*`, `dof.*`, `ao.*`,
//!   `motion-blur.*`, `environment.*`, `volumetrics.*`,
//!   `color-grading.*` (`color-grading.<section>.<key>` for the
//!   shadows / midtones / highlights sections), `aa.sharpening_strength`
//!
//! [`PARAM_ROWS`] is the single table of animatable addresses (pattern,
//! value type, meaning); [`FROZEN_ROWS`] lists the knobs that are NOT
//! animatable and why (consumed at parse / spawn time, a pipeline
//! variant, or owned by another track kind). Both feed the error
//! messages, `director schema --animatable` and `x-director.animatable`
//! in the full schema, so the docs cannot drift from the code.
//!
//! Validation (all at parse time, in [`resolve_param_tracks`], called
//! from `convert`): every keyframe value AND the sampled value at every
//! rendered frame `0..duration_frames` goes through the SAME validator
//! the static knob uses (`post_finite_unit`, `dof_finite_pos`,
//! `material_roughness_check`, `light_range_check`, ... — defined next
//! to the static resolvers and called by both), so an overshooting
//! easing (`back_*`, `elastic_*`) or a Catmull-Rom overshoot cannot
//! smuggle an out-of-range value into a frame. Cross-field rules are
//! checked per frame too (spot `inner_angle <= outer_angle`; bloom
//! threshold never crossing 0, which would switch Bevy's bloom
//! prefilter pipeline variant mid-shot).
//!
//! Application: [`apply_param_tracks`] runs right after
//! `timeline::apply_timeline` and writes each sampled value into the
//! component / material field the static knob initialised at spawn.
//! Every write is a pure function of `FrameTick` (sampling has no state,
//! nothing is accumulated, no map is iterated to produce a pixel), so
//! sharded / strided / `--frame-range` renders equal the full render.
//!
//! Materials: in the `pbr` pack every scene entity gets its own
//! `StandardMaterial` asset at spawn (`StylePack::spawn_entity*` call
//! `Assets::add` per entity; nothing is deduplicated), so animating one
//! entity's material never touches another's. Material / colour
//! addresses are `pbr`-only: the toon / flat packs bake band colours
//! from the sRGB colour at spawn.

use super::*;
use bevy::post_process::bloom::Bloom;

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// What an address belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamObject {
    Entity,
    EntityMaterial,
    EntityEmitter,
    /// WP-D1 `[entity.reflector]`.
    EntityReflector,
    /// WP-E1: one `[[animation]]` clip of a glTF model.
    ModelClip,
    /// WP-E2: one morph target of a glTF model.
    ModelMorph,
    /// WP-E: one node (bone) of a glTF model.
    ModelBone,
    Light,
    Camera,
    /// WP-C1: a `[[probe]]` by name.
    Probe,
    /// A scene-level table (`post`, `dof`, ...).
    Table(&'static str),
}

impl ParamObject {
    /// The address pattern prefix (`entity.<name>`, `post`, ...).
    pub fn pattern(&self) -> String {
        match self {
            ParamObject::Entity => "entity.<name>".to_string(),
            ParamObject::EntityMaterial => "entity.<name>.material".to_string(),
            ParamObject::EntityEmitter => "entity.<name>.emitter".to_string(),
            ParamObject::EntityReflector => "entity.<name>.reflector".to_string(),
            ParamObject::ModelClip => "entity.<model>.clip.<clip>".to_string(),
            ParamObject::ModelMorph => "entity.<model>.morph".to_string(),
            ParamObject::ModelBone => "entity.<model>.bone.<node>".to_string(),
            ParamObject::Light => "light.<name>".to_string(),
            ParamObject::Camera => "camera[.<name>]".to_string(),
            ParamObject::Probe => "probe.<name>".to_string(),
            ParamObject::Table(t) => (*t).to_string(),
        }
    }
}

/// The value a keyframe must give for an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    /// One number.
    Number,
    /// `[x, y, z]`.
    Vec3,
    /// `[x, y, z]` or one number (uniform: `[s, s, s]`).
    Vec3OrUniform,
    /// `[r, g, b]` sRGB 0..=255 (like every colour knob); interpolated
    /// in linear RGB.
    Color,
    /// `true` / `false`; step-only.
    Bool,
}

impl ParamType {
    pub fn name(&self) -> &'static str {
        match self {
            ParamType::Number => "number",
            ParamType::Vec3 => "[x, y, z]",
            ParamType::Vec3OrUniform => "[x, y, z] or number",
            ParamType::Color => "[r, g, b] sRGB 0..=255",
            ParamType::Bool => "bool",
        }
    }
}

/// One animatable property. The discriminant is what the apply system
/// matches on; the row in [`PARAM_ROWS`] gives its address and type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamProp {
    EntityScale,
    EntityVisible,
    EntityColor,
    MatRoughness,
    MatMetalness,
    MatIor,
    MatThickness,
    MatClearcoat,
    MatClearcoatRoughness,
    MatAnisotropyStrength,
    MatAnisotropyRotation,
    MatEmissive,
    MatEmissiveExposureWeight,
    MatReflectance,
    MatSpecularTint,
    LightIntensity,
    LightColor,
    LightPosition,
    LightDirection,
    LightRange,
    LightRadius,
    LightInnerAngle,
    LightOuterAngle,
    CameraFov,
    CameraFocalLength,
    CameraRoll,
    CameraOrthoHeight,
    CameraEv100,
    CameraApertureFStops,
    CameraShutterSpeedS,
    CameraSensitivityIso,
    DofFocalDistance,
    DofApertureFStops,
    DofSensorHeight,
    DofMaxCoc,
    BloomIntensity,
    BloomLowFrequencyBoost,
    BloomLowFrequencyBoostCurvature,
    BloomHighPassFrequency,
    BloomThreshold,
    BloomThresholdSoftness,
    VignetteStrength,
    ChromaticAberrationStrength,
    FilmGrainStrength,
    HalftoneStrength,
    AutoExposureTarget,
    AutoExposureSpeed,
    FogDensity,
    FogDirectionalLightColor,
    AmbientBrightness,
    VolDensity,
    VolColor,
    VolAbsorption,
    VolScattering,
    VolScatteringAsymmetry,
    VolLightTint,
    VolLightIntensity,
    VolAmbientColor,
    VolAmbientIntensity,
    AoRadius,
    AoThickness,
    MotionBlurShutterAngle,
    LensDistortionIntensity,
    LensDistortionScale,
    LensDistortionEdgeCurvature,
    SharpeningStrength,
    GradingExposure,
    GradingTemperature,
    GradingTint,
    GradingHue,
    GradingPostSaturation,
    /// A `ColorGradingSection` field: (section, field) with section
    /// 0 shadows / 1 midtones / 2 highlights and field 0 saturation /
    /// 1 contrast / 2 gamma / 3 gain / 4 lift.
    GradingSection(u8, u8),
    LightWidth,
    LightHeight,
    LightSoftShadowSize,
    LightSunDiskAngle,
    LightSunDiskIntensity,
    ContactThickness,
    ContactLength,
    SkyboxBrightness,
    SkyboxRotation,
    SkyboxEnvironmentIntensity,
    AtmosphereGroundAlbedo,
    ReflStrength,
    ReflBlur,
    ReflTint,
    ReflFresnel,
    ReflDistortion,
    /// WP-C1: `probe.<name>.intensity`.
    ProbeIntensity,
    /// WP-E1 clip weight / speed / time (scrub).
    ClipWeight,
    ClipSpeed,
    ClipTime,
    /// WP-E2 one morph target weight.
    MorphWeight,
    /// WP-E bone pose: local rotation (Euler XYZ degrees), translation,
    /// scale of one node.
    BoneRotation,
    BoneTranslation,
    BoneScale,
}

/// The scene spelling of a `GradingSection` (section, field) pair.
pub const GRADING_SECTIONS: [&str; 3] = ["shadows", "midtones", "highlights"];
pub const GRADING_SECTION_FIELDS: [&str; 5] = ["saturation", "contrast", "gamma", "gain", "lift"];

fn section_field_mut(g: &mut ColorGrading, section: u8, field: u8) -> &mut f32 {
    let sec = match section {
        0 => &mut g.shadows,
        1 => &mut g.midtones,
        _ => &mut g.highlights,
    };
    match field {
        0 => &mut sec.saturation,
        1 => &mut sec.contrast,
        2 => &mut sec.gamma,
        3 => &mut sec.gain,
        _ => &mut sec.lift,
    }
}

/// One row of the animatable-address table.
#[derive(Clone, Copy, Debug)]
pub struct ParamRow {
    pub object: ParamObject,
    pub key: &'static str,
    pub ty: ParamType,
    pub prop: ParamProp,
    /// What the value means / which rule gates it (shown in the schema,
    /// which the wasm build does not generate).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub note: &'static str,
}

/// One knob that is NOT animatable, with the reason.
#[derive(Clone, Copy, Debug)]
pub struct FrozenRow {
    pub object: ParamObject,
    /// The key, or `"*"` for every key of the object.
    pub key: &'static str,
    pub reason: &'static str,
}

use ParamObject as O;
use ParamProp as P;
use ParamType as T;

const fn row(object: ParamObject, key: &'static str, ty: ParamType, prop: ParamProp, note: &'static str) -> ParamRow {
    ParamRow { object, key, ty, prop, note }
}

/// Every animatable address. Order = documentation order.
pub const PARAM_ROWS: &[ParamRow] = &[
    row(O::Entity, "scale", T::Vec3OrUniform, P::EntityScale, "Transform scale; every component > 0 (the static `scale` rule)"),
    row(O::Entity, "visible", T::Bool, P::EntityVisible, "Visibility (false = hidden, children too); step-only"),
    row(O::Entity, "color", T::Color, P::EntityColor, "material base colour; style pbr only"),
    row(O::EntityMaterial, "roughness", T::Number, P::MatRoughness, "StandardMaterial perceptual_roughness, [0, 1]; style pbr"),
    row(O::EntityMaterial, "metalness", T::Number, P::MatMetalness, "StandardMaterial metallic, [0, 1]; style pbr"),
    row(O::EntityMaterial, "ior", T::Number, P::MatIor, "StandardMaterial ior, > 0; needs the static transmission > 0; style pbr"),
    row(O::EntityMaterial, "thickness", T::Number, P::MatThickness, "StandardMaterial thickness, >= 0; needs the static transmission or diffuse_transmission > 0; style pbr"),
    row(O::EntityMaterial, "clearcoat", T::Number, P::MatClearcoat, "StandardMaterial clearcoat, (0, 1]: needs a static clearcoat > 0 and must stay > 0 (0 switches the shader variant); style pbr"),
    row(O::EntityMaterial, "clearcoat_perceptual_roughness", T::Number, P::MatClearcoatRoughness, "StandardMaterial clearcoat_perceptual_roughness, [0, 1]; needs a static clearcoat > 0; style pbr"),
    row(O::EntityMaterial, "anisotropy_strength", T::Number, P::MatAnisotropyStrength, "StandardMaterial anisotropy_strength, (0, 1]: needs a static anisotropy_strength > 0 and must stay > 0 (0 switches the shader variant); style pbr"),
    row(O::EntityMaterial, "anisotropy_rotation", T::Number, P::MatAnisotropyRotation, "StandardMaterial anisotropy_rotation, RADIANS in [-2 pi, 2 pi]; needs a static anisotropy_strength > 0; style pbr"),
    row(O::EntityMaterial, "emissive", T::Vec3, P::MatEmissive, "StandardMaterial emissive, LINEAR [r, g, b], each in [0, 100000]; not with [entity.material.maps.emissive]; style pbr"),
    row(O::EntityMaterial, "emissive_exposure_weight", T::Number, P::MatEmissiveExposureWeight, "StandardMaterial emissive_exposure_weight, [0, 1]; needs a static emission (emissive or an emissive map); style pbr"),
    row(O::EntityMaterial, "reflectance", T::Number, P::MatReflectance, "StandardMaterial reflectance, [0, 1]; not with metalness = 1; style pbr"),
    row(O::EntityMaterial, "specular_tint", T::Color, P::MatSpecularTint, "StandardMaterial specular_tint; not with metalness = 1; style pbr"),
    row(O::EntityReflector, "strength", T::Number, P::ReflStrength, "[0, 1]: weight of the mirrored image over the surface's shading; needs [entity.reflector]"),
    row(O::EntityReflector, "blur", T::Number, P::ReflBlur, "[0, 0.1]: blur radius as a fraction of the frame height; needs [entity.reflector]"),
    row(O::EntityReflector, "tint", T::Color, P::ReflTint, "colour multiplied into the mirrored image; needs [entity.reflector]"),
    row(O::EntityReflector, "fresnel", T::Number, P::ReflFresnel, "[0, 1]: 0 = same weight at every angle, 1 = Schlick Fresnel with F0 = 0; needs [entity.reflector]"),
    row(O::EntityReflector, "distortion", T::Number, P::ReflDistortion, "[0, 1]: lookup offset by the normal map's tilt; needs [entity.reflector] and a normal map on the entity"),
    row(O::Light, "intensity", T::Number, P::LightIntensity, "point / spot intensity, directional illuminance (lux); finite"),
    row(O::Light, "color", T::Color, P::LightColor, "light colour; style pbr / toon / flat (toon / flat: switches on the light loop)"),
    row(O::Light, "position", T::Vec3, P::LightPosition, "point / spot position; finite; style pbr / toon / flat; not on a cookie light"),
    row(O::Light, "direction", T::Vec3, P::LightDirection, "directional travel direction / spot axis; non-zero; style pbr / toon / flat; not on a cookie light"),
    row(O::Light, "range", T::Number, P::LightRange, "point / spot range in metres, > 0; style pbr / toon / flat"),
    row(O::Light, "radius", T::Number, P::LightRadius, "point / spot radius in metres, >= 0; style pbr / toon / flat"),
    row(O::Light, "inner_angle", T::Number, P::LightInnerAngle, "spot inner cone, degrees, [0, outer_angle] at every frame"),
    row(O::Light, "outer_angle", T::Number, P::LightOuterAngle, "spot outer cone, degrees, (0, 90)"),
    row(O::Light, "width", T::Number, P::LightWidth, "rect width in metres, > 0"),
    row(O::Light, "height", T::Number, P::LightHeight, "rect height in metres, > 0"),
    row(O::Light, "soft_shadow_size", T::Number, P::LightSoftShadowSize, "directional PCSS light size, > 0; needs a static soft_shadow_size"),
    row(O::Light, "sun_disk_angle", T::Number, P::LightSunDiskAngle, "directional, with [atmosphere]: sun disk diameter in degrees, [0, 10]; needs a static sun_disk_angle or sun_disk_intensity"),
    row(O::Light, "sun_disk_intensity", T::Number, P::LightSunDiskIntensity, "directional, with [atmosphere]: sun disk brightness, >= 0; needs a static sun_disk_angle or sun_disk_intensity"),
    row(O::Camera, "fov", T::Number, P::CameraFov, "vertical fov in RADIANS, (0, pi); perspective only; not with focal_length; the param form of the scalar \"camera\" track"),
    row(O::Camera, "focal_length", T::Number, P::CameraFocalLength, "lens focal length in mm, > 0: vertical fov = 2 atan(sensor_height / (2 focal_length)), sensor_height from the [[camera]] (default 24 mm); perspective only; not with fov"),
    row(O::Camera, "roll", T::Number, P::CameraRoll, "degrees about the view axis, applied after position / look-at; finite"),
    row(O::Camera, "ortho_height", T::Number, P::CameraOrthoHeight, "world units visible vertically, > 0; projection = \"orthographic\" only"),
    row(O::Camera, "ev100", T::Number, P::CameraEv100, "Bevy Exposure ev100, finite (default 9.7; higher = darker); not with the physical form; style pbr, toon, flat (toon / flat: switches on the light loop)"),
    row(O::Camera, "aperture_f_stops", T::Number, P::CameraApertureFStops, "physical exposure form, f-stops, > 0 (Bevy default 1.0); with [dof] it is also the DoF aperture; not with ev100"),
    row(O::Camera, "shutter_speed_s", T::Number, P::CameraShutterSpeedS, "physical exposure form, seconds, > 0 (Bevy default 1/125); exposure only; not with ev100"),
    row(O::Camera, "sensitivity_iso", T::Number, P::CameraSensitivityIso, "physical exposure form, ISO, > 0 (Bevy default 100); not with ev100"),
    row(O::Table("dof"), "focal_distance", T::Number, P::DofFocalDistance, "metres, > 0; needs an enabled [dof]"),
    row(O::Table("dof"), "aperture_f_stops", T::Number, P::DofApertureFStops, "> 0; needs an enabled [dof]"),
    row(O::Table("dof"), "sensor_height", T::Number, P::DofSensorHeight, "metres, > 0; needs an enabled [dof]"),
    row(O::Table("dof"), "max_circle_of_confusion_diameter", T::Number, P::DofMaxCoc, "pixels, > 0; needs an enabled [dof]"),
    row(O::Table("post"), "bloom_intensity", T::Number, P::BloomIntensity, ">= 0; needs bloom = true"),
    row(O::Table("post"), "bloom_low_frequency_boost", T::Number, P::BloomLowFrequencyBoost, ">= 0; needs bloom = true"),
    row(O::Table("post"), "bloom_low_frequency_boost_curvature", T::Number, P::BloomLowFrequencyBoostCurvature, "[0, 1]; needs bloom = true"),
    row(O::Table("post"), "bloom_high_pass_frequency", T::Number, P::BloomHighPassFrequency, "[0, 1]; needs bloom = true"),
    row(O::Table("post"), "bloom_threshold", T::Number, P::BloomThreshold, ">= 0; needs bloom = true; every frame on one side of 0 (0 and > 0 are different Bevy prefilter pipelines)"),
    row(O::Table("post"), "bloom_threshold_softness", T::Number, P::BloomThresholdSoftness, "[0, 1]; needs bloom = true"),
    row(O::Table("post"), "vignette_strength", T::Number, P::VignetteStrength, "[0, 1]; needs a static vignette_strength > 0 (the strength is the switch)"),
    row(O::Table("post"), "chromatic_aberration_strength", T::Number, P::ChromaticAberrationStrength, "[0, 1]; needs a static chromatic_aberration_strength > 0"),
    row(O::Table("post"), "film_grain_strength", T::Number, P::FilmGrainStrength, "[0, 1]; needs a static film_grain_strength > 0"),
    row(O::Table("post"), "halftone_strength", T::Number, P::HalftoneStrength, "[0, 1]; needs a static halftone_strength > 0"),
    row(O::Table("post"), "auto_exposure_target", T::Number, P::AutoExposureTarget, "(0, 1]; needs auto_exposure = true"),
    row(O::Table("post"), "auto_exposure_speed", T::Number, P::AutoExposureSpeed, "[0, 1]; needs auto_exposure = true"),
    row(O::Table("environment"), "fog_density", T::Number, P::FogDensity, ">= 0; needs a static fog density > 0 (the fog component exists only then)"),
    row(O::Table("environment"), "fog_directional_light_color", T::Color, P::FogDirectionalLightColor, "fog inscattering colour; needs distance fog (static fog density > 0) and a static fog_directional_light_color"),
    row(O::Table("environment"), "ambient_brightness", T::Number, P::AmbientBrightness, "camera AmbientLight brightness (the preset's value is the start); >= 0; needs a camera ambient light: [lighting] ambient_color, or [environment] without [gi]; refused next to a static [lighting] ambient_brightness (one driver per value)"),
    row(O::Table("volumetrics"), "density", T::Number, P::VolDensity, ">= 0; needs an enabled [volumetrics]"),
    row(O::Table("volumetrics"), "color", T::Color, P::VolColor, "fog colour; needs an enabled [volumetrics]"),
    row(O::Table("volumetrics"), "absorption", T::Number, P::VolAbsorption, ">= 0; needs an enabled [volumetrics]"),
    row(O::Table("volumetrics"), "scattering", T::Number, P::VolScattering, ">= 0; needs an enabled [volumetrics]"),
    row(O::Table("volumetrics"), "scattering_asymmetry", T::Number, P::VolScatteringAsymmetry, "(-1, 1); needs an enabled [volumetrics] and a volumetric directional light"),
    row(O::Table("volumetrics"), "light_tint", T::Color, P::VolLightTint, "needs an enabled [volumetrics]"),
    row(O::Table("volumetrics"), "light_intensity", T::Number, P::VolLightIntensity, ">= 0; needs an enabled [volumetrics]"),
    row(O::Table("volumetrics"), "ambient_color", T::Color, P::VolAmbientColor, "needs an enabled [volumetrics]"),
    row(O::Table("volumetrics"), "ambient_intensity", T::Number, P::VolAmbientIntensity, ">= 0; needs an enabled [volumetrics]"),
    row(O::Table("ao"), "radius", T::Number, P::AoRadius, "> 0; needs an enabled [ao]"),
    row(O::Table("ao"), "thickness", T::Number, P::AoThickness, ">= 0; needs an enabled [ao]"),
    row(O::Table("motion-blur"), "shutter_angle", T::Number, P::MotionBlurShutterAngle, "> 0; needs an enabled [motion-blur]"),
    row(O::Table("post"), "lens_distortion_intensity", T::Number, P::LensDistortionIntensity, "finite (> 0 barrel, < 0 pincushion; |v| <= 1e-4 renders undistorted); needs a static non-zero lens_distortion_intensity"),
    row(O::Table("post"), "lens_distortion_scale", T::Number, P::LensDistortionScale, "> 0; needs lens distortion on"),
    row(O::Table("post"), "lens_distortion_edge_curvature", T::Number, P::LensDistortionEdgeCurvature, "finite; needs lens distortion on"),
    row(O::Table("aa"), "sharpening_strength", T::Number, P::SharpeningStrength, "(0, 1] at every frame (0 would drop the pass, and its first frame back would compile a pipeline mid-shot); needs a static sharpening_strength > 0"),
    row(O::Table("color-grading"), "exposure", T::Number, P::GradingExposure, "stops, finite; needs [color-grading]"),
    row(O::Table("color-grading"), "temperature", T::Number, P::GradingTemperature, "finite, white point valid at every frame; needs [color-grading]; zero / non-zero (with tint) must not change mid-shot (a tonemapping pipeline variant)"),
    row(O::Table("color-grading"), "tint", T::Number, P::GradingTint, "finite, white point valid at every frame; needs [color-grading]; zero / non-zero (with temperature) must not change mid-shot"),
    row(O::Table("color-grading"), "hue", T::Number, P::GradingHue, "radians, finite, normalised mod 2 pi; needs [color-grading]; zero / non-zero must not change mid-shot"),
    row(O::Table("color-grading"), "post_saturation", T::Number, P::GradingPostSaturation, ">= 0; needs [color-grading]"),
    row(O::Table("color-grading"), "shadows.saturation", T::Number, P::GradingSection(0, 0), ">= 0; needs [color-grading]; sections default / not default must not change mid-shot"),
    row(O::Table("color-grading"), "shadows.contrast", T::Number, P::GradingSection(0, 1), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "shadows.gamma", T::Number, P::GradingSection(0, 2), "> 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "shadows.gain", T::Number, P::GradingSection(0, 3), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "shadows.lift", T::Number, P::GradingSection(0, 4), "finite; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "midtones.saturation", T::Number, P::GradingSection(1, 0), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "midtones.contrast", T::Number, P::GradingSection(1, 1), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "midtones.gamma", T::Number, P::GradingSection(1, 2), "> 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "midtones.gain", T::Number, P::GradingSection(1, 3), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "midtones.lift", T::Number, P::GradingSection(1, 4), "finite; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "highlights.saturation", T::Number, P::GradingSection(2, 0), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "highlights.contrast", T::Number, P::GradingSection(2, 1), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "highlights.gamma", T::Number, P::GradingSection(2, 2), "> 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "highlights.gain", T::Number, P::GradingSection(2, 3), ">= 0; needs [color-grading]; same section rule"),
    row(O::Table("color-grading"), "highlights.lift", T::Number, P::GradingSection(2, 4), "finite; needs [color-grading]; same section rule"),
    row(O::Table("shadows"), "contact_thickness", T::Number, P::ContactThickness, "metres, > 0; needs [shadows] contact = true"),
    row(O::Table("shadows"), "contact_length", T::Number, P::ContactLength, "metres, > 0; needs [shadows] contact = true"),
    row(O::Table("skybox"), "brightness", T::Number, P::SkyboxBrightness, "cd/m^2, >= 0; needs [skybox]"),
    row(O::Table("skybox"), "rotation", T::Vec3, P::SkyboxRotation, "Euler XYZ degrees, finite; rotates the skybox and its environment light together; needs [skybox]"),
    row(O::Table("skybox"), "environment_intensity", T::Number, P::SkyboxEnvironmentIntensity, "cd/m^2, >= 0; needs [skybox] environment_light = true"),
    row(O::Table("atmosphere"), "ground_albedo", T::Vec3, P::AtmosphereGroundAlbedo, "linear [r, g, b], each in [0, 1]; needs [atmosphere]"),
    row(O::Probe, "intensity", T::Number, P::ProbeIntensity, "the [[probe]] intensity, >= 0, in the probe's own unit (file: cd/m^2 per texel value; bake: factor on the captured light)"),
    row(O::ModelClip, "weight", T::Number, P::ClipWeight, "blend weight in [0, 1] of the [[animation]] entry (target <model>, clip <clip>); replaces its static weight and cannot be combined with fade_in / stop_frame; Bevy mixes the clips of one model normalized by the weight sum"),
    row(O::ModelClip, "speed", T::Number, P::ClipSpeed, "playback speed, finite, in (0, 100]; integrated over the frames from start_frame at parse time (clip time at frame N is a pure function of N); replaces the static speed"),
    row(O::ModelClip, "time", T::Number, P::ClipTime, "clip time in seconds (scrub), in [0, clip duration]; replaces the clip clock (no speed, time_offset or non-loop mode on the entry)"),
    row(O::ModelMorph, "<target>", T::Number, P::MorphWeight, "morph target weight in [-1, 1]; <target> = a target name, or <node>/<target> for one mesh node, or a target index; overrides the clip-driven weight (morph_mode = \"add\" on the model entity adds to it); all styles"),
    row(O::ModelBone, "rotation", T::Vec3, P::BoneRotation, "local rotation of the node, Euler XYZ degrees, finite; replaces the clip's rotation (bone_mode = \"add\" on the model entity composes it after the clip's); all styles"),
    row(O::ModelBone, "translation", T::Vec3, P::BoneTranslation, "local translation of the node in its parent's units, finite; replaces the clip's (bone_mode = \"add\": added to it)"),
    row(O::ModelBone, "scale", T::Vec3OrUniform, P::BoneScale, "local scale of the node, every component > 0; replaces the clip's (bone_mode = \"add\": multiplies it)"),
];

const fn frozen(object: ParamObject, key: &'static str, reason: &'static str) -> FrozenRow {
    FrozenRow { object, key, reason }
}

const BAKED_TEXTURE: &str = "baked into a texture at spawn (re-baking per frame is not a per-frame write)";
const PARSE_EXPANSION: &str = "consumed at parse time (instances, placement and seeds are expanded once)";
const PIPELINE: &str = "selects a render pipeline / shader variant at spawn; changing it per frame would compile a new pipeline mid-shot";
const SWITCH: &str = "the feature's on/off switch; animate its continuous knobs instead";

/// Knobs that exist statically but are NOT animatable, with the reason.
pub const FROZEN_ROWS: &[FrozenRow] = &[
    frozen(O::Entity, "position", "owned by `translation` tracks (kind = \"translation\")"),
    frozen(O::Entity, "rotation", "owned by `rotation_euler` tracks (kind = \"rotation_euler\")"),
    frozen(O::Entity, "shape", "the mesh is built once at spawn"),
    frozen(O::Entity, "size", "the mesh is built once at spawn (animate `scale` instead)"),
    frozen(O::Entity, "kind", PARSE_EXPANSION),
    frozen(O::Entity, "count", PARSE_EXPANSION),
    frozen(O::Entity, "placement", PARSE_EXPANSION),
    frozen(O::Entity, "seed", PARSE_EXPANSION),
    frozen(O::Entity, "spacing", PARSE_EXPANSION),
    frozen(O::Entity, "area", PARSE_EXPANSION),
    frozen(O::Entity, "step", PARSE_EXPANSION),
    frozen(O::Entity, "columns", PARSE_EXPANSION),
    frozen(O::Entity, "grid_spacing", PARSE_EXPANSION),
    frozen(O::Entity, "ring_radius", PARSE_EXPANSION),
    frozen(O::Entity, "ring_start_deg", PARSE_EXPANSION),
    frozen(O::Entity, "ring_align", PARSE_EXPANSION),
    frozen(O::Entity, "scatter_size", PARSE_EXPANSION),
    frozen(O::Entity, "scale_variation", PARSE_EXPANSION),
    frozen(O::Entity, "yaw_variation", PARSE_EXPANSION),
    frozen(O::Entity, "light", "the carried light (WP-H2) is spawned once as the entity's child: animate the entity's transform to move it; its intensity and colour are fixed"),
    frozen(O::Entity, "outline", "the toon outline shell is spawned once"),
    frozen(O::Entity, "geometry", "the mesh is built once at parse time (animate `scale` instead)"),
    frozen(O::Entity, "parent", "the hierarchy is built once at spawn; animate the parent's or the child's transform instead"),
    frozen(O::Entity, "model", "the glTF asset is loaded before tick 0"),
    frozen(O::Entity, "animation", "glTF clips are driven by [[animation]] entries"),
    frozen(O::EntityMaterial, "noise_seed", BAKED_TEXTURE),
    frozen(O::EntityMaterial, "noise_scale", BAKED_TEXTURE),
    frozen(O::EntityMaterial, "noise_octaves", BAKED_TEXTURE),
    frozen(O::EntityMaterial, "albedo_noise", BAKED_TEXTURE),
    frozen(O::EntityMaterial, "normal_strength", BAKED_TEXTURE),
    frozen(O::EntityMaterial, "roughness_map", BAKED_TEXTURE),
    frozen(O::EntityMaterial, "metalness_map", BAKED_TEXTURE),
    frozen(O::EntityMaterial, "maps", "image maps are decoded at parse time and bound at spawn"),
    frozen(O::EntityMaterial, "pattern", "patterns are resolved into images at parse time"),
    frozen(O::EntityMaterial, "parallax", PIPELINE),
    frozen(O::EntityMaterial, "displacement", "the subdivided, displaced mesh is built once at spawn"),
    frozen(O::EntityMaterial, "transmission", "crossing 0 moves the material between render passes (Opaque3d / Transmissive3d) and the camera's ScreenSpaceTransmission is decided at spawn"),
    frozen(O::EntityMaterial, "diffuse_transmission", "crossing 0 switches a StandardMaterial shader variant"),
    frozen(O::EntityMaterial, "attenuation_color", "not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::EntityMaterial, "attenuation_distance", "not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::EntityMaterial, "cull_mode", "selects the render pipeline (StandardMaterialKey cull bits), specialised at spawn"),
    frozen(O::EntityMaterial, "unlit", "the unlit / shading-knob rules are checked once against the static table"),
    frozen(O::EntityMaterial, "double_sided", "not wired in this round (a uniform flag: a candidate for the table)"),
    frozen(O::EntityMaterial, "fog_enabled", "not wired in this round (a uniform flag: a candidate for the table)"),
    frozen(O::EntityMaterial, "alpha_mode", "selects the render phase (opaque, alpha mask or transparent) and the blend state at spawn"),
    frozen(O::EntityMaterial, "alpha", "not wired in this round (the base colour's alpha, a plain uniform: a candidate for the table)"),
    frozen(O::EntityMaterial, "alpha_cutoff", "not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::EntityMaterial, "depth_bias", "truncated into the material's pipeline key (StandardMaterialKey depth-bias bits), specialised at spawn"),
    frozen(O::Table("transparency"), "order_independent", SWITCH),
    frozen(O::Table("transparency"), "oit_layers", PIPELINE),
    frozen(O::Table("transparency"), "oit_fragments_per_pixel", "sizes the OIT fragment buffer, allocated when the camera first renders"),
    frozen(O::Table("transparency"), "oit_alpha_threshold", "not wired in this round (a camera uniform: a candidate for the table)"),
    frozen(O::Table("transparency"), "transmission_steps", "the number of transmissive-phase copies is fixed per camera; not wired in this round"),
    frozen(O::Table("transparency"), "transmission_quality", PIPELINE),
    frozen(O::EntityEmitter, "*", "a simulated emitter is stepped: the particles at frame N depend on the rate / forces of every earlier frame, so a per-frame write would not be a pure function of N"),
    frozen(O::EntityReflector, "resolution_scale", "the reflection texture is allocated at spawn"),
    frozen(O::EntityReflector, "exclude", "render layers are assigned at spawn"),
    frozen(O::Light, "kind", "the light component is chosen at spawn"),
    frozen(O::Light, "name", "the address itself"),
    frozen(O::Light, "shadows", "shadow maps are allocated at spawn"),
    frozen(O::Light, "volumetric", "the VolumetricLight marker and the fog pass are set up at spawn"),
    frozen(O::Light, "cascades", "cascaded shadow maps are configured at spawn"),
    frozen(O::Light, "cascade_first_far", "cascaded shadow maps are configured at spawn"),
    frozen(O::Light, "cascade_max_distance", "cascaded shadow maps are configured at spawn"),
    frozen(O::Light, "cascade_overlap", "cascaded shadow maps are configured at spawn"),
    frozen(O::Light, "shadow_map_size", "a global shadow-map resource allocated at spawn"),
    frozen(O::Light, "cookie", "the cookie image and its occluder geometry are baked and placed at spawn"),
    frozen(O::Light, "count", PARSE_EXPANSION),
    frozen(O::Light, "placement", PARSE_EXPANSION),
    frozen(O::Light, "step", PARSE_EXPANSION),
    frozen(O::Light, "columns", PARSE_EXPANSION),
    frozen(O::Light, "grid_spacing", PARSE_EXPANSION),
    frozen(O::Light, "ring_radius", PARSE_EXPANSION),
    frozen(O::Light, "ring_start_deg", PARSE_EXPANSION),
    frozen(O::Light, "ring_align", PARSE_EXPANSION),
    frozen(O::Light, "scatter_size", PARSE_EXPANSION),
    frozen(O::Light, "seed", PARSE_EXPANSION),
    frozen(O::Light, "intensity_variation", PARSE_EXPANSION),
    frozen(O::Light, "hue_variation", PARSE_EXPANSION),
    frozen(O::Light, "shadow_priority", "the point-light shadow budget is ranked at parse time"),
    frozen(O::Light, "contact_shadows", SWITCH),
    frozen(O::Light, "soft_shadows", "switches the light's shadow sampling to the PCSS path; animate `radius` instead"),
    frozen(O::Camera, "position", "owned by `camera_position` tracks (cuts select between them)"),
    frozen(O::Camera, "look_at", "owned by `camera_look_at` tracks"),
    frozen(O::Camera, "projection", "perspective / orthographic is fixed per [[camera]]; cut to another camera to change it"),
    frozen(O::Camera, "near", "the clip planes are fixed per [[camera]] (changing them per frame would re-scale the depth buffer mid-shot); not wired in this round"),
    frozen(O::Camera, "far", "the clip planes are fixed per [[camera]]; not wired in this round"),
    frozen(O::Camera, "sensor_height", "the sensor is a constant of the lens; animate focal_length instead"),
    frozen(O::Camera, "name", "the address itself"),
    frozen(O::Table("dof"), "enabled", SWITCH),
    frozen(O::Table("dof"), "mode", PIPELINE),
    frozen(O::Table("dof"), "max_depth", "not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::Table("post"), "tonemapping", PIPELINE),
    frozen(O::Table("post"), "bloom", SWITCH),
    frozen(O::Table("post"), "bloom_composite", PIPELINE),
    frozen(O::Table("post"), "bloom_scale", "an [x, y] pair, and [1, 1] vs anything else picks a different downsampling pipeline; not wired in this round"),
    frozen(O::Table("post"), "vignette_radius", "the vignette shape is fixed per shot; not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::Table("post"), "vignette_smoothness", "the vignette shape is fixed per shot; not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::Table("post"), "vignette_roundness", "the vignette shape is fixed per shot; not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::Table("post"), "film_grain_seed", "the grain pattern's seed is a constant of the shot"),
    frozen(O::Table("post"), "halftone_dot_size", "an integer pixel size; not wired in this round"),
    frozen(O::Table("post"), "halftone_angle", "not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::Table("post"), "halftone_color", "not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::Table("post"), "auto_exposure", SWITCH),
    frozen(O::Table("post"), "lens_distortion_multiplier", "an [x, y] pair; not wired in this round"),
    frozen(O::Table("post"), "lens_distortion_center", "an [x, y] pair; not wired in this round"),
    frozen(O::Table("color-grading"), "enabled", SWITCH),
    frozen(O::Table("color-grading"), "midtones_range", "a [low, high] pair; not wired in this round"),
    frozen(O::Table("environment"), "preset", "the preset resolves sky, sun and lights at parse time"),
    frozen(O::Table("volumetrics"), "enabled", SWITCH),
    frozen(O::Table("volumetrics"), "step_count", "an integer raymarch loop bound; not animatable in this round"),
    frozen(O::Table("volumetrics"), "jitter", "the march dither is a constant of the shot"),
    frozen(O::Table("volumetrics"), "center", "the fog box placement feeds parse-time cookie-occlusion coverage checks and occluder placement"),
    frozen(O::Table("volumetrics"), "size", "the fog box placement feeds parse-time cookie-occlusion coverage checks and occluder placement"),
    frozen(O::Table("volumetrics"), "density_noise", BAKED_TEXTURE),
    frozen(O::Table("ao"), "enabled", SWITCH),
    frozen(O::Table("ao"), "quality", PIPELINE),
    frozen(O::Table("motion-blur"), "enabled", SWITCH),
    frozen(O::Table("motion-blur"), "samples", "an integer sample count (a shader loop bound); not animatable in this round"),
    frozen(O::Table("shadows"), "filter", PIPELINE),
    frozen(O::Table("shadows"), "contact", SWITCH),
    frozen(O::Table("shadows"), "contact_steps", "an integer ray-march loop bound; not animatable in this round"),
    frozen(O::Table("skybox"), "path", "the image is decoded into a cubemap at parse time"),
    frozen(O::Table("skybox"), "layout", "the image is decoded into a cubemap at parse time"),
    frozen(O::Table("skybox"), "color_space", "the image is decoded into a cubemap at parse time"),
    frozen(O::Table("skybox"), "face_size", "the image is decoded into a cubemap at parse time"),
    frozen(O::Table("skybox"), "environment_light", SWITCH),
    frozen(O::Table("atmosphere"), "inner_radius", "the planet geometry is fixed at spawn (it places the Atmosphere entity); not wired in this round"),
    frozen(O::Table("atmosphere"), "outer_radius", "the planet geometry is fixed at spawn; not wired in this round"),
    frozen(O::Table("atmosphere"), "density", "the scattering medium is an asset whose lookup tables are built at spawn"),
    frozen(O::Table("atmosphere"), "rendering", PIPELINE),
    frozen(O::Table("atmosphere"), "sky_samples", "an integer sample count (a shader loop bound); not animatable in this round"),
    frozen(O::Table("atmosphere"), "aerial_view_max_distance", "not wired in this round (a plain uniform: a candidate for the table)"),
    frozen(O::Table("atmosphere"), "environment_light", SWITCH),
    frozen(O::Table("atmosphere"), "environment_intensity", "Bevy copies it into the generated environment light once, when the component is inserted"),
    frozen(O::Table("atmosphere"), "environment_size", "the environment cubemap is allocated at spawn"),
    frozen(O::Table("sky"), "*", "the sky dome is a texture baked at spawn"),
    frozen(O::Probe, "*", "the probe box, its texture and its bake are built once before the frames (a baked probe captures one frame); only intensity is a per-frame write"),
    frozen(O::Table("water"), "*", "the wave set is precomputed into WaterState and the material built at spawn; not wired in this round"),
    frozen(O::Table("gi"), "*", "the environment cubemap is baked at spawn"),
    frozen(O::Table("reflections"), "*", "SSR is a deferred-pipeline setup and the probe cubemap is baked at spawn"),
    frozen(O::Table("aa"), "*", PIPELINE),
    frozen(O::Table("culling"), "*", PIPELINE),
    frozen(O::Table("lighting"), "ambient_brightness", "a static value; animate the camera ambient with an environment.ambient_brightness track instead (set [lighting] ambient_color, not ambient_brightness, to give the track a light without a preset)"),
    frozen(O::Table("lighting"), "ambient_color", "a static colour; the environment.ambient_brightness track animates the brightness"),
    frozen(O::Table("lighting"), "*", "clustering and shadow budgets are configured at spawn"),
    frozen(O::Table("outline"), "*", "the toon outline shells are spawned once"),
    frozen(O::Table("style-params"), "*", "style uniforms are baked into each material at spawn"),
    frozen(O::Table("physics"), "*", "the solver configuration is fixed for the run"),
    frozen(O::Table("shader-patch"), "*", "drives its own per-frame uniforms"),
];

/// Scene-level tables with at least one animatable row.
fn animatable_tables() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for r in PARAM_ROWS {
        if let ParamObject::Table(t) = r.object {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// Scene-level tables with only frozen rows.
fn frozen_tables() -> Vec<&'static str> {
    let animatable = animatable_tables();
    let mut out: Vec<&'static str> = Vec::new();
    for r in FROZEN_ROWS {
        if let ParamObject::Table(t) = r.object {
            if !animatable.contains(&t) && !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// "pattern.key (type), ..." for one object.
fn animatable_list(object: ParamObject) -> String {
    PARAM_ROWS
        .iter()
        .filter(|r| r.object == object)
        .map(|r| format!("{}.{} ({})", object.pattern(), r.key, r.ty.name()))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(not(target_arch = "wasm32"))]
/// The machine-readable table for `director schema --animatable` and
/// `x-director.animatable` (generated from [`PARAM_ROWS`] /
/// [`FROZEN_ROWS`], never hand-written).
pub fn animatable_json() -> serde_json::Value {
    let animatable: Vec<serde_json::Value> = PARAM_ROWS
        .iter()
        .map(|r| {
            serde_json::json!({
                "address": format!("{}.{}", r.object.pattern(), r.key),
                "type": r.ty.name(),
                "note": r.note,
            })
        })
        .collect();
    let not_animatable: Vec<serde_json::Value> = FROZEN_ROWS
        .iter()
        .map(|r| {
            serde_json::json!({
                "address": format!("{}.{}", r.object.pattern(), r.key),
                "reason": r.reason,
            })
        })
        .collect();
    serde_json::json!({
        "track": "[[track]] kind = \"param\", target = \"<address>\"",
        "address_grammar": "entity.<name>.<prop> | entity.<name>.material.<key> | light.<name>.<prop> (light.<name>#<i>.<prop> = one instance of a count row) | camera.<prop> (camera.<name>.<prop> for a named [[camera]]) | <table>.<key>",
        "noise": "any number or [x, y, z] track (every kind, not only param) takes noise_amplitude (number or [x, y, z]), noise_frequency (Hz), noise_seed, noise_octaves: seeded value-noise fBm added to the keyed value, a pure function of (seed, frame, component); not on bool or colour addresses",
        "interpolation": "numbers lerp, [x, y, z] lerp or catmull_rom, colours lerp in linear RGB, bools step",
        "easings": crate::scene_file::schema_enum(VALID_EASINGS),
        "easing_tables": VALID_EASING_TABLES,
        "animatable": animatable,
        "not_animatable": not_animatable,
    })
}

// ---------------------------------------------------------------------------
// Light names
// ---------------------------------------------------------------------------

/// `[[light]] name`: non-empty, no `#` (the instance suffix), unique
/// among the scene's lights. Called by `convert` per light row.
pub(super) fn check_light_name(lights: &[LightDto], li: usize, source: &str) -> Result<(), String> {
    let Some(name) = &lights[li].name else {
        return Ok(());
    };
    if name.is_empty() {
        return Err(format!(
            "{source}: [[light]] #{li}: `name` must not be empty"
        ));
    }
    if name.contains('#') {
        return Err(format!(
            "{source}: [[light]] #{li}: name {name:?} contains '#', which is reserved for the instance suffix (a `count` row named \"lamps\" expands to \"lamps#0\", \"lamps#1\", ...) — pick a name without '#'"
        ));
    }
    if let Some(prev) = lights[..li].iter().position(|l| l.name.as_deref() == Some(name)) {
        return Err(format!(
            "{source}: [[light]] #{li}: duplicate light name {name:?} (already used by [[light]] #{prev}); light names must be unique"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Resolved bindings
// ---------------------------------------------------------------------------

/// Which object a resolved `param` track drives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamTarget {
    /// A scene-level table.
    Scene,
    /// A camera, by name ("" = the single unnamed camera).
    Camera(String),
    /// One entity, by its expanded name.
    Entity(String),
    /// A light row (`instance = None`: every instance) or one instance.
    Light { row: String, instance: Option<u32> },
    /// WP-C1: a `[[probe]]`, by name.
    Probe(String),
    /// WP-E1: the `[[animation]]` entry (model, clip).
    Clip { model: String, clip: String },
    /// WP-E2: morph target weights: (mesh node name, target index)
    /// pairs of one model (a target name may match on several meshes).
    Morph { model: String, targets: Vec<(String, usize)> },
    /// WP-E: one node of a model.
    Bone { model: String, node: String },
}

/// One resolved `param` track: the track (by name, in
/// `ParsedScene::timeline`) and what it drives.
#[derive(Clone, Debug)]
pub struct ParamBinding {
    pub track: String,
    pub address: String,
    pub prop: ParamProp,
    pub ty: ParamType,
    pub target: ParamTarget,
}

/// Everything `resolve_param_tracks` checks against (borrowed from
/// `convert`'s locals).
pub(super) struct ParamContext<'a> {
    pub source: &'a str,
    pub style: &'a str,
    pub duration: u32,
    pub entities: &'a [SceneEntity],
    pub models: &'a [GltfModelEntity],
    pub heightmaps: &'a [HeightmapTerrain],
    pub particle_names: &'a [String],
    pub physics_names: &'a [String],
    pub character_names: &'a [String],
    pub light_dtos: &'a [LightDto],
    pub lights: &'a [SceneLight],
    pub post: &'a PostSettings,
    pub dof: &'a DofSettings,
    pub ao: &'a AoSettings,
    pub motion_blur: &'a MotionBlurSettings,
    pub aa: &'a AaSettings,
    pub environment: Option<&'a Environment>,
    pub gi: bool,
    /// WP-G: `[lighting]` (ambient_color set, ambient_brightness set).
    pub lighting_ambient: (bool, bool),
    pub volumetrics: Option<&'a Volumetrics>,
    pub behaviour_set_track_value: Vec<(String, String)>,
    /// The static `[[camera]]` rows and whether they are named.
    pub cameras: &'a [crate::scene_camera::CameraSpec],
    pub named_cameras: bool,
    pub shadows: &'a ShadowSettings,
    pub skybox: Option<&'a SkyboxSettings>,
    pub atmosphere: Option<&'a AtmosphereKnobs>,
    /// WP-D1 resolved reflectors.
    pub reflectors: &'a [crate::reflector::ReflectorSpec],
    pub probes: &'a [SceneProbe],
}

/// A parsed address, before it is checked against the scene.
#[derive(Debug, PartialEq, Eq)]
enum Addr {
    Entity { name: String, object: ParamObject, key: String },
    Light { row: String, instance: Option<u32>, key: String },
    Camera { name: Option<String>, key: String },
    Probe { name: String, key: String },
    Table { table: String, key: String },
    /// WP-E: `entity.<model>.clip.<clip>.<key>`, `entity.<model>.morph.<spec>`,
    /// `entity.<model>.bone.<node>.<key>`.
    Rig { model: String, object: ParamObject, sub: String, key: String },
}

/// Parse an address. Entity names may contain dots (the engine has no
/// name charset rule), so the split is resolved against the scene's
/// entity names: `entity.a.b.material.roughness` is the material of
/// entity `a.b` if that entity exists. (Tests only: the resolver calls
/// [`parse_address_rig`] with the model names.)
#[cfg(test)]
fn parse_address(addr: &str, entity_names: &[&str], source: &str, track: &str) -> Result<Addr, String> {
    parse_address_rig(addr, entity_names, &[], source, track)
}

/// [`parse_address`] with the scene's model names (WP-E): an address
/// `entity.<model>.clip.<clip>.<key>`, `entity.<model>.morph.<target>`
/// or `entity.<model>.bone.<node>.<key>` addresses a part of the glTF
/// file. Clip, node and target names may contain dots: the model name
/// is matched first, the key is the last segment, and a morph target
/// spec is the whole rest.
fn parse_address_rig(
    addr: &str,
    entity_names: &[&str],
    model_names: &[&str],
    source: &str,
    track: &str,
) -> Result<Addr, String> {
    if let Some(rest) = addr.strip_prefix("entity.") {
        let mut models: Vec<&str> = model_names.to_vec();
        models.sort_by_key(|m| std::cmp::Reverse(m.len()));
        for m in models {
            let Some(after) = rest.strip_prefix(m).and_then(|r| r.strip_prefix('.')) else {
                continue;
            };
            let fail = |why: String| -> String {
                format!("{source}: track {track:?} (kind \"param\"): target {addr:?}: {why}")
            };
            if let Some(x) = after.strip_prefix("clip.") {
                let Some((clip, key)) = x.rsplit_once('.') else {
                    return Err(fail("a clip address needs a property: entity.<model>.clip.<clip>.weight | speed | time".to_string()));
                };
                return Ok(Addr::Rig { model: m.to_string(), object: ParamObject::ModelClip, sub: clip.to_string(), key: key.to_string() });
            }
            if let Some(x) = after.strip_prefix("morph.") {
                if x.is_empty() {
                    return Err(fail("a morph address needs a target: entity.<model>.morph.<target>".to_string()));
                }
                return Ok(Addr::Rig { model: m.to_string(), object: ParamObject::ModelMorph, sub: x.to_string(), key: "<target>".to_string() });
            }
            if let Some(x) = after.strip_prefix("bone.") {
                let Some((node, key)) = x.rsplit_once('.') else {
                    return Err(fail("a bone address needs a property: entity.<model>.bone.<node>.rotation | translation | scale".to_string()));
                };
                return Ok(Addr::Rig { model: m.to_string(), object: ParamObject::ModelBone, sub: node.to_string(), key: key.to_string() });
            }
        }
    }
    parse_address_plain(addr, entity_names, source, track)
}

fn parse_address_plain(addr: &str, entity_names: &[&str], source: &str, track: &str) -> Result<Addr, String> {
    let fail = |why: String| -> String {
        format!(
            "{source}: track {track:?} (kind \"param\"): target {addr:?}: {why}; addresses are entity.<name>.<prop>, entity.<name>.material.<key>, light.<name>.<prop>, camera.<prop>, probe.<name>.<prop> or <table>.<key> (`director schema --animatable` lists them all)"
        )
    };
    let Some((head, rest)) = addr.split_once('.') else {
        return Err(fail("no '.' in the address".to_string()));
    };
    if rest.is_empty() {
        return Err(fail("nothing after the first '.'".to_string()));
    }
    match head {
        "entity" => {
            let Some((name_part, key)) = rest.rsplit_once('.') else {
                return Err(fail("an entity address needs a property: entity.<name>.<prop>".to_string()));
            };
            // Nested table form: entity.<name>.material.<key>.
            let nested = name_part.rsplit_once('.').and_then(|(n, sub)| {
                let object = match sub {
                    "material" => ParamObject::EntityMaterial,
                    "emitter" => ParamObject::EntityEmitter,
                    "reflector" => ParamObject::EntityReflector,
                    _ => return None,
                };
                Some((n, object))
            });
            let flat_exists = entity_names.contains(&name_part);
            match nested {
                Some((n, object)) if entity_names.contains(&n) => {
                    if flat_exists {
                        return Err(fail(format!(
                            "ambiguous: both entity {n:?} and entity {name_part:?} exist — rename one of them"
                        )));
                    }
                    Ok(Addr::Entity { name: n.to_string(), object, key: key.to_string() })
                }
                _ => {
                    if !flat_exists {
                        return Err(format!(
                            "{source}: track {track:?} (kind \"param\"): target {addr:?}: no entity named {name_part:?} in this scene; entities: {}",
                            if entity_names.is_empty() { "(none)".to_string() } else { entity_names.join(", ") }
                        ));
                    }
                    Ok(Addr::Entity { name: name_part.to_string(), object: ParamObject::Entity, key: key.to_string() })
                }
            }
        }
        "light" => {
            let Some((name_part, key)) = rest.rsplit_once('.') else {
                return Err(fail("a light address needs a property: light.<name>.<prop>".to_string()));
            };
            let (row, instance) = match name_part.split_once('#') {
                None => (name_part.to_string(), None),
                Some((r, i)) => match i.parse::<u32>() {
                    Ok(i) => (r.to_string(), Some(i)),
                    Err(_) => {
                        return Err(fail(format!(
                            "{name_part:?}: the part after '#' must be an instance index (light.<name>#<i>.<prop>)"
                        )))
                    }
                },
            };
            Ok(Addr::Light { row, instance, key: key.to_string() })
        }
        // `probe.<name>.<prop>` (probe names carry no '.').
        "probe" => match rest.split_once('.') {
            Some((n, k)) if !n.is_empty() && !k.is_empty() => Ok(Addr::Probe { name: n.to_string(), key: k.to_string() }),
            _ => Err(fail("a probe address needs a name and a property: probe.<name>.<prop>".to_string())),
        },
        // `camera.<prop>` or `camera.<name>.<prop>` (camera names
        // carry no '.').
        "camera" => Ok(match rest.split_once('.') {
            None => Addr::Camera { name: None, key: rest.to_string() },
            Some((n, k)) => Addr::Camera { name: Some(n.to_string()), key: k.to_string() },
        }),
        table => Ok(Addr::Table { table: table.to_string(), key: rest.to_string() }),
    }
}

/// Find the row for (object, key), or the error naming what is valid.
fn lookup_row(object: ParamObject, key: &str, ctx_err: &dyn Fn(String) -> String) -> Result<&'static ParamRow, String> {
    if let Some(r) = PARAM_ROWS.iter().find(|r| r.object == object && r.key == key) {
        return Ok(r);
    }
    let list = animatable_list(object);
    if let Some(f) = FROZEN_ROWS
        .iter()
        .find(|f| f.object == object && (f.key == key || f.key == "*"))
    {
        return Err(ctx_err(format!(
            "`{key}` is not animatable: {}{}",
            f.reason,
            if list.is_empty() { String::new() } else { format!("; animatable here: {list}") }
        )));
    }
    Err(ctx_err(format!(
        "`{key}` is not a property of {}; animatable: {}",
        object.pattern(),
        if list.is_empty() { "(none)".to_string() } else { list }
    )))
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    Color::srgb(c / 255.0, 0.0, 0.0).to_linear().red
}

/// sRGB 0..=255 triple -> linear RGB (the same conversion Bevy applies
/// to `Color::srgb_u8` when it uploads a colour).
fn srgb255_to_linear(v: Vec3) -> Vec3 {
    let l = Color::srgb(v.x / 255.0, v.y / 255.0, v.z / 255.0).to_linear();
    Vec3::new(l.red, l.green, l.blue)
}

/// Resolve and validate every `param` track (see the module docs).
/// Coerces each keyframe value to its address type in place (uniform
/// scale -> Vec3, sRGB colour -> linear RGB) and builds the Catmull-Rom
/// spline for tracks that asked for one.
pub(super) fn resolve_param_tracks(
    tracks: &mut [Track],
    ctx: &ParamContext<'_>,
) -> Result<Vec<ParamBinding>, String> {
    let source = ctx.source;
    let mut entity_names: Vec<&str> = ctx.entities.iter().map(|e| e.name.as_str()).collect();
    entity_names.extend(ctx.models.iter().map(|m| m.name.as_str()));
    entity_names.extend(ctx.heightmaps.iter().map(|h| h.name.as_str()));

    let legacy_key_light = tracks
        .iter()
        .find(|t| t.kind == TrackKind::Scalar && t.target == "key_light")
        .map(|t| t.name.clone());
    let legacy_fov = tracks
        .iter()
        .find(|t| t.kind == TrackKind::Scalar && t.target == "camera")
        .map(|t| t.name.clone());

    let mut bindings: Vec<ParamBinding> = Vec::new();
    // (prop, driven unit) -> track name, for the one-driver rule. A
    // unit is an entity name, a light index into `ctx.lights`, or "".
    let mut driven: Vec<(ParamProp, String, String)> = Vec::new();

    for track in tracks.iter_mut() {
        if track.kind != TrackKind::Param {
            continue;
        }
        let name = track.name.clone();
        let addr_s = track.target.clone();
        if let Some((b, _)) = ctx.behaviour_set_track_value.iter().find(|(_, t)| *t == name) {
            return Err(format!(
                "{source}: [[behaviour]] {b:?}: set_track_value names track {name:?}, a `param` track — behaviour overrides only drive the translation / rotation_euler / camera / scalar kinds; drive the property from the timeline, or use a scalar track"
            ));
        }
        let err = |why: String| -> String {
            format!("{source}: track {name:?} (kind \"param\"): target {addr_s:?}: {why}")
        };
        let model_names: Vec<&str> = ctx.models.iter().map(|m| m.name.as_str()).collect();
        let addr = parse_address_rig(&addr_s, &entity_names, &model_names, source, &name)?;
        let (row, target) = match &addr {
            Addr::Entity { name: ent, object, key } => {
                let row = lookup_row(*object, key, &err)?;
                (row, ParamTarget::Entity(ent.clone()))
            }
            Addr::Light { row: lrow, instance, key } => {
                let row = lookup_row(ParamObject::Light, key, &err)?;
                (row, ParamTarget::Light { row: lrow.clone(), instance: *instance })
            }
            Addr::Camera { name: cam, key } => {
                let names: Vec<&str> = ctx.cameras.iter().filter_map(|c| c.name.as_deref()).collect();
                let cam = match (cam, ctx.named_cameras) {
                    (None, false) => String::new(),
                    (Some(n), true) if names.contains(&n.as_str()) => n.clone(),
                    (None, true) => {
                        return Err(err(format!(
                            "this scene declares named cameras ({}), so a camera address names one: camera.<name>.{key}",
                            names.join(", ")
                        )));
                    }
                    (Some(n), true) => {
                        return Err(err(format!(
                            "no [[camera]] named {n:?}; cameras: {}",
                            names.join(", ")
                        )));
                    }
                    (Some(n), false) => {
                        return Err(err(format!(
                            "camera.{n}.<prop> addresses a named camera, but this scene declares none — add [[camera]] name = {n:?}, or address camera.<prop>"
                        )));
                    }
                };
                (lookup_row(ParamObject::Camera, key, &err)?, ParamTarget::Camera(cam))
            }
            Addr::Probe { name: pname, key } => {
                if !ctx.probes.iter().any(|p| p.name == *pname) {
                    let names: Vec<&str> = ctx.probes.iter().map(|p| p.name.as_str()).collect();
                    return Err(err(format!(
                        "no [[probe]] named {pname:?}; probes: {}",
                        if names.is_empty() { "(none)".to_string() } else { names.join(", ") }
                    )));
                }
                (lookup_row(ParamObject::Probe, key, &err)?, ParamTarget::Probe(pname.clone()))
            }
            Addr::Rig { model, object, sub, key } => {
                let row = lookup_row(*object, key, &err)?;
                let m = ctx.models.iter().find(|x| &x.name == model).expect("parse_address_rig matched a model name");
                let rig = &m.model.rig;
                let target = match object {
                    ParamObject::ModelClip => {
                        if !rig.clips.iter().any(|c| c.name.as_deref() == Some(sub.as_str()))
                            && clip_index_form(sub, rig.clips.len()).is_none()
                        {
                            let names: Vec<String> = rig
                                .clips
                                .iter()
                                .map(|c| c.name.clone().unwrap_or_else(|| "(unnamed)".to_string()))
                                .collect();
                            return Err(err(format!(
                                "model {model:?} ({}) has no clip {sub:?}; clips: {}",
                                m.model.path,
                                if names.is_empty() { "(none)".to_string() } else { names.join(", ") }
                            )));
                        }
                        ParamTarget::Clip { model: model.clone(), clip: sub.clone() }
                    }
                    ParamObject::ModelMorph => ParamTarget::Morph {
                        model: model.clone(),
                        targets: resolve_morph_spec(rig, sub).map_err(|e| err(format!("model {model:?} ({}): {e}", m.model.path)))?,
                    },
                    _ => {
                        rig.resolve_node(sub).map_err(|e| err(format!("model {model:?} ({}): {e}", m.model.path)))?;
                        ParamTarget::Bone { model: model.clone(), node: sub.clone() }
                    }
                };
                (row, target)
            }
            Addr::Table { table, key } => {
                let tables = animatable_tables();
                let Some(t) = tables.iter().find(|t| **t == table.as_str()) else {
                    if let Some(f) = frozen_tables().into_iter().find(|t| *t == table.as_str()) {
                        let reason = FROZEN_ROWS
                            .iter()
                            .find(|r| r.object == ParamObject::Table(f))
                            .map(|r| r.reason)
                            .unwrap_or("");
                        return Err(err(format!(
                            "[{f}] is not animatable: {reason}; animatable tables: {}",
                            tables.join(", ")
                        )));
                    }
                    return Err(err(format!(
                        "unknown object {table:?}; addresses start with entity., light., camera. or an animatable table: {}",
                        tables.join(", ")
                    )));
                };
                (lookup_row(ParamObject::Table(t), key, &err)?, ParamTarget::Scene)
            }
        };

        // --- the object exists, and the knob applies to it --------------
        let mut units: Vec<String> = Vec::new();
        let mut light_indices: Vec<usize> = Vec::new();
        match &target {
            ParamTarget::Entity(ent) => {
                check_entity_target(ctx, row, ent, &err)?;
                units.push(ent.clone());
            }
            ParamTarget::Light { row: lrow, instance } => {
                light_indices = light_target_indices(ctx, lrow, *instance, &err)?;
                check_light_target(ctx, row, lrow, *instance, &light_indices, &err)?;
                if row.prop == ParamProp::LightIntensity {
                    if let Some(legacy) = &legacy_key_light {
                        return Err(err(format!(
                            "light intensity is already driven by scalar track {legacy:?} (target \"key_light\" writes one intensity to every light each frame) — remove one of the two"
                        )));
                    }
                }
                units.extend(light_indices.iter().map(|i| format!("#{i}")));
            }
            ParamTarget::Scene => {
                check_scene_target(ctx, row, &err)?;
                units.push(String::new());
            }
            ParamTarget::Probe(pname) => {
                units.push(format!("probe:{pname}"));
            }
            ParamTarget::Clip { model, clip } => units.push(format!("clip:{model}:{clip}")),
            ParamTarget::Morph { model, targets } => {
                units.extend(targets.iter().map(|(n, i)| format!("morph:{model}:{n}:{i}")));
            }
            ParamTarget::Bone { model, node } => units.push(format!("bone:{model}:{node}")),
            ParamTarget::Camera(cam) => {
                if matches!(row.prop, ParamProp::CameraFov | ParamProp::CameraFocalLength) {
                    if let Some(legacy) = &legacy_fov {
                        return Err(err(format!(
                            "the camera fov is already driven by scalar track {legacy:?} (target \"camera\") — remove one of the two"
                        )));
                    }
                }
                units.push(format!("camera:{cam}"));
            }
        }
        for u in &units {
            if let Some((_, _, other)) = driven.iter().find(|(p, uu, _)| *p == row.prop && uu == u) {
                return Err(err(format!(
                    "this property is already driven by param track {other:?} — two tracks on one property would fight, and the loser would silently do nothing; remove or merge one of them"
                )));
            }
        }
        for u in units {
            driven.push((row.prop, u, name.clone()));
        }

        // --- noise: numbers and [x, y, z] values only -----------------
        if let Some(n) = &track.noise {
            if matches!(row.ty, ParamType::Bool | ParamType::Color) {
                return Err(err(format!(
                    "noise_amplitude on a {} address — noise is added to numbers and [x, y, z] values only (a bool cannot be offset, and a colour offset would leave the sRGB gamut); remove the noise keys",
                    row.ty.name()
                )));
            }
            if row.ty == ParamType::Number && n.per_component {
                return Err(err(format!(
                    "noise_amplitude {:?} is per component, but {}.{} is a single number — give one number",
                    n.amplitude,
                    row.object.pattern(),
                    row.key
                )));
            }
        }

        // --- keyframe values: type + coercion ---------------------------
        for k in track.keyframes.iter_mut() {
            let bad = |given: &str| -> String {
                err(format!(
                    "keyframe at frame {}: value is {given}, but {}.{} needs {}",
                    k.frame,
                    row.object.pattern(),
                    row.key,
                    row.ty.name()
                ))
            };
            k.value = match (row.ty, k.value) {
                (ParamType::Number, TrackValue::Scalar(v)) => TrackValue::Scalar(v),
                (ParamType::Vec3, TrackValue::Vec3(v)) => TrackValue::Vec3(v),
                (ParamType::Vec3OrUniform, TrackValue::Vec3(v)) => TrackValue::Vec3(v),
                (ParamType::Vec3OrUniform, TrackValue::Scalar(s)) => TrackValue::Vec3(Vec3::splat(s)),
                (ParamType::Color, TrackValue::Vec3(v)) => {
                    let c = [v.x, v.y, v.z];
                    if c.iter().any(|x| !x.is_finite() || *x < 0.0 || *x > 255.0) {
                        return Err(err(format!(
                            "keyframe at frame {}: colour {c:?} must be [r, g, b] with each channel in 0..=255 (sRGB, like every colour knob)",
                            k.frame
                        )));
                    }
                    TrackValue::Vec3(srgb255_to_linear(v))
                }
                (ParamType::Bool, TrackValue::Bool(b)) => TrackValue::Bool(b),
                (_, TrackValue::Scalar(_)) => return Err(bad("a number")),
                (_, TrackValue::Vec3(_)) => return Err(bad("an array")),
                (_, TrackValue::Bool(_)) => return Err(bad("a bool")),
            };
            if row.ty == ParamType::Bool && !matches!(k.easing, Easing::Linear | Easing::Step) {
                return Err(err(format!(
                    "keyframe at frame {}: easing {} on a bool address — bools are step-only (a value holds until the next keyframe); omit `easing` or use \"step\"",
                    k.frame,
                    k.easing.describe()
                )));
            }
        }
        // Rebuild with the requested interpolation now that the values
        // have their final type (a uniform scale is a Vec3 here).
        let interpolation = track.interpolation;
        let rebuilt = std::mem::replace(track, Track::new("", TrackKind::Param, "", Vec::new()))
            .with_interpolation(interpolation)
            .map_err(|e| err(e))?;
        *track = rebuilt;

        // --- every keyframe and every rendered frame in range -----------
        for k in &track.keyframes {
            check_value(ctx, row, &target, &light_indices, k.value)
                .map_err(|m| format!("{m} [track {name:?} ({addr_s}), keyframe at frame {}]", k.frame))?;
        }
        let key_frames: Vec<u32> = track.keyframes.iter().map(|k| k.frame).collect();
        let mut threshold_sides: Option<(bool, u32)> = None;
        for f in 0..ctx.duration {
            let v = track.sample(f);
            check_value(ctx, row, &target, &light_indices, v).map_err(|m| {
                format!(
                    "{m} [track {name:?} ({addr_s}) at frame {f}{}]",
                    if key_frames.contains(&f) {
                        ""
                    } else {
                        ": an interpolated value — back / elastic easings and catmull_rom can overshoot the keys"
                    }
                )
            })?;
            if row.prop == ParamProp::BloomThreshold {
                if let TrackValue::Scalar(t) = v {
                    let side = t > 0.0;
                    match threshold_sides {
                        None => threshold_sides = Some((side, f)),
                        Some((s, f0)) if s != side => {
                            return Err(err(format!(
                                "bloom_threshold is {} at frame {f0} but {} at frame {f}: Bevy's bloom prefilter is a separate pipeline variant for threshold > 0, so crossing 0 mid-shot would compile a new pipeline (and drop bloom on that frame) — keep every frame at 0, or every frame above 0",
                                if s { "> 0" } else { "0" },
                                if side { "> 0" } else { "0" }
                            )));
                        }
                        _ => {}
                    }
                }
            }
        }

        bindings.push(ParamBinding {
            track: name.clone(),
            address: addr_s.clone(),
            prop: row.prop,
            ty: row.ty,
            target,
        });
    }

    check_spot_cones(ctx, tracks, &bindings)?;
    check_grading_frames(ctx, tracks, &bindings)?;
    Ok(bindings)
}

/// Entity-object rules: who owns the entity's transform / material.
fn check_entity_target(
    ctx: &ParamContext<'_>,
    row: &ParamRow,
    ent: &str,
    err: &dyn Fn(String) -> String,
) -> Result<(), String> {
    if ctx.particle_names.iter().any(|n| n == ent) {
        return Err(err(format!(
            "{ent:?} is a particle — the particle system owns particle transforms and the emitter's shared material (they are a pure function of the frame index); shape the swarm with the [entity.particles] knobs instead"
        )));
    }
    if ctx.physics_names.iter().any(|n| n == ent) {
        return Err(err(format!(
            "{ent:?} is a physics body — the physics solver owns body transforms (it writes them back every step); a param track on it is refused like translation / rotation tracks are"
        )));
    }
    if ctx
        .character_names
        .iter()
        .any(|n| ent == n || ent.starts_with(&format!("{n}#")))
    {
        return Err(err(format!(
            "{ent:?} is part of a character kit driven by the [character] controller; gameplay-driven entities take no timeline tracks"
        )));
    }
    match row.object {
        ParamObject::Entity if row.prop == ParamProp::EntityColor => {
            if ctx.style != "pbr" {
                return Err(err(format!(
                    "`color` is animatable in style \"pbr\" only (the {} pack derives its band colours from the sRGB colour once, at spawn)",
                    ctx.style
                )));
            }
            if let Some(m) = ctx.models.iter().find(|m| m.name == ent) {
                // WP-I1: a model's colour track writes the base-colour
                // factor of every material of the model each frame.
                if m.material.any_factor(|f| f.base_color.is_some()) {
                    return Err(err(format!(
                        "{ent:?} is a glTF model with a static [entity.material] base_color; the colour track writes the base colour of every material of the model each frame, so the static value would never show — remove one of them"
                    )));
                }
            }
        }
        ParamObject::Entity => {}
        ParamObject::EntityMaterial => {
            if ctx.style != "pbr" {
                return Err(err(format!(
                    "[entity.material] knobs are animatable in style \"pbr\" only (the {} shader has no roughness / metalness / transmission model)",
                    ctx.style
                )));
            }
            if let Some(m) = ctx.models.iter().find(|m| m.name == ent) {
                // WP-I1: a model takes roughness / metalness tracks (the
                // factors its [entity.material] overrides); every other
                // StandardMaterial field stays the file's.
                let (key, clash) = match row.prop {
                    ParamProp::MatRoughness => ("roughness", m.material.any_factor(|f| f.roughness.is_some())),
                    ParamProp::MatMetalness => ("metalness", m.material.any_factor(|f| f.metalness.is_some())),
                    _ => {
                        return Err(err(format!(
                            "{ent:?} is a glTF model — its materials come from the file; a model's material animates through entity.{ent}.color, entity.{ent}.material.roughness and entity.{ent}.material.metalness only"
                        )));
                    }
                };
                if m.material.all.knobs.is_unlit() {
                    return Err(err(format!(
                        "{ent:?} is a glTF model with [entity.material] unlit = true, which ignores {key}; remove the track or unlit"
                    )));
                }
                if clash {
                    return Err(err(format!(
                        "{ent:?} is a glTF model with a static [entity.material] {key}; the track writes {key} on every material of the model each frame, so the static value would never show — remove one of them"
                    )));
                }
                return Ok(());
            }
            let material = ctx
                .entities
                .iter()
                .find(|e| e.name == ent)
                .map(|e| &e.material)
                .or_else(|| ctx.heightmaps.iter().find(|h| h.name == ent).map(|h| &h.material));
            if let Some(m) = material {
                if row.prop == ParamProp::MatIor && m.transmission == 0.0 {
                    return Err(err(format!(
                        "ior is inert without transmission > 0 (it shapes specular refraction only); set a static [entity.material] transmission > 0 on {ent:?} or remove the track"
                    )));
                }
                if row.prop == ParamProp::MatThickness && m.transmission == 0.0 && m.diffuse_transmission == 0.0 {
                    return Err(err(format!(
                        "thickness is inert without transmission > 0 or diffuse_transmission > 0 (it shapes the transmitted ray, and there is no transmitted ray); set one on {ent:?} or remove the track"
                    )));
                }
                // WP-B2: a track never switches a layer on (crossing 0
                // switches the StandardMaterial shader variant), and
                // follows the static table's inert / contradiction rules.
                let k = &m.standard;
                let need = |on: bool, rule: &str| -> Result<(), String> {
                    if on { Ok(()) } else { Err(err(format!("{rule}; set it on {ent:?} or remove the track"))) }
                };
                if k.is_unlit() {
                    return Err(err(format!(
                        "{ent:?} has unlit = true, which ignores every shading knob; remove the track or unlit"
                    )));
                }
                match row.prop {
                    ParamProp::MatClearcoat | ParamProp::MatClearcoatRoughness => need(
                        m.clearcoat_layer_on(),
                        "clearcoat tracks need a static [entity.material] clearcoat > 0 (a track never switches the clearcoat layer on)",
                    )?,
                    ParamProp::MatAnisotropyStrength | ParamProp::MatAnisotropyRotation => need(
                        k.anisotropy_on(),
                        "anisotropy tracks need a static [entity.material] anisotropy_strength > 0 (a track never switches anisotropy on, and the mesh tangents are generated at spawn)",
                    )?,
                    ParamProp::MatEmissive => need(
                        !m.maps.as_ref().is_some_and(|x| x.has(crate::texture::MapSlot::Emissive)),
                        "emissive is set by [entity.material.maps.emissive] (white * strength) on this entity; one slot takes one source",
                    )?,
                    ParamProp::MatEmissiveExposureWeight => need(
                        k.emissive.is_some_and(|c| c.iter().any(|v| *v > 0.0))
                            || m.maps.as_ref().is_some_and(|x| x.has(crate::texture::MapSlot::Emissive)),
                        "emissive_exposure_weight is inert without a static emission (emissive > 0 or an emissive map)",
                    )?,
                    ParamProp::MatReflectance | ParamProp::MatSpecularTint => need(
                        !(m.metalness == Some(1.0)
                            && !m.metalness_map
                            && !m.maps.as_ref().is_some_and(|x| x.has(crate::texture::MapSlot::Metallic))),
                        "reflectance / specular_tint are inert with metalness = 1",
                    )?,
                    _ => {}
                }
            }
        }
        ParamObject::EntityReflector => {
            if !ctx.reflectors.iter().any(|r| r.entity == ent) {
                return Err(err(format!(
                    "{ent:?} has no [entity.reflector] table, so there is no reflection to drive; add the table (with the static start values) or remove the track"
                )));
            }
            if row.prop == ParamProp::ReflDistortion {
                let has_normal_map = ctx
                    .entities
                    .iter()
                    .find(|e| e.name == ent)
                    .is_some_and(|e| e.material.needs_normal_map());
                if !has_normal_map {
                    return Err(err(format!(
                        "distortion offsets the reflection by the normal map's tilt, and {ent:?} has no normal map ([entity.material] normal_strength > 0 or a normal / height map), so the track would do nothing"
                    )));
                }
            }
        }
        // `lookup_row` already refused every emitter key (all frozen).
        _ => {}
    }
    Ok(())
}

/// Indices into `ctx.lights` that a light address covers.
fn light_target_indices(
    ctx: &ParamContext<'_>,
    row: &str,
    instance: Option<u32>,
    err: &dyn Fn(String) -> String,
) -> Result<Vec<usize>, String> {
    let names: Vec<&str> = ctx.light_dtos.iter().filter_map(|l| l.name.as_deref()).collect();
    let all: Vec<usize> = ctx
        .lights
        .iter()
        .enumerate()
        .filter(|(_, l)| l.name.as_deref() == Some(row))
        .map(|(i, _)| i)
        .collect();
    if all.is_empty() {
        return Err(err(format!(
            "no light named {row:?}; named lights: {} (give a [[light]] a `name` to address it)",
            if names.is_empty() { "(none)".to_string() } else { names.join(", ") }
        )));
    }
    match instance {
        None => Ok(all),
        Some(i) => {
            let count = ctx.lights[all[0]].extras.instance.map(|(_, n)| n).unwrap_or(1);
            if ctx.lights[all[0]].extras.instance.is_none() {
                return Err(err(format!(
                    "light {row:?} is a single light (no `count`), so it has no instance #{i} — address it as light.{row}.<prop>"
                )));
            }
            match all
                .iter()
                .find(|&&li| ctx.lights[li].extras.instance.map(|(k, _)| k) == Some(i))
            {
                Some(&li) => Ok(vec![li]),
                None => Err(err(format!(
                    "light {row:?} has instances #0..#{} (count = {count}), not #{i}",
                    count - 1
                ))),
            }
        }
    }
}

/// Light-object rules: kind, style, cookie, many-lights variation.
fn check_light_target(
    ctx: &ParamContext<'_>,
    row: &ParamRow,
    lrow: &str,
    instance: Option<u32>,
    indices: &[usize],
    err: &dyn Fn(String) -> String,
) -> Result<(), String> {
    let first = &ctx.lights[indices[0]];
    let kind = first.kind.name();
    let kinds_ok: &[LightKind] = match row.prop {
        ParamProp::LightPosition | ParamProp::LightRange => &[LightKind::Point, LightKind::Spot, LightKind::Rect],
        ParamProp::LightRadius => &[LightKind::Point, LightKind::Spot],
        ParamProp::LightDirection => &[LightKind::Directional, LightKind::Spot, LightKind::Rect],
        ParamProp::LightInnerAngle | ParamProp::LightOuterAngle => &[LightKind::Spot],
        ParamProp::LightWidth | ParamProp::LightHeight => &[LightKind::Rect],
        ParamProp::LightSoftShadowSize | ParamProp::LightSunDiskAngle | ParamProp::LightSunDiskIntensity => {
            &[LightKind::Directional]
        }
        _ => &[LightKind::Point, LightKind::Directional, LightKind::Spot, LightKind::Rect],
    };
    if !kinds_ok.contains(&first.kind) {
        return Err(err(format!(
            "light {lrow:?} is a {kind} light, and `{}` does not apply to it (it applies to {} lights)",
            row.key,
            kinds_ok
                .iter()
                .map(|k| k.name())
                .collect::<Vec<_>>()
                .join(" / ")
        )));
    }
    // WP9: toon / flat animate every light property through the
    // general light loop (such a track switches the loop on — see
    // `convert`, `StyleParams::light_loop`); wire's faces are unlit.
    let lit_only = !matches!(row.prop, ParamProp::LightIntensity);
    if lit_only && ctx.style == "wire" {
        return Err(err(format!(
            "light `{}` is not animatable in style \"wire\" (the wire faces are unlit — no light colour, position, range or radius reaches them); animate it in pbr, toon or flat",
            row.key
        )));
    }
    if matches!(row.prop, ParamProp::LightPosition | ParamProp::LightDirection) && first.cookie.is_some() {
        return Err(err(format!(
            "light {lrow:?} has a [light.cookie]: the cookie projection and its occluder geometry are placed at spawn from the static position / direction, so moving the light would detach them"
        )));
    }
    if row.prop == ParamProp::LightSoftShadowSize && !matches!(first.soft_shadows, SoftShadows::Size(_)) {
        return Err(err(format!(
            "light {lrow:?} has no static `soft_shadow_size`, so it renders hard shadows (a different shader path); set a static soft_shadow_size > 0 so the track animates an existing penumbra"
        )));
    }
    if matches!(row.prop, ParamProp::LightSunDiskAngle | ParamProp::LightSunDiskIntensity) && first.sun_disk.is_none() {
        return Err(err(format!(
            "light {lrow:?} sets no static `sun_disk_angle` / `sun_disk_intensity` (and needs [atmosphere]); set one so the track animates an existing sun disk"
        )));
    }
    if first.kind == LightKind::Directional && ctx.atmosphere.is_some_and(|a| a.environment.is_some()) {
        return Err(err(format!(
            "light {lrow:?} is a directional light, which lights the [atmosphere] sky, and the scene sets [atmosphere] environment_light = true: {ATMOSPHERE_ENV_LAG}"
        )));
    }
    let dto = ctx.light_dtos.iter().find(|l| l.name.as_deref() == Some(lrow));
    if instance.is_none() && indices.len() > 1 {
        if let Some(d) = dto {
            if row.prop == ParamProp::LightIntensity && d.keys.has_intensity_variation() {
                return Err(err(format!(
                    "light row {lrow:?} has `intensity_variation`; a row-wide intensity track writes one intensity to every instance, erasing the variation — remove one, or address single instances (light.{lrow}#<i>.intensity)"
                )));
            }
            if row.prop == ParamProp::LightColor && d.keys.hue_variation.is_some_and(|h| h.0 > 0.0) {
                return Err(err(format!(
                    "light row {lrow:?} has `hue_variation`; a row-wide colour track writes one colour to every instance, erasing the variation — remove one, or address single instances (light.{lrow}#<i>.color)"
                )));
            }
        }
    }
    Ok(())
}

/// Scene-table / camera rules: the table's switch must be on.
fn check_scene_target(ctx: &ParamContext<'_>, row: &ParamRow, err: &dyn Fn(String) -> String) -> Result<(), String> {
    let key = row.key;
    let missing = |rule: &str| -> Result<(), String> {
        Err(err(format!("{}.{key} is animated but {rule}", row.object.pattern())))
    };
    use ParamProp::*;
    match row.prop {
        DofFocalDistance | DofApertureFStops | DofSensorHeight | DofMaxCoc if !ctx.dof.enabled => {
            missing("depth of field is off; [dof] knobs need an enabled [dof] table")
        }
        BloomIntensity | BloomLowFrequencyBoost | BloomLowFrequencyBoostCurvature | BloomHighPassFrequency
        | BloomThreshold | BloomThresholdSoftness
            if ctx.post.bloom.is_none() =>
        {
            missing("bloom is off; bloom knobs need `bloom = true` in [post]")
        }
        VignetteStrength if ctx.post.vignette.is_none() => {
            missing("the vignette is off (the strength is the switch); set a static `vignette_strength` > 0 in [post] so the pass exists")
        }
        ChromaticAberrationStrength if ctx.post.chromatic_aberration.is_none() => {
            missing("chromatic aberration is off (the strength is the switch); set a static `chromatic_aberration_strength` > 0 in [post]")
        }
        FilmGrainStrength if ctx.post.film_grain.is_none() => {
            missing("film grain is off (the strength is the switch); set a static `film_grain_strength` > 0 in [post]")
        }
        HalftoneStrength if ctx.post.halftone.is_none() => {
            missing("halftone is off (the strength is the switch); set a static `halftone_strength` > 0 in [post]")
        }
        AutoExposureTarget | AutoExposureSpeed if ctx.post.auto_exposure.is_none() => {
            missing("auto_exposure is off; auto_exposure knobs need `auto_exposure = true` in [post]")
        }
        FogDensity | FogDirectionalLightColor => match ctx.environment {
            None => missing("there is no [environment] table (distance fog comes from the preset)"),
            Some(env) if env.fog_density <= 0.0 => missing(
                "distance fog is off (the preset / static fog_density is 0, so no fog component exists); set a static [environment] fog_density > 0",
            ),
            Some(env)
                if row.prop == FogDirectionalLightColor && env.fog_directional_light_color.is_none() =>
            {
                missing(
                    "fog inscattering is off (no static fog_directional_light_color, so Bevy's term is disabled); set a static [environment] fog_directional_light_color so the track animates an existing term",
                )
            }
            _ => Ok(()),
        },
        AmbientBrightness => {
            // WP-G: one driver per value. The camera's flat ambient
            // light exists when [lighting] sets it, or from an
            // [environment] preset without [gi]; a static
            // [lighting] ambient_brightness next to this track would
            // be overwritten on every frame.
            let (lit_color, lit_brightness) = ctx.lighting_ambient;
            if lit_brightness {
                Err(err(format!(
                    "{}.{key} is animated but [lighting] ambient_brightness also sets it — one driver per value: the track writes the brightness on every frame, so the static key would never show. Remove the static key (set [lighting] ambient_color alone to give the track a light to drive) or remove the track",
                    row.object.pattern()
                )))
            } else if lit_color {
                Ok(())
            } else if ctx.environment.is_none() {
                missing("there is no camera ambient light to drive: add [lighting] ambient_color (works without a preset) or an [environment] preset")
            } else if ctx.gi {
                missing("with [gi] the preset adds no camera ambient light (the sky environment map lights the scene), so there is nothing to drive; set [lighting] ambient_color to create one")
            } else {
                Ok(())
            }
        }
        VolDensity | VolColor | VolAbsorption | VolScattering | VolScatteringAsymmetry | VolLightTint
        | VolLightIntensity | VolAmbientColor | VolAmbientIntensity
            if ctx.volumetrics.is_none() =>
        {
            missing("volumetric fog is off; [volumetrics] knobs need an enabled [volumetrics] table")
        }
        VolScatteringAsymmetry
            if !ctx.lights.iter().any(|l| l.volumetric && l.kind == LightKind::Directional) =>
        {
            missing("scattering_asymmetry only shapes directional-light shafts (Bevy's point/spot-light fog scattering is isotropic) and no directional light has `volumetric = true`")
        }
        AoRadius | AoThickness if !ctx.ao.enabled => {
            missing("ambient occlusion is off; [ao] knobs need an enabled [ao] table")
        }
        MotionBlurShutterAngle if !ctx.motion_blur.enabled => {
            missing("motion blur is off; [motion-blur] knobs need an enabled [motion-blur] table")
        }
        LensDistortionIntensity | LensDistortionScale | LensDistortionEdgeCurvature
            if ctx.post.lens_distortion.is_none() =>
        {
            missing("lens distortion is off (the intensity is the switch); set a static non-zero `lens_distortion_intensity` in [post] so the effect exists")
        }
        SharpeningStrength if ctx.aa.cas.is_none() => {
            missing("sharpening is off (the strength is the switch); set a static `sharpening_strength` > 0 in [aa] so the pass exists")
        }
        GradingExposure | GradingTemperature | GradingTint | GradingHue | GradingPostSaturation
        | GradingSection(..)
            if ctx.post.color_grading.is_none() =>
        {
            missing("there is no [color-grading] table; grading knobs need the table (write the static start values there)")
        }
        ContactThickness | ContactLength if ctx.shadows.contact.is_none() => {
            missing("contact shadows are off; these knobs need [shadows] contact = true")
        }
        SkyboxBrightness | SkyboxRotation if ctx.skybox.is_none() => missing("there is no [skybox] table"),
        SkyboxEnvironmentIntensity if ctx.skybox.and_then(|s| s.environment_intensity).is_none() => {
            missing("the skybox does not light the scene; it needs [skybox] environment_light = true")
        }
        AtmosphereGroundAlbedo if ctx.atmosphere.is_none() => missing("there is no [atmosphere] table"),
        AtmosphereGroundAlbedo if ctx.atmosphere.is_some_and(|a| a.environment.is_some()) => Err(err(format!(
            "atmosphere.ground_albedo changes the [atmosphere] sky, and the scene sets [atmosphere] environment_light = true: {ATMOSPHERE_ENV_LAG}"
        ))),
        _ => Ok(()),
    }
}

/// One value against the static knob's validator.
fn check_value(
    ctx: &ParamContext<'_>,
    row: &ParamRow,
    target: &ParamTarget,
    light_indices: &[usize],
    v: TrackValue,
) -> Result<(), String> {
    let source = ctx.source;
    let s = |v: TrackValue| match v {
        TrackValue::Scalar(x) => x,
        _ => f32::NAN,
    };
    let v3 = |v: TrackValue| match v {
        TrackValue::Vec3(x) => x,
        _ => Vec3::NAN,
    };
    let ent = match target {
        ParamTarget::Entity(e) => e.as_str(),
        _ => "",
    };
    let light_kind = light_indices.first().map(|i| ctx.lights[*i].kind.name());
    use ParamProp::*;
    match row.prop {
        EntityScale => {
            let x = v3(v);
            entity_scale_check(source, ent, [x.x, x.y, x.z]).map(|_| ())
        }
        EntityVisible => Ok(()),
        EntityColor | LightColor | FogDirectionalLightColor | VolColor | VolLightTint | VolAmbientColor => {
            let x = v3(v);
            // The keys were checked in sRGB 0..=255; an interpolated
            // (overshooting) value must stay inside that gamut too.
            let hi = srgb_channel_to_linear(255.0);
            if [x.x, x.y, x.z].iter().any(|c| !c.is_finite() || *c < 0.0 || *c > hi) {
                return Err(format!(
                    "{source}: colour {} must stay within sRGB 0..=255 on every channel (linear {:?})",
                    row.key,
                    [x.x, x.y, x.z]
                ));
            }
            Ok(())
        }
        MatRoughness => material_roughness_check(source, ent, s(v)).map(|_| ()),
        MatMetalness => material_metalness_check(source, ent, s(v)).map(|_| ()),
        MatIor => material_ior_check(source, ent, s(v)).map(|_| ()),
        MatThickness => material_thickness_check(source, ent, s(v)).map(|_| ()),
        MatClearcoat | MatAnisotropyStrength => {
            let x = s(v);
            if !x.is_finite() || x <= 0.0 || x > 1.0 {
                return Err(format!(
                    "{source}: entity {ent:?} [entity.material] {} must stay in (0, 1] at every frame (0 switches the StandardMaterial shader variant, which a track never does), got {x}",
                    row.key
                ));
            }
            Ok(())
        }
        MatClearcoatRoughness | MatEmissiveExposureWeight | MatReflectance => {
            material_ranged(source, ent, row.key, s(v), 0.0, 1.0).map(|_| ())
        }
        MatAnisotropyRotation => material_anisotropy_rotation_check(source, ent, s(v)).map(|_| ()),
        MatEmissive => {
            let x = v3(v);
            material_emissive_check(source, ent, [x.x, x.y, x.z]).map(|_| ())
        }
        ReflStrength => reflector_unit_check(source, ent, "strength", s(v)).map(|_| ()),
        ReflFresnel => reflector_unit_check(source, ent, "fresnel", s(v)).map(|_| ()),
        ReflBlur => reflector_blur_check(source, ent, s(v)).map(|_| ()),
        ReflDistortion => reflector_distortion_check(source, ent, s(v)).map(|_| ()),
        MatSpecularTint | ReflTint => {
            let x = v3(v);
            let hi = srgb_channel_to_linear(255.0);
            if [x.x, x.y, x.z].iter().any(|c| !c.is_finite() || *c < 0.0 || *c > hi) {
                return Err(format!(
                    "{source}: colour {} must stay within sRGB 0..=255 on every channel (linear {:?})",
                    row.key,
                    [x.x, x.y, x.z]
                ));
            }
            Ok(())
        }
        LightIntensity => {
            // The static `intensity` has no range rule; a value must at
            // least be a number.
            let x = s(v);
            if !x.is_finite() {
                return Err(format!("{source}: light intensity must be finite, got {x}"));
            }
            Ok(())
        }
        LightPosition => {
            let x = v3(v);
            if !x.is_finite() {
                return Err(format!(
                    "{source}: light kind {:?}: position {:?} must be finite",
                    light_kind.unwrap_or("point"),
                    [x.x, x.y, x.z]
                ));
            }
            Ok(())
        }
        LightDirection => {
            let x = v3(v);
            light_direction_check(source, light_kind.unwrap_or("spot"), [x.x, x.y, x.z]).map(|_| ())
        }
        LightRange => light_range_check(source, light_kind.unwrap_or("point"), s(v)).map(|_| ()),
        LightRadius => crate::many_lights::radius_check(source, light_kind.unwrap_or("point"), s(v)).map(|_| ()),
        LightOuterAngle => spot_outer_angle_check(source, s(v)).map(|_| ()),
        // Checked per frame against the outer cone in `check_spot_cones`.
        LightInnerAngle => {
            let x = s(v);
            spot_inner_angle_check(source, x, 90.0).map(|_| ())
        }
        CameraFov => camera_fov_check(&format!("{source}: camera.fov (radians)"), s(v)).map(|_| ()),
        CameraFocalLength => {
            let x = s(v);
            if !x.is_finite() || x <= 0.0 {
                return Err(format!("{source}: camera focal_length must be finite and > 0 millimetres, got {x}"));
            }
            Ok(())
        }
        CameraRoll => {
            let x = s(v);
            if !x.is_finite() {
                return Err(format!("{source}: camera roll must be finite degrees, got {x}"));
            }
            Ok(())
        }
        CameraOrthoHeight => {
            let x = s(v);
            if !x.is_finite() || x <= 0.0 {
                return Err(format!("{source}: camera ortho_height must be finite and > 0, got {x}"));
            }
            Ok(())
        }
        DofFocalDistance => dof_finite_pos(source, "focal_distance", s(v)).map(|_| ()),
        DofApertureFStops => dof_finite_pos(source, "aperture_f_stops", s(v)).map(|_| ()),
        DofSensorHeight => dof_finite_pos(source, "sensor_height", s(v)).map(|_| ()),
        DofMaxCoc => dof_finite_pos(source, "max_circle_of_confusion_diameter", s(v)).map(|_| ()),
        BloomIntensity => post_finite_nonneg(source, "bloom_intensity", s(v)).map(|_| ()),
        BloomLowFrequencyBoost => post_finite_nonneg(source, "bloom_low_frequency_boost", s(v)).map(|_| ()),
        BloomLowFrequencyBoostCurvature => {
            post_finite_unit(source, "bloom_low_frequency_boost_curvature", s(v)).map(|_| ())
        }
        BloomHighPassFrequency => post_finite_unit(source, "bloom_high_pass_frequency", s(v)).map(|_| ()),
        BloomThreshold => post_finite_nonneg(source, "bloom_threshold", s(v)).map(|_| ()),
        BloomThresholdSoftness => post_finite_unit(source, "bloom_threshold_softness", s(v)).map(|_| ()),
        VignetteStrength => post_finite_unit(source, "vignette_strength", s(v)).map(|_| ()),
        ChromaticAberrationStrength => post_finite_unit(source, "chromatic_aberration_strength", s(v)).map(|_| ()),
        FilmGrainStrength => post_finite_unit(source, "film_grain_strength", s(v)).map(|_| ()),
        HalftoneStrength => post_finite_unit(source, "halftone_strength", s(v)).map(|_| ()),
        AutoExposureTarget => auto_exposure_target_check(source, s(v)).map(|_| ()),
        AutoExposureSpeed => post_finite_unit(source, "auto_exposure_speed", s(v)).map(|_| ()),
        FogDensity => fog_density_check(source, s(v)).map(|_| ()),
        AmbientBrightness => {
            let x = s(v);
            if !x.is_finite() || x < 0.0 {
                return Err(format!(
                    "{source}: [environment] ambient_brightness must be finite and >= 0, got {x}"
                ));
            }
            Ok(())
        }
        VolDensity => volumetrics_nonneg(source, "density", s(v)).map(|_| ()),
        VolAbsorption => volumetrics_nonneg(source, "absorption", s(v)).map(|_| ()),
        VolScattering => volumetrics_nonneg(source, "scattering", s(v)).map(|_| ()),
        VolScatteringAsymmetry => volumetrics_asymmetry_check(source, s(v)).map(|_| ()),
        VolLightIntensity => volumetrics_nonneg(source, "light_intensity", s(v)).map(|_| ()),
        VolAmbientIntensity => volumetrics_nonneg(source, "ambient_intensity", s(v)).map(|_| ()),
        AoRadius => ao_radius_check(source, s(v)).map(|_| ()),
        AoThickness => ao_thickness_check(source, s(v)).map(|_| ()),
        MotionBlurShutterAngle => motion_blur_shutter_check(source, s(v)).map(|_| ()),
        CameraEv100 => super::camera::camera_ev100_check(&format!("{source}: camera"), s(v)).map(|_| ()),
        CameraApertureFStops => super::camera::camera_physical_check(&format!("{source}: camera"), "aperture_f_stops", s(v)).map(|_| ()),
        CameraShutterSpeedS => super::camera::camera_physical_check(&format!("{source}: camera"), "shutter_speed_s", s(v)).map(|_| ()),
        CameraSensitivityIso => super::camera::camera_physical_check(&format!("{source}: camera"), "sensitivity_iso", s(v)).map(|_| ()),
        // Animated frames may pass through 0: Bevy then skips the
        // effect on that frame (the undistorted image, which is what
        // 0 means). The effect-stack pipeline is prepared for every
        // camera regardless, so no pipeline compiles mid-shot.
        LensDistortionIntensity => {
            let x = s(v);
            if !x.is_finite() {
                return Err(format!("{source}: lens_distortion_intensity must be finite, got {x}"));
            }
            Ok(())
        }
        LensDistortionScale => lens_distortion_scale_check(source, s(v)).map(|_| ()),
        LensDistortionEdgeCurvature => lens_distortion_edge_curvature_check(source, s(v)).map(|_| ()),
        SharpeningStrength => sharpening_strength_check(source, s(v)).map(|_| ()),
        GradingExposure => grading_finite(source, "exposure", s(v)).map(|_| ()),
        GradingTemperature => grading_finite(source, "temperature", s(v)).map(|_| ()),
        GradingTint => grading_finite(source, "tint", s(v)).map(|_| ()),
        GradingHue => grading_hue(source, s(v)).map(|_| ()),
        GradingPostSaturation => grading_nonneg(source, "post_saturation", s(v)).map(|_| ()),
        GradingSection(sec, field) => {
            let key = format!("{}.{}", GRADING_SECTIONS[sec as usize], GRADING_SECTION_FIELDS[field as usize]);
            match field {
                2 => grading_gamma(source, &key, s(v)).map(|_| ()),
                4 => grading_finite(source, &key, s(v)).map(|_| ()),
                _ => grading_nonneg(source, &key, s(v)).map(|_| ()),
            }
        }
        LightWidth => rect_size_check(source, "width", s(v)).map(|_| ()),
        LightHeight => rect_size_check(source, "height", s(v)).map(|_| ()),
        LightSoftShadowSize => soft_shadow_size_check(source, s(v)).map(|_| ()),
        LightSunDiskAngle => sun_disk_angle_check(source, s(v)).map(|_| ()),
        LightSunDiskIntensity => sun_disk_intensity_check(source, s(v)).map(|_| ()),
        ContactThickness => contact_knob_check(source, "contact_thickness", s(v)).map(|_| ()),
        ContactLength => contact_knob_check(source, "contact_length", s(v)).map(|_| ()),
        SkyboxBrightness => skybox_nonneg(source, "brightness", s(v)).map(|_| ()),
        SkyboxEnvironmentIntensity => skybox_nonneg(source, "environment_intensity", s(v)).map(|_| ()),
        SkyboxRotation => {
            let x = v3(v);
            skybox_rotation_check(source, [x.x, x.y, x.z]).map(|_| ())
        }
        AtmosphereGroundAlbedo => {
            let x = v3(v);
            atmosphere_albedo_check(source, [x.x, x.y, x.z]).map(|_| ())
        }
        ProbeIntensity => {
            let n = match target {
                ParamTarget::Probe(n) => n.as_str(),
                _ => "",
            };
            probe_intensity_check(source, n, s(v)).map(|_| ())
        }
        ClipWeight => {
            let x = s(v);
            if !x.is_finite() || !(0.0..=1.0).contains(&x) {
                return Err(format!("{source}: clip weight must be finite and in [0, 1] (the static [[animation]] weight rule), got {x}"));
            }
            Ok(())
        }
        ClipSpeed => {
            let x = s(v);
            if !x.is_finite() || x <= 0.0 || x > 100.0 {
                return Err(format!("{source}: clip speed must be finite and in (0, 100], got {x} (a clip never plays backwards or stops by a speed track; scrub it with a `time` track instead)"));
            }
            Ok(())
        }
        ClipTime => {
            let x = s(v);
            let duration = match target {
                ParamTarget::Clip { model, clip } => ctx
                    .models
                    .iter()
                    .find(|m| &m.name == model)
                    .and_then(|m| {
                        let clips = &m.model.rig.clips;
                        clips
                            .iter()
                            .position(|c| c.name.as_deref() == Some(clip.as_str()))
                            .or_else(|| clip_index_form(clip, clips.len()))
                            .map(|i| &clips[i])
                    })
                    .map(|c| c.duration)
                    .unwrap_or(0.0),
                _ => 0.0,
            };
            if !x.is_finite() || x < 0.0 || x > duration {
                return Err(format!("{source}: clip time must be finite and in [0, {duration}] (the clip's length in seconds), got {x}"));
            }
            Ok(())
        }
        MorphWeight => {
            let x = s(v);
            if !x.is_finite() || !(-1.0..=1.0).contains(&x) {
                return Err(format!("{source}: morph target weight must be finite and in [-1, 1], got {x}"));
            }
            Ok(())
        }
        BoneRotation | BoneTranslation => {
            let x = v3(v);
            if !x.is_finite() {
                return Err(format!("{source}: bone {} must be finite, got {:?}", row.key, [x.x, x.y, x.z]));
            }
            Ok(())
        }
        BoneScale => {
            let x = v3(v);
            if !x.is_finite() || x.min_element() <= 0.0 {
                return Err(format!("{source}: bone scale must be finite with every component > 0, got {:?}", [x.x, x.y, x.z]));
            }
            Ok(())
        }
    }
}

/// WP-E2: resolve a morph target spec of one model to (mesh node,
/// target index) pairs. `<target>` is a target name (every mesh node
/// that has a target of that name), `<node>/<target>` restricts it to
/// one mesh node, and a decimal `<index>` (or `<node>/<index>`)
/// addresses a target by index when no target carries that name. The
/// error lists the morphed nodes and their targets.
pub(super) fn resolve_morph_spec(rig: &crate::gltf_spike::GltfRig, spec: &str) -> Result<Vec<(String, usize)>, String> {
    let list = || -> String {
        if rig.morph_meshes.is_empty() {
            return "(none — this model has no morph targets)".to_string();
        }
        rig.morph_meshes
            .iter()
            .map(|m| format!("node {:?}: {}", m.node_name, crate::gltf_spike::GltfRig::describe_targets(m)))
            .collect::<Vec<_>>()
            .join("; ")
    };
    if rig.morph_meshes.is_empty() {
        return Err(format!("no morph targets to address; morph targets: {}", list()));
    }
    let match_in = |m: &crate::gltf_spike::MorphMesh, t: &str| -> Option<usize> {
        if let Some(i) = m.names.iter().position(|n| n == t) {
            return Some(i);
        }
        t.parse::<usize>().ok().filter(|i| *i < m.count)
    };
    // `<node>/<target>`: a node name that is a morphed mesh node.
    let mut scoped: Option<(String, &str)> = None;
    let mut nodes_sorted: Vec<&crate::gltf_spike::MorphMesh> = rig.morph_meshes.iter().collect();
    nodes_sorted.sort_by_key(|m| std::cmp::Reverse(m.node_name.len()));
    for m in nodes_sorted {
        if let Some(t) = spec.strip_prefix(m.node_name.as_str()).and_then(|r| r.strip_prefix('/')) {
            scoped = Some((m.node_name.clone(), t));
            break;
        }
    }
    let mut out = Vec::new();
    match scoped {
        Some((node, t)) => {
            let meshes: Vec<&crate::gltf_spike::MorphMesh> = rig.morph_meshes.iter().filter(|m| m.node_name == node).collect();
            if meshes.len() > 1 {
                return Err(format!("{} morphed nodes are named {node:?} — that name cannot be addressed; morph targets: {}", meshes.len(), list()));
            }
            match match_in(meshes[0], t) {
                Some(i) => out.push((node, i)),
                None => return Err(format!("node {node:?} has no morph target {t:?}; morph targets: {}", list())),
            }
        }
        None => {
            for m in &rig.morph_meshes {
                if let Some(i) = match_in(m, spec) {
                    if rig.morph_meshes.iter().filter(|x| x.node_name == m.node_name).count() > 1 {
                        return Err(format!("{} morphed nodes are named {:?} — that name cannot be addressed", rig.morph_meshes.iter().filter(|x| x.node_name == m.node_name).count(), m.node_name));
                    }
                    out.push((m.node_name.clone(), i));
                }
            }
            if out.is_empty() {
                return Err(format!("no morph target {spec:?}; morph targets: {}", list()));
            }
        }
    }
    Ok(out)
}

/// `[color-grading]` per-frame rules for animated grading knobs: the
/// white point stays valid with both temperature and tint at their
/// frame values, and the tonemapping pipeline variant
/// (`grading_variant`: hue / white balance / sections on or off) is
/// the same at every rendered frame — a change would compile a new
/// pipeline mid-shot (see `grading_variant`).
fn check_grading_frames(ctx: &ParamContext<'_>, tracks: &[Track], bindings: &[ParamBinding]) -> Result<(), String> {
    let Some(base) = &ctx.post.color_grading else {
        return Ok(());
    };
    let grading: Vec<(&ParamBinding, &Track)> = bindings
        .iter()
        .filter(|b| b.address.starts_with("color-grading."))
        .filter_map(|b| tracks.iter().find(|t| t.name == b.track).map(|t| (b, t)))
        .collect();
    if grading.is_empty() {
        return Ok(());
    }
    let at = |f: u32| -> ColorGrading {
        let mut g = base.clone();
        for (b, t) in &grading {
            let TrackValue::Scalar(x) = t.sample(f) else { continue };
            write_grading(&mut g, b.prop, x);
        }
        g
    };
    let names = |which: usize| -> String {
        let keys: &[&str] = match which {
            0 => &["hue"],
            1 => &["temperature", "tint"],
            _ => &["shadows.", "midtones.", "highlights."],
        };
        grading
            .iter()
            .filter(|(b, _)| {
                let k = b.address.trim_start_matches("color-grading.");
                keys.iter().any(|w| if w.ends_with('.') { k.starts_with(w) } else { k == *w })
            })
            .map(|(b, _)| format!("{:?}", b.track))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let v0 = grading_variant(&at(0));
    for f in 0..ctx.duration {
        let g = at(f);
        white_balance_check(ctx.source, g.global.temperature, g.global.tint)
            .map_err(|m| format!("{m} [color-grading at frame {f}, with the animated values]"))?;
        let v = grading_variant(&g);
        let which = [v.0 != v0.0, v.1 != v0.1, v.2 != v0.2];
        if let Some(i) = which.iter().position(|x| *x) {
            let (what, rule) = match i {
                0 => ("hue rotation", "hue is 0 at one frame and non-zero at another"),
                1 => ("white balance", "temperature and tint are both 0 at one frame and not at another"),
                _ => ("sectional grading", "every shadows / midtones / highlights value is at its default at one frame and not at another"),
            };
            return Err(format!(
                "{}: [color-grading] {what} switches {} at frame {f} (track {}): {rule}. Bevy compiles a separate tonemapping pipeline for each case, so the switch would compile a new pipeline mid-shot and a frame rendered while it compiles skips tonemapping (a frame-range shard would not) — keep the value away from the default at every frame (e.g. hue 0.001, temperature 0.0001, saturation 0.999), or at the default at every frame",
                ctx.source,
                if [v0.0, v0.1, v0.2][i] { "off" } else { "on" },
                names(i)
            ));
        }
    }
    Ok(())
}

/// Write one animated grading value (hue normalised like the static key).
fn write_grading(g: &mut ColorGrading, prop: ParamProp, x: f32) {
    use ParamProp::*;
    match prop {
        GradingExposure => g.global.exposure = x,
        GradingTemperature => g.global.temperature = x,
        GradingTint => g.global.tint = x,
        GradingHue => g.global.hue = x.rem_euclid(std::f32::consts::TAU),
        GradingPostSaturation => g.global.post_saturation = x,
        GradingSection(sec, field) => *section_field_mut(g, sec, field) = x,
        _ => {}
    }
}

/// Spot cones: `inner_angle <= outer_angle` at every rendered frame,
/// with each side the track's sampled value or the light's static one.
fn check_spot_cones(ctx: &ParamContext<'_>, tracks: &[Track], bindings: &[ParamBinding]) -> Result<(), String> {
    let covers = |b: &ParamBinding, li: usize| -> bool {
        let l = &ctx.lights[li];
        match &b.target {
            ParamTarget::Light { row, instance } => {
                l.name.as_deref() == Some(row.as_str())
                    && match instance {
                        None => true,
                        Some(i) => l.extras.instance.map(|(k, _)| k) == Some(*i),
                    }
            }
            _ => false,
        }
    };
    for (li, l) in ctx.lights.iter().enumerate() {
        if l.kind != LightKind::Spot {
            continue;
        }
        let inner_b = bindings.iter().find(|b| b.prop == ParamProp::LightInnerAngle && covers(b, li));
        let outer_b = bindings.iter().find(|b| b.prop == ParamProp::LightOuterAngle && covers(b, li));
        if inner_b.is_none() && outer_b.is_none() {
            continue;
        }
        let track_of = |b: Option<&ParamBinding>| b.and_then(|b| tracks.iter().find(|t| t.name == b.track));
        let (inner_t, outer_t) = (track_of(inner_b), track_of(outer_b));
        for f in 0..ctx.duration {
            let inner = match inner_t.map(|t| t.sample(f)) {
                Some(TrackValue::Scalar(x)) => x,
                _ => l.inner_angle.unwrap_or(0.0),
            };
            let outer = match outer_t.map(|t| t.sample(f)) {
                Some(TrackValue::Scalar(x)) => x,
                _ => l.outer_angle.unwrap_or(45.0),
            };
            spot_inner_angle_check(ctx.source, inner, outer).map_err(|m| {
                format!(
                    "{m} [spot light {:?} at frame {f}: inner_angle {}, outer_angle {}]",
                    l.name.as_deref().unwrap_or(""),
                    if inner_t.is_some() { "animated" } else { "static" },
                    if outer_t.is_some() { "animated" } else { "static" }
                )
            })?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

/// The resolved `param` tracks of the running scene (inserted by
/// `setup_scene_file` only when the scene has any — every other scene
/// gets no resource and [`apply_param_tracks`] returns at once).
#[derive(Resource, Clone, Debug)]
pub struct ParamTracks(pub Vec<(ParamBinding, Track)>);

impl ParamTracks {
    pub fn from_scene(scene: &ParsedScene) -> Option<Self> {
        if scene.params.is_empty() {
            return None;
        }
        let v = scene
            .params
            .iter()
            .map(|b| {
                let t = scene
                    .timeline
                    .track(&b.track)
                    .expect("param binding names a timeline track")
                    .clone();
                (b.clone(), t)
            })
            .collect();
        Some(ParamTracks(v))
    }
}

fn light_matches(name: &SceneLightName, target: &ParamTarget) -> bool {
    match target {
        ParamTarget::Light { row, instance } => {
            name.row == *row
                && match instance {
                    None => true,
                    Some(i) => name.instance == Some(*i),
                }
        }
        _ => false,
    }
}

fn linear_color(v: Vec3) -> Color {
    Color::LinearRgba(LinearRgba::rgb(v.x, v.y, v.z))
}

type CameraParamQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut Projection,
        Option<&'static mut DepthOfField>,
        Option<&'static mut Bloom>,
        Option<&'static mut Vignette>,
        Option<&'static mut ChromaticAberration>,
        Option<&'static mut DirectorFilmGrain>,
        Option<&'static mut DirectorHalftone>,
        Option<&'static mut DirectorAutoExposure>,
        Option<&'static mut DistanceFog>,
        Option<&'static mut AmbientLight>,
        Option<&'static mut VolumetricFog>,
        Option<&'static mut ScreenSpaceAmbientOcclusion>,
        Option<&'static mut MotionBlur>,
        // WP-B1, nested (a query tuple holds at most 15 items).
        (
            Option<&'static mut ColorGrading>,
            Option<&'static mut LensDistortion>,
            Option<&'static mut ContrastAdaptiveSharpening>,
        ),
    ),
    With<TimelineCamera>,
>;

/// Sample every `param` track at the current `FrameTick` and write the
/// value into its component / material field. Runs right after
/// `apply_timeline`. A pure function of the frame index.
#[allow(clippy::type_complexity)]
pub fn apply_param_tracks(
    tick: Res<crate::headless::FrameTick>,
    params: Option<Res<ParamTracks>>,
    // Present = `scene_camera::apply_scene_cameras` owns every camera
    // knob (it samples the same tracks after this system), so the
    // camera rows are skipped here.
    scene_cameras: Option<Res<crate::scene_camera::SceneCameras>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut set: ParamSet<(
        Query<(
            &TimelineTarget,
            &mut Transform,
            Option<&mut Visibility>,
            Option<&MeshMaterial3d<StandardMaterial>>,
            // WP-D1: a reflector surface keeps its StandardMaterial
            // here (its mesh draws the extended material), and its
            // animatable reflector knobs.
            Option<&crate::reflector::ReflectorBase>,
            Option<&mut crate::reflector::ReflectorKnobs>,
            // WP-I1: a glTF model root's overridden material copies.
            Option<&crate::gltf_spike::GltfOverrideCopies>,
        )>,
        Query<(
            &SceneLightName,
            &mut Transform,
            Option<&mut PointLight>,
            Option<&mut SpotLight>,
            Option<&mut DirectionalLight>,
            Option<&mut bevy::light::RectLight>,
            Option<&mut bevy::light::SunDisk>,
        )>,
        CameraParamQuery,
        // `volumetrics.*` tracks drive the `[volumetrics]` box only, not
        // the WP-I5 `[[volumetrics.volumes]]` boxes.
        Query<&mut FogVolume, Without<crate::scene_file::ExtraFogVolume>>,
        // WP-B3 camera components (a separate query: the main camera
        // tuple is at Bevy's 15-element limit).
        Query<
            (
                Option<&mut bevy::pbr::ContactShadows>,
                Option<&mut bevy::light::Skybox>,
                Option<&mut bevy::light::GeneratedEnvironmentMapLight>,
                // Bevy's `generate_environment_map_light` copies the
                // generated light's intensity and rotation into this
                // component ONCE, when it inserts it; a track must
                // write both so the change reaches the shader.
                Option<&mut bevy::light::EnvironmentMapLight>,
            ),
            With<TimelineCamera>,
        >,
        Query<&mut bevy::light::Atmosphere>,
        // WP-C1 `[[probe]]` entities (never the camera).
        Query<
            (
                &ProbeMarker,
                Option<&mut bevy::light::GeneratedEnvironmentMapLight>,
                Option<&mut bevy::light::EnvironmentMapLight>,
                Option<&mut bevy::light::IrradianceVolume>,
            ),
            Without<TimelineCamera>,
        >,
    )>,
) {
    let Some(params) = params else {
        return;
    };
    let frame = tick.0;
    for (binding, track) in &params.0 {
        if scene_cameras.is_some() && matches!(binding.target, ParamTarget::Camera(_)) {
            continue;
        }
        let value = track.sample(frame);
        let scalar = match value {
            TrackValue::Scalar(x) => x,
            _ => 0.0,
        };
        let vec = match value {
            TrackValue::Vec3(x) => x,
            _ => Vec3::ZERO,
        };
        use ParamProp::*;
        match binding.prop {
            EntityScale | EntityVisible | EntityColor | MatRoughness | MatMetalness | MatIor | MatThickness
            | MatClearcoat | MatClearcoatRoughness | MatAnisotropyStrength | MatAnisotropyRotation
            | MatEmissive | MatEmissiveExposureWeight | MatReflectance | MatSpecularTint => {
                let ParamTarget::Entity(name) = &binding.target else {
                    continue;
                };
                for (target, mut transform, visibility, material, refl_base, _, copies) in set.p0().iter_mut() {
                    if &target.0 != name {
                        continue;
                    }
                    if let Some(copies) = copies {
                        // WP-I1: a model's colour / roughness / metalness
                        // track writes every material copy of the model.
                        for handle in &copies.0 {
                            let Some(mut m) = materials.get_mut(handle) else { continue };
                            match binding.prop {
                                EntityColor => {
                                    let a = m.base_color.alpha();
                                    m.base_color = linear_color(vec).with_alpha(a);
                                }
                                MatRoughness => m.perceptual_roughness = scalar,
                                MatMetalness => m.metallic = scalar,
                                _ => {}
                            }
                        }
                        if !matches!(binding.prop, EntityScale | EntityVisible) {
                            continue;
                        }
                    }
                    let material = material.map(|m| m.0.clone()).or_else(|| refl_base.map(|b| b.0.clone()));
                    match binding.prop {
                        EntityScale => transform.scale = vec,
                        EntityVisible => {
                            if let (Some(mut vis), TrackValue::Bool(b)) = (visibility, value) {
                                *vis = if b { Visibility::Inherited } else { Visibility::Hidden };
                            }
                        }
                        _ => {
                            let Some(handle) = material else { continue };
                            let Some(mut m) = materials.get_mut(&handle) else { continue };
                            match binding.prop {
                                EntityColor => m.base_color = linear_color(vec),
                                MatRoughness => m.perceptual_roughness = scalar,
                                MatMetalness => m.metallic = scalar,
                                MatIor => m.ior = scalar,
                                MatThickness => m.thickness = scalar,
                                MatClearcoat => m.clearcoat = scalar,
                                MatClearcoatRoughness => m.clearcoat_perceptual_roughness = scalar,
                                MatAnisotropyStrength => m.anisotropy_strength = scalar,
                                MatAnisotropyRotation => m.anisotropy_rotation = scalar,
                                MatEmissive => m.emissive = LinearRgba::rgb(vec.x, vec.y, vec.z),
                                MatEmissiveExposureWeight => m.emissive_exposure_weight = scalar,
                                MatReflectance => m.reflectance = scalar,
                                MatSpecularTint => m.specular_tint = linear_color(vec),
                                _ => {}
                            }
                        }
                    }
                }
            }
            ReflStrength | ReflBlur | ReflTint | ReflFresnel | ReflDistortion => {
                let ParamTarget::Entity(name) = &binding.target else {
                    continue;
                };
                for (target, _, _, _, _, knobs, _) in set.p0().iter_mut() {
                    if &target.0 != name {
                        continue;
                    }
                    let Some(mut k) = knobs else { continue };
                    match binding.prop {
                        ReflStrength => k.strength = scalar,
                        ReflBlur => k.blur = scalar,
                        ReflTint => k.tint = [vec.x, vec.y, vec.z],
                        ReflFresnel => k.fresnel = scalar,
                        ReflDistortion => k.distortion = scalar,
                        _ => {}
                    }
                }
            }
            LightIntensity | LightColor | LightPosition | LightDirection | LightRange | LightRadius
            | LightInnerAngle | LightOuterAngle | LightWidth | LightHeight | LightSoftShadowSize
            | LightSunDiskAngle | LightSunDiskIntensity => {
                for (name, mut transform, point, spot, dir, rect, sun_disk) in set.p1().iter_mut() {
                    if !light_matches(name, &binding.target) {
                        continue;
                    }
                    if let Some(mut p) = point {
                        match binding.prop {
                            LightIntensity => p.intensity = scalar,
                            LightColor => p.color = linear_color(vec),
                            LightPosition => transform.translation = vec,
                            LightRange => p.range = scalar,
                            LightRadius => p.radius = scalar,
                            _ => {}
                        }
                    }
                    if let Some(mut s) = spot {
                        match binding.prop {
                            LightIntensity => s.intensity = scalar,
                            LightColor => s.color = linear_color(vec),
                            LightPosition => transform.translation = vec,
                            LightDirection => {
                                transform.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, unit(vec));
                            }
                            LightRange => s.range = scalar,
                            LightRadius => s.radius = scalar,
                            LightInnerAngle => s.inner_angle = scalar.to_radians(),
                            LightOuterAngle => s.outer_angle = scalar.to_radians(),
                            _ => {}
                        }
                    }
                    if let Some(mut d) = dir {
                        match binding.prop {
                            LightIntensity => d.illuminance = scalar,
                            LightColor => d.color = linear_color(vec),
                            LightDirection => {
                                transform.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, unit(vec));
                            }
                            LightSoftShadowSize => d.soft_shadow_size = Some(scalar),
                            _ => {}
                        }
                    }
                    if let Some(mut r) = rect {
                        match binding.prop {
                            LightIntensity => r.intensity = scalar,
                            LightColor => r.color = linear_color(vec),
                            LightPosition => transform.translation = vec,
                            LightDirection => {
                                transform.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, unit(vec));
                            }
                            LightRange => r.range = scalar,
                            LightWidth => r.width = scalar,
                            LightHeight => r.height = scalar,
                            _ => {}
                        }
                    }
                    if let Some(mut sd) = sun_disk {
                        match binding.prop {
                            LightSunDiskAngle => sd.angular_size = scalar.to_radians(),
                            LightSunDiskIntensity => sd.intensity = scalar,
                            _ => {}
                        }
                    }
                }
            }
            ContactThickness | ContactLength | SkyboxBrightness | SkyboxRotation | SkyboxEnvironmentIntensity => {
                for (contact, skybox, generator, env_light) in set.p4().iter_mut() {
                    // Only the skybox's own generated light is written:
                    // a camera without GeneratedEnvironmentMapLight
                    // keeps whatever EnvironmentMapLight it has.
                    let env_light = if generator.is_some() { env_light } else { None };
                    match binding.prop {
                        ContactThickness => if let Some(mut c) = contact { c.thickness = scalar },
                        ContactLength => if let Some(mut c) = contact { c.length = scalar },
                        SkyboxBrightness => if let Some(mut b) = skybox { b.brightness = scalar },
                        SkyboxEnvironmentIntensity => {
                            if let Some(mut e) = generator {
                                e.intensity = scalar;
                            }
                            if let Some(mut g) = env_light {
                                g.intensity = scalar;
                            }
                        }
                        SkyboxRotation => {
                            let q = euler_deg_quat([vec.x, vec.y, vec.z]);
                            if let Some(mut b) = skybox {
                                b.rotation = q;
                            }
                            if let Some(mut e) = generator {
                                e.rotation = q;
                            }
                            if let Some(mut g) = env_light {
                                g.rotation = q;
                            }
                        }
                        _ => {}
                    }
                }
            }
            AtmosphereGroundAlbedo => {
                for mut a in set.p5().iter_mut() {
                    a.ground_albedo = vec;
                }
            }
            ProbeIntensity => {
                let ParamTarget::Probe(pname) = &binding.target else { continue };
                for (marker, generator, env_light, volume) in set.p6().iter_mut() {
                    if marker.name != *pname {
                        continue;
                    }
                    // Bevy copies the generated light's intensity into
                    // the EnvironmentMapLight it inserts only once, so
                    // both are written (as for the skybox).
                    let v = scalar * marker.scale;
                    if let Some(mut g) = generator {
                        g.intensity = v;
                    }
                    if let Some(mut e) = env_light {
                        e.intensity = v;
                    }
                    if let Some(mut vol) = volume {
                        vol.intensity = v;
                    }
                }
            }
            // WP-E: clip tracks are folded into the [[animation]] specs at
            // parse time; morph and bone tracks are written after Bevy's
            // animation pass (`rig::apply_pose_tracks`).
            ClipWeight | ClipSpeed | ClipTime | MorphWeight | BoneRotation | BoneTranslation | BoneScale => {}
            VolDensity | VolColor | VolAbsorption | VolScattering | VolScatteringAsymmetry | VolLightTint
            | VolLightIntensity => {
                for mut fog in set.p3().iter_mut() {
                    match binding.prop {
                        VolDensity => fog.density_factor = scalar,
                        VolColor => fog.fog_color = linear_color(vec),
                        VolAbsorption => fog.absorption = scalar,
                        VolScattering => fog.scattering = scalar,
                        VolScatteringAsymmetry => fog.scattering_asymmetry = scalar,
                        VolLightTint => fog.light_tint = linear_color(vec),
                        VolLightIntensity => fog.light_intensity = scalar,
                        _ => {}
                    }
                }
            }
            _ => {
                for (mut proj, dof, bloom, vignette, ca, grain, halftone, ae, fog, ambient, vfog, ssao, mb, (grading, lens, cas)) in
                    set.p2().iter_mut()
                {
                    match binding.prop {
                        CameraFov => {
                            if let Projection::Perspective(p) = &mut *proj {
                                p.fov = scalar;
                            }
                        }
                        DofFocalDistance => if let Some(mut d) = dof { d.focal_distance = scalar },
                        DofApertureFStops => if let Some(mut d) = dof { d.aperture_f_stops = scalar },
                        DofSensorHeight => if let Some(mut d) = dof { d.sensor_height = scalar },
                        DofMaxCoc => if let Some(mut d) = dof { d.max_circle_of_confusion_diameter = scalar },
                        BloomIntensity => if let Some(mut b) = bloom { b.intensity = scalar },
                        BloomLowFrequencyBoost => if let Some(mut b) = bloom { b.low_frequency_boost = scalar },
                        BloomLowFrequencyBoostCurvature => {
                            if let Some(mut b) = bloom { b.low_frequency_boost_curvature = scalar }
                        }
                        BloomHighPassFrequency => if let Some(mut b) = bloom { b.high_pass_frequency = scalar },
                        BloomThreshold => if let Some(mut b) = bloom { b.prefilter.threshold = scalar },
                        BloomThresholdSoftness => {
                            if let Some(mut b) = bloom { b.prefilter.threshold_softness = scalar }
                        }
                        VignetteStrength => if let Some(mut x) = vignette { x.intensity = scalar },
                        ChromaticAberrationStrength => if let Some(mut x) = ca { x.intensity = scalar },
                        FilmGrainStrength => if let Some(mut x) = grain { x.strength = scalar },
                        HalftoneStrength => if let Some(mut x) = halftone { x.strength = scalar },
                        AutoExposureTarget => if let Some(mut x) = ae { x.target = scalar },
                        AutoExposureSpeed => if let Some(mut x) = ae { x.speed = scalar },
                        FogDensity => {
                            if let Some(mut f) = fog {
                                f.falloff = FogFalloff::Exponential { density: scalar };
                            }
                        }
                        FogDirectionalLightColor => {
                            if let Some(mut f) = fog { f.directional_light_color = linear_color(vec) }
                        }
                        AmbientBrightness => if let Some(mut a) = ambient { a.brightness = scalar },
                        VolAmbientColor => if let Some(mut v) = vfog { v.ambient_color = linear_color(vec) },
                        VolAmbientIntensity => if let Some(mut v) = vfog { v.ambient_intensity = scalar },
                        AoRadius => if let Some(mut a) = ssao { a.radius = scalar },
                        AoThickness => if let Some(mut a) = ssao { a.constant_object_thickness = scalar },
                        MotionBlurShutterAngle => if let Some(mut m) = mb { m.shutter_angle = scalar },
                        LensDistortionIntensity => if let Some(mut l) = lens { l.intensity = scalar },
                        LensDistortionScale => if let Some(mut l) = lens { l.scale = scalar },
                        LensDistortionEdgeCurvature => if let Some(mut l) = lens { l.edge_curvature = scalar },
                        SharpeningStrength => if let Some(mut c) = cas { c.sharpening_strength = scalar },
                        GradingExposure | GradingTemperature | GradingTint | GradingHue | GradingPostSaturation
                        | GradingSection(..) => {
                            if let Some(mut g) = grading {
                                write_grading(&mut g, binding.prop, scalar);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

/// `d / |d|`, the same arithmetic `light_direction_check` uses for the
/// static direction (so a key equal to the static direction rotates the
/// light exactly as the spawn did).
fn unit(d: Vec3) -> Vec3 {
    let len = (d.x * d.x + d.y * d.y + d.z * d.z).sqrt();
    Vec3::new(d.x / len, d.y / len, d.z / len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::NAMED_EASINGS;

    /// A pbr scene with a named point light, a named spot, a cube, a
    /// sphere, bloom + vignette + dof on, 24 frames. `EXTRA` is
    /// appended (more tables / tracks).
    const BASE: &str = r#"name = "param-test"
style = "STYLE"
duration_frames = 24
width = 64
height = 36

[[light]]
name = "key"
kind = "point"
position = [2.0, 4.0, 2.0]
intensity = 800.0

[[light]]
name = "spot"
kind = "spot"
position = [0.0, 4.0, 0.0]
direction = [0.0, -1.0, 0.0]
intensity = 800.0
inner_angle = 10.0
outer_angle = 30.0

[[entity]]
name = "cube"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [0.0, 0.5, 0.0]
color = [124, 144, 255]

[[entity]]
name = "a.b"
shape = "sphere"
size = [0.3]
position = [1.0, 0.3, 0.0]
color = [200, 200, 200]

[post]
bloom = true
bloom_intensity = 0.1
vignette_strength = 0.2

[dof]
enabled = true
focal_distance = 3.0
"#;

    fn scene(style: &str, extra: &str) -> Result<ParsedScene, String> {
        let mut base = BASE.replace("STYLE", style);
        if style == "wire" {
            // The wire tests below target the point light only; drop
            // the spot row so they stay about the property, not the kind.
            let a = base.find("[[light]]\nname = \"spot\"").unwrap();
            let b = base[a..].find("[[entity]]").unwrap() + a;
            base.replace_range(a..b, "");
        }
        parse_scene_text(&format!("{base}\n{extra}"), "t")
    }

    /// One param track, keys at frames 0 and 23 (values as TOML text).
    fn track(name: &str, target: &str, v0: &str, v1: &str, easing: &str) -> String {
        format!(
            "[[track]]\nname = \"{name}\"\nkind = \"param\"\ntarget = \"{target}\"\n[[track.keyframes]]\nframe = 0\nvalue = {v0}\neasing = {easing}\n[[track.keyframes]]\nframe = 23\nvalue = {v1}\n"
        )
    }

    fn err(style: &str, extra: &str) -> String {
        scene(style, extra).expect_err("expected an error")
    }

    #[test]
    fn valid_easings_matches_named_easings() {
        let names: Vec<&str> = NAMED_EASINGS.iter().map(|(n, _)| *n).collect();
        assert_eq!(crate::scene_file::schema_enum(VALID_EASINGS), names);
    }

    #[test]
    fn every_table_address_parses_and_binds() {
        let s = scene(
            "pbr",
            &[
                track("s", "entity.cube.scale", "1.0", "[1.0, 2.0, 1.0]", "\"back_out\""),
                track("v", "entity.cube.visible", "true", "false", "\"step\""),
                track("c", "entity.cube.color", "[0, 0, 0]", "[255, 255, 255]", "\"linear\""),
                track("r", "entity.a.b.material.roughness", "0.2", "0.8", "\"sine_in_out\""),
                track("i", "light.key.intensity", "800.0", "50.0", "{ cubic_bezier = [0.4, 0.0, 0.2, 1.0] }"),
                track("p", "light.key.position", "[2, 4, 2]", "[-2, 4, 2]", "\"linear\""),
                track("o", "light.spot.outer_angle", "30.0", "40.0", "\"linear\""),
                track("f", "camera.fov", "0.7", "0.5", "{ steps = 3, jump = \"both\" }"),
                track("d", "dof.focal_distance", "3.0", "6.0", "\"exponential_in_out\""),
                track("b", "post.bloom_intensity", "0.1", "0.3", "{ elastic = 4.0 }"),
            ]
            .concat(),
        )
        .expect("all addresses valid");
        let got: Vec<(&str, ParamTarget)> =
            s.params.iter().map(|b| (b.address.as_str(), b.target.clone())).collect();
        assert_eq!(got.len(), 10);
        assert_eq!(got[3], ("entity.a.b.material.roughness", ParamTarget::Entity("a.b".into())));
        assert_eq!(got[4].1, ParamTarget::Light { row: "key".into(), instance: None });
        assert_eq!(got[7].1, ParamTarget::Camera(String::new()));
        // Uniform scale was expanded; colour keys converted to linear.
        let t = |n: &str| s.timeline.tracks.iter().find(|t| t.name == n).unwrap();
        assert_eq!(t("s").keyframes[0].value, TrackValue::Vec3(Vec3::ONE));
        assert_eq!(t("c").keyframes[1].value, TrackValue::Vec3(Vec3::ONE));
        assert_eq!(t("v").sample(22), TrackValue::Bool(true));
        assert_eq!(t("v").sample(23), TrackValue::Bool(false));
    }

    #[test]
    fn address_parsing() {
        let names = ["cube", "a.b", "a"];
        let p = |a: &str| parse_address(a, &names, "t", "x");
        assert_eq!(
            p("entity.a.b.scale").unwrap(),
            Addr::Entity { name: "a.b".into(), object: ParamObject::Entity, key: "scale".into() }
        );
        assert_eq!(
            p("entity.cube.material.ior").unwrap(),
            Addr::Entity { name: "cube".into(), object: ParamObject::EntityMaterial, key: "ior".into() }
        );
        assert_eq!(
            p("light.lamps#3.color").unwrap(),
            Addr::Light { row: "lamps".into(), instance: Some(3), key: "color".into() }
        );
        assert_eq!(p("camera.fov").unwrap(), Addr::Camera { name: None, key: "fov".into() });
        assert_eq!(
            p("camera.wide.roll").unwrap(),
            Addr::Camera { name: Some("wide".into()), key: "roll".into() }
        );
        assert_eq!(
            p("motion-blur.shutter_angle").unwrap(),
            Addr::Table { table: "motion-blur".into(), key: "shutter_angle".into() }
        );
        assert!(p("fov").unwrap_err().contains("no '.' in the address"));
        assert!(p("entity.nope.scale").unwrap_err().contains("no entity named \"nope\""));
        assert!(p("light.lamps#x.color").unwrap_err().contains("must be an instance index"));
        // `a.material.x` would be entity "a"'s material AND entity
        // "a.material" if both existed.
        let names2 = ["a", "a.material"];
        assert!(parse_address("entity.a.material.roughness", &names2, "t", "x")
            .unwrap_err()
            .contains("ambiguous"));
    }

    #[test]
    fn unknown_and_frozen_keys_list_the_valid_ones() {
        let e = err("pbr", &track("x", "entity.cube.wobble", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("`wobble` is not a property of entity.<name>; animatable: entity.<name>.scale"), "{e}");
        let e = err("pbr", &track("x", "entity.cube.size", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("`size` is not animatable: the mesh is built once at spawn"), "{e}");
        assert!(e.contains("animatable here: entity.<name>.scale"), "{e}");
        let e = err("pbr", &track("x", "sky.turbidity", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("[sky] is not animatable") && e.contains("animatable tables: dof, post"), "{e}");
        let e = err("pbr", &track("x", "nosuch.key", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("unknown object \"nosuch\""), "{e}");
        let e = err("pbr", &track("x", "post.tonemapping", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("`tonemapping` is not animatable"), "{e}");
    }

    #[test]
    fn duplicate_address_errors() {
        let e = err(
            "pbr",
            &[
                track("one", "light.key.intensity", "1.0", "2.0", "\"linear\""),
                track("two", "light.key.intensity", "1.0", "2.0", "\"linear\""),
            ]
            .concat(),
        );
        assert!(e.contains("already driven by param track \"one\""), "{e}");
    }

    #[test]
    fn legacy_track_conflicts_error() {
        let legacy = "[[track]]\nname = \"kl\"\nkind = \"scalar\"\ntarget = \"key_light\"\n[[track.keyframes]]\nframe = 0\nvalue = 1.0\n[[track.keyframes]]\nframe = 23\nvalue = 2.0\n";
        let e = err("pbr", &format!("{legacy}{}", track("x", "light.key.intensity", "1.0", "2.0", "\"linear\"")));
        assert!(e.contains("already driven by scalar track \"kl\""), "{e}");
        let fov = legacy.replace("key_light", "camera").replace("\"kl\"", "\"lens\"").replace("value = 1.0", "value = 0.7").replace("value = 2.0", "value = 0.5");
        let e = err("pbr", &format!("{fov}{}", track("x", "camera.fov", "0.7", "0.6", "\"linear\"")));
        assert!(e.contains("camera fov is already driven by scalar track \"lens\""), "{e}");
    }

    #[test]
    fn table_switch_off_errors() {
        let e = err("pbr", &track("x", "post.chromatic_aberration_strength", "0.1", "0.2", "\"linear\""));
        assert!(e.contains("chromatic aberration is off"), "{e}");
        let e = err("pbr", &track("x", "ao.radius", "0.5", "1.0", "\"linear\""));
        assert!(e.contains("ambient occlusion is off"), "{e}");
        let e = err("pbr", &track("x", "environment.fog_density", "0.1", "0.2", "\"linear\""));
        assert!(e.contains("there is no [environment] table"), "{e}");
    }

    #[test]
    fn physics_and_particle_entities_error() {
        let body = "[[entity]]\nname = \"crate\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [0, 3, 0]\ncolor = [200, 100, 50]\n[entity.collider]\nshape = \"cuboid\"\nsize = [1, 1, 1]\n[entity.rigid-body]\nkind = \"dynamic\"\n\n[physics]\ngravity = [0.0, -9.81, 0.0]\n";
        let e = err("pbr", &format!("{body}{}", track("x", "entity.crate.scale", "1.0", "2.0", "\"linear\"")));
        assert!(e.contains("\"crate\" is a physics body"), "{e}");
        let rain = "[[entity]]\nname = \"rain\"\nkind = \"particles\"\nposition = [0, 0, 0]\nseed = 7\narea = [10.0, 10.0]\n\n[entity.particles]\neffect = \"rain\"\nparticles = 4\nheight = 6.0\n";
        let e = err("pbr", &format!("{rain}{}", track("x", "entity.rain#p0.scale", "1.0", "2.0", "\"linear\"")));
        assert!(e.contains("is a particle"), "{e}");
    }

    #[test]
    fn wrong_style_errors() {
        let e = err("toon", &track("x", "entity.cube.color", "[0, 0, 0]", "[9, 9, 9]", "\"linear\""));
        assert!(e.contains("`color` is animatable in style \"pbr\" only"), "{e}");
        let e = err("wire", &track("x", "light.key.position", "[0, 4, 0]", "[1, 4, 0]", "\"linear\""));
        assert!(e.contains("not animatable in style \"wire\""), "{e}");
        // Intensity is style-independent.
        scene("toon", &track("x", "light.key.intensity", "1.0", "2.0", "\"linear\"")).expect("toon intensity");
        scene("wire", &track("x", "light.key.intensity", "1.0", "2.0", "\"linear\"")).expect("wire intensity");
    }

    #[test]
    fn toon_flat_animate_lights_through_the_light_loop() {
        // WP9: an animated light property is legal in toon / flat and
        // switches the general light loop on; intensity alone does not.
        for style in ["toon", "flat"] {
            let p = scene(style, &track("x", "light.key.position", "[0, 4, 0]", "[1, 4, 0]", "\"linear\"")).expect(style);
            assert!(p.style_params.light_loop, "{style}");
            let p = scene(style, &track("x", "light.spot.direction", "[0, -1, 0]", "[0.2, -1, 0]", "\"linear\"")).expect(style);
            assert!(p.style_params.light_loop, "{style}");
        }
        // BASE has a spot light, so toon already runs the loop; an
        // explicit `lights = "key"` contradicts the animated position.
        let e = err("toon", &format!("[style-params]\nlights = \"key\"\n{}", track("x", "light.key.position", "[0, 4, 0]", "[1, 4, 0]", "\"linear\"")));
        assert!(e.contains("lights = \"key\""), "{e}");
    }

    #[test]
    fn value_type_and_range_errors() {
        let e = err("pbr", &track("x", "dof.focal_distance", "[1, 2, 3]", "2.0", "\"linear\""));
        assert!(e.contains("value is an array, but dof.focal_distance needs number"), "{e}");
        let e = err("pbr", &track("x", "entity.cube.color", "[0, 0, 300]", "[0, 0, 0]", "\"linear\""));
        assert!(e.contains("each channel in 0..=255"), "{e}");
        // The keys are in range; back_out overshoots past 1.0.
        let e = err("pbr", &track("x", "entity.cube.material.roughness", "0.2", "1.0", "\"back_out\""));
        assert!(e.contains("an interpolated value"), "{e}");
        let e = err("pbr", &track("x", "entity.cube.visible", "true", "false", "\"cubic_in\""));
        assert!(e.contains("bools are step-only"), "{e}");
        let e = err("pbr", &track("x", "light.key.inner_angle", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("is a point light, and `inner_angle` does not apply"), "{e}");
    }

    #[test]
    fn bloom_threshold_may_not_cross_zero() {
        let e = err("pbr", &track("x", "post.bloom_threshold", "0.0", "1.0", "\"linear\""));
        assert!(e.contains("bloom_threshold is 0 at frame 0 but > 0 at frame 1"), "{e}");
        scene("pbr", &track("x", "post.bloom_threshold", "0.5", "1.0", "\"linear\"")).expect("same side");
    }

    #[test]
    fn spot_cone_checked_every_frame() {
        let e = err("pbr", &track("x", "light.spot.outer_angle", "30.0", "5.0", "\"linear\""));
        assert!(e.contains("[spot light \"spot\" at frame"), "{e}");
        assert!(e.contains("inner_angle static, outer_angle animated"), "{e}");
    }

    #[test]
    fn light_name_rules() {
        let dup = BASE.replace("STYLE", "pbr").replace("name = \"spot\"", "name = \"key\"");
        let e = parse_scene_text(&dup, "t").unwrap_err();
        assert!(e.contains("duplicate light name \"key\""), "{e}");
        let hash = BASE.replace("STYLE", "pbr").replace("name = \"spot\"", "name = \"s#1\"");
        let e = parse_scene_text(&hash, "t").unwrap_err();
        assert!(e.contains("contains '#'"), "{e}");
        let e = err("pbr", &track("x", "light.nope.intensity", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("no light named \"nope\"; named lights: key, spot"), "{e}");
        let e = err("pbr", &track("x", "light.key#0.intensity", "1.0", "2.0", "\"linear\""));
        assert!(e.contains("is a single light (no `count`)"), "{e}");
    }

    #[test]
    fn catmull_rom_param_track_passes_through_keys() {
        let t = "[[track]]\nname = \"path\"\nkind = \"param\"\ntarget = \"light.key.position\"\ninterpolation = \"catmull_rom\"\n[[track.keyframes]]\nframe = 0\nvalue = [0, 4, 0]\n[[track.keyframes]]\nframe = 8\nvalue = [4, 4, 0]\n[[track.keyframes]]\nframe = 16\nvalue = [4, 4, 4]\n[[track.keyframes]]\nframe = 23\nvalue = [0, 4, 4]\n";
        let s = scene("pbr", t).expect("catmull_rom param track");
        let tr = s.timeline.tracks.iter().find(|t| t.name == "path").unwrap();
        for k in &tr.keyframes {
            assert_eq!(tr.sample(k.frame), k.value);
        }
        // Between keys it is NOT the straight line.
        let lin = Track::new("l", TrackKind::Param, "", tr.keyframes.clone());
        assert_ne!(tr.sample(4), lin.sample(4));
        // A scalar address refuses catmull_rom.
        let scalar = "[[track]]\nname = \"x\"\nkind = \"param\"\ntarget = \"dof.focal_distance\"\ninterpolation = \"catmull_rom\"\n[[track.keyframes]]\nframe = 0\nvalue = 1.0\n[[track.keyframes]]\nframe = 23\nvalue = 2.0\n";
        let e = err("pbr", scalar);
        assert!(e.contains("needs [x, y, z] keyframe values"), "{e}");
    }

    #[test]
    fn behaviour_cannot_override_param_track() {
        let s = format!(
            "{}[[behaviour]]\nname = \"b\"\ncondition = {{ type = \"timer\", at = 5 }}\naction = [{{ type = \"set_track_value\", track = \"x\", value = 1.0 }}]\n",
            track("x", "light.key.intensity", "1.0", "2.0", "\"linear\"")
        );
        let e = err("pbr", &s);
        assert!(e.contains("set_track_value names track \"x\", a `param` track"), "{e}");
    }
}
