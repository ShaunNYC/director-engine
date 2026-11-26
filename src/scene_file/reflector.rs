//! WP-D1 planar reflection: the `[entity.reflector]` table on a flat
//! shape entity (`shape = "plane"` or `"disc"`). The runtime (mirrored
//! camera, material extension, ordering) is `crate::reflector`.
//!
//! The table lives on the entity rather than in a top-level
//! `[[reflector]]` list because everything that defines the reflecting
//! plane already belongs to the entity: its shape (the plane), its
//! transform, hierarchy and tracks (where the plane is each frame), and
//! its `[entity.material]` (the surface's own shading, normal map
//! included). One entity has at most one reflector, so there is nothing
//! to cross-reference, and the knobs animate as
//! `entity.<name>.reflector.<key>` next to `entity.<name>.material.<key>`.
//!
//! Absent table = nothing spawned or registered. Unknown keys,
//! out-of-range values and contradictory combinations are hard errors
//! naming the rule.

use super::*;
use crate::reflector::{ReflectorKnobs, ReflectorSpec, MAX_REFLECTORS};

/// The `[entity.reflector]` table. Unknown keys are a hard error.
#[derive(Deserialize, Clone, Debug, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ReflectorDto {
    /// Weight of the mirrored image over the surface's own shading,
    /// [0, 1]. 1 = a mirror, 0 = the plain surface. Default 1.
    #[serde(default)]
    pub(super) strength: Option<FlexF32>,
    /// Blur radius of the mirrored image as a fraction of the frame
    /// height, [0, 0.1] (a fixed 48-tap Gaussian disk; the look of a
    /// rough surface). Default 0 (sharp).
    #[serde(default)]
    pub(super) blur: Option<FlexF32>,
    /// sRGB 0..=255 colour multiplied into the mirrored image. Default
    /// [255, 255, 255].
    #[serde(default)]
    pub(super) tint: Option<[u8; 3]>,
    /// Size of the reflection texture as a fraction of the frame's width
    /// and height, [0.125, 1]. Default 0.5. Not animatable.
    #[serde(default)]
    pub(super) resolution_scale: Option<FlexF32>,
    /// Fresnel term, [0, 1]: the mirrored image's weight is
    /// `strength * (F0 + (1 - F0)(1 - cos theta)^5)` with `F0 = 1 -
    /// fresnel`. 0 = the same weight at every angle (default); 1 = no
    /// reflection head-on, full `strength` at grazing angles.
    #[serde(default)]
    pub(super) fresnel: Option<FlexF32>,
    /// Screen-space offset of the reflection lookup by the normal map's
    /// tilt (the tangent-plane part of the shading normal, in view
    /// space), in fractions of the frame, [0, 1]. Needs a normal map on
    /// the entity's [entity.material]. Default 0.
    #[serde(default)]
    pub(super) distortion: Option<FlexF32>,
    /// Names of plain shape entities hidden from this scene's
    /// reflections (they still render in the main view and cast
    /// shadows). Default none. Not animatable.
    #[serde(default)]
    pub(super) exclude: Option<Vec<String>>,
    /// WP-I4: elongation of the blur kernel along the on-screen
    /// direction of the reflector's normal, [1, 16]: the kernel is
    /// `blur` across and `blur * blur_stretch` along it (on a floor seen
    /// by an upright camera: vertical), so point highlights smear into
    /// streaks. Default 1 (round). Needs `blur > 0` or
    /// `blur_from_roughness`. Not animatable.
    #[serde(default)]
    pub(super) blur_stretch: Option<FlexF32>,
    /// WP-I4: scale the blur radius per pixel by the surface's
    /// perceptual roughness (its `roughness` and roughness map / pattern
    /// included): radius = blur x roughness. Default false. Needs
    /// `blur > 0`. Not animatable.
    #[serde(default)]
    pub(super) blur_from_roughness: Option<bool>,
    /// WP-I4: the mirrored camera renders the scene's `[volumetrics]`
    /// fog too (Bevy's `VolumetricFog` copied onto it). Its fog march
    /// starts at the oblique near plane, i.e. at the reflector, so only
    /// the plane-to-object part of the path is fogged; the main view
    /// fogs the eye-to-plane part over the surface. Default false.
    /// Needs a `[volumetrics]` table; `[volumetrics] enabled = false`
    /// switches it off (as it does the lights' markers). Costs one more
    /// fog pass.
    #[serde(default)]
    pub(super) volumetrics: Option<bool>,
}

/// `[entity.reflector] blur_stretch`: finite in [1, 16].
pub(super) fn reflector_stretch_check(source: &str, entity: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && (1.0..=16.0).contains(&v) {
        return Ok(v);
    }
    Err(format!(
        "{source}: entity {entity:?}: [entity.reflector] blur_stretch must be in [1, 16] (ratio of the kernel's length along the normal's screen direction to its width; 1 = round), got {v}"
    ))
}

/// `[entity.reflector] strength` / `fresnel`: finite in [0, 1].
pub(super) fn reflector_unit_check(source: &str, entity: &str, key: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        return Ok(v);
    }
    Err(format!("{source}: entity {entity:?}: [entity.reflector] {key} must be in [0, 1], got {v}"))
}

/// `[entity.reflector] blur`: finite in [0, 0.1] (fraction of the frame
/// height).
pub(super) fn reflector_blur_check(source: &str, entity: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && (0.0..=0.1).contains(&v) {
        return Ok(v);
    }
    Err(format!(
        "{source}: entity {entity:?}: [entity.reflector] blur must be in [0, 0.1] (blur radius as a fraction of the frame height), got {v}"
    ))
}

/// `[entity.reflector] distortion`: finite in [0, 1].
pub(super) fn reflector_distortion_check(source: &str, entity: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        return Ok(v);
    }
    Err(format!(
        "{source}: entity {entity:?}: [entity.reflector] distortion must be in [0, 1] (lookup offset in fractions of the frame per unit of normal-map tilt), got {v}"
    ))
}

/// Everything `resolve_reflectors` checks against.
pub(super) struct ReflectorCtx<'a> {
    pub source: &'a str,
    pub style: &'a str,
    pub entity_dtos: &'a [EntityDto],
    pub entities: &'a [SceneEntity],
    /// Expanded names of plain shape entities (not kit parts).
    pub plain_shape_names: &'a [String],
    pub cameras: &'a [crate::scene_camera::CameraSpec],
    pub sim_emitters: &'a [crate::particle_sim::SimEmitter],
    /// `[reflections] ssr = true`.
    pub ssr: bool,
    /// WP-I4: the scene has an enabled `[volumetrics]` table.
    pub volumetrics: bool,
    /// WP-G: the scene writes `[volumetrics] enabled = false`, the off
    /// switch for the whole effect: it switches reflector `volumetrics`
    /// off as it does the lights' `volumetric` markers.
    pub volumetrics_switched_off: bool,
    /// WP-I4: entities whose `reflector.blur` a param track drives (the
    /// static blur may then be 0 at rest).
    pub blur_tracks: Vec<String>,
}

/// Resolve every `[entity.reflector]` table (in entity order).
pub(super) fn resolve_reflectors(c: &ReflectorCtx<'_>) -> Result<Vec<ReflectorSpec>, String> {
    let source = c.source;
    let mut out: Vec<ReflectorSpec> = Vec::new();
    for e in c.entity_dtos {
        let Some(d) = &e.reflector else { continue };
        let name = e.name.as_str();
        let err = |rule: String| format!("{source}: entity {name:?}: [entity.reflector] {rule}");
        if c.style != "pbr" {
            return Err(err(format!(
                "only applies to style \"pbr\": the surface keeps its own StandardMaterial shading and adds the mirrored image on top, and the {} pack shades with its own material, which has no StandardMaterial to extend{}",
                c.style,
                if c.style == "toon" {
                    " (and its inverted-hull outline shells would turn inside out under the mirrored camera's flipped culling)"
                } else {
                    ""
                }
            )));
        }
        if c.ssr {
            return Err(err(
                "does not combine with [reflections] ssr = true: SSR makes Bevy render every StandardMaterial deferred, a deferred mirrored camera needs Bevy's deferred prepass, and Bevy 0.20.1's prepass pipeline key ignores Camera::invert_culling (only the forward mesh pipeline honours it), so the mirrored view would draw back faces; use one reflection method per scene"
                    .to_string(),
            ));
        }
        let local_normal = match e.shape.as_deref() {
            Some("plane") => [0.0, 1.0, 0.0],
            Some("disc") => [0.0, 0.0, 1.0],
            Some(other) => {
                return Err(err(format!(
                    "needs a flat surface: shape \"plane\" or \"disc\" (the reflecting plane is the shape's own plane), got shape {other:?}"
                )));
            }
            None => {
                return Err(err(
                    "is only valid on a plain shape entity (shape \"plane\" or \"disc\"); kits, glTF models, heightmaps and particle emitters have no single flat surface"
                        .to_string(),
                ));
            }
        };
        if e.count != 1 {
            return Err(err(format!(
                "needs count = 1 (each reflector renders the scene once more from its own mirrored camera; declare one entity per reflector), got count = {}",
                e.count
            )));
        }
        let ent = c
            .entities
            .iter()
            .find(|x| x.name == name)
            .expect("a count = 1 shape entity keeps its name");
        let m = &ent.material;
        if m.transmission > 0.0 {
            return Err(err(
                "does not combine with [entity.material] transmission > 0: a transmissive surface renders in Bevy's transmissive pass and refracts what is behind it, which the mirrored image would cover; use one or the other"
                    .to_string(),
            ));
        }
        if m.displacement.is_some() {
            return Err(err(
                "does not combine with [entity.material.displacement]: a displaced surface is no longer one plane, so one mirrored camera cannot reflect it; use a normal map with `distortion` for a rippled look"
                    .to_string(),
            ));
        }
        let knobs = ReflectorKnobs {
            strength: match d.strength {
                None => 1.0,
                Some(v) => reflector_unit_check(source, name, "strength", v.0)?,
            },
            blur: match d.blur {
                None => 0.0,
                Some(v) => reflector_blur_check(source, name, v.0)?,
            },
            tint: match d.tint {
                None => [1.0; 3],
                Some(t) => {
                    let l = Color::srgb_u8(t[0], t[1], t[2]).to_linear();
                    [l.red, l.green, l.blue]
                }
            },
            fresnel: match d.fresnel {
                None => 0.0,
                Some(v) => reflector_unit_check(source, name, "fresnel", v.0)?,
            },
            distortion: match d.distortion {
                None => 0.0,
                Some(v) => reflector_distortion_check(source, name, v.0)?,
            },
            blur_stretch: match d.blur_stretch {
                None => 1.0,
                Some(v) => reflector_stretch_check(source, name, v.0)?,
            },
        };
        let blur_from_roughness = d.blur_from_roughness.unwrap_or(false);
        let animated_blur = |key: &str| c.blur_tracks.iter().any(|t| t == name) && key == "blur";
        if (d.blur_stretch.is_some() || d.blur_from_roughness.is_some()) && knobs.blur == 0.0 && !animated_blur("blur") {
            return Err(err(format!(
                "{} shapes the blur kernel, and blur is 0 (sharp reflection, no kernel); set blur > 0 or remove {}",
                if d.blur_stretch.is_some() { "blur_stretch" } else { "blur_from_roughness" },
                if d.blur_stretch.is_some() { "blur_stretch" } else { "blur_from_roughness" }
            )));
        }
        let volumetrics = d.volumetrics.unwrap_or(false) && !c.volumetrics_switched_off;
        if d.volumetrics.is_some() && !c.volumetrics && !c.volumetrics_switched_off {
            return Err(err(
                "volumetrics puts the scene's volumetric fog into the reflection, and the scene has no enabled [volumetrics] table; add one or remove volumetrics"
                    .to_string(),
            ));
        }
        if knobs.distortion > 0.0 && !m.needs_normal_map() {
            return Err(err(
                "distortion > 0 needs a normal map on the entity ([entity.material] normal_strength > 0 or a normal / height map): the offset is the normal map's tilt, so without one it would be silently ignored"
                    .to_string(),
            ));
        }
        let resolution_scale = match d.resolution_scale {
            None => 0.5,
            Some(v) => {
                let v = v.0;
                if !(v.is_finite() && (0.125..=1.0).contains(&v)) {
                    return Err(err(format!(
                        "resolution_scale must be in [0.125, 1] (fraction of the frame's width and height), got {v}"
                    )));
                }
                v
            }
        };
        let mut exclude: Vec<String> = Vec::new();
        for x in d.exclude.iter().flatten() {
            if x == name {
                return Err(err(format!(
                    "exclude names the reflector itself ({x:?}); a reflector never appears in its own (or any) reflection"
                )));
            }
            if exclude.contains(x) {
                return Err(err(format!("exclude names {x:?} twice")));
            }
            if c.entity_dtos.iter().any(|o| &o.name == x && o.reflector.is_some()) {
                return Err(err(format!(
                    "exclude names {x:?}, which is itself a reflector; reflectors never appear in any reflection"
                )));
            }
            if !c.plain_shape_names.iter().any(|n| n == x) {
                let known = c.entity_dtos.iter().any(|o| &o.name == x)
                    || c.sim_emitters.iter().any(|s| &s.name == x);
                return Err(err(if known {
                    format!(
                        "exclude names {x:?}, which is not a plain shape entity; only shape entities (one mesh each, an expanded instance such as \"post#2\" included) can be hidden from reflections"
                    )
                } else {
                    format!("exclude names {x:?}, but there is no shape entity with that name")
                }));
            }
            exclude.push(x.clone());
        }
        out.push(ReflectorSpec {
            entity: name.to_string(),
            local_normal,
            knobs,
            resolution_scale,
            exclude,
            material_animated: false,
            blur_from_roughness,
            volumetrics,
        });
    }
    if out.len() > MAX_REFLECTORS {
        return Err(format!(
            "{source}: {} entities have an [entity.reflector] table; at most {MAX_REFLECTORS} per scene (each one renders the whole scene again from its own mirrored camera)",
            out.len()
        ));
    }
    if !out.is_empty() {
        if let Some(cam) = c.cameras.iter().find(|cam| cam.orthographic) {
            return Err(format!(
                "{source}: [entity.reflector] needs perspective cameras, but {} is orthographic: the mirrored camera clips the far side of the plane with an oblique near plane, which Bevy builds only for PerspectiveProjection",
                match &cam.name {
                    Some(n) => format!("[[camera]] {n:?}"),
                    None => "the [[camera]]".to_string(),
                }
            ));
        }
    }
    Ok(out)
}
