//! WP-B4 (transparency): the scene-level `[transparency]` table, which
//! exposes the camera-side transparency settings Bevy 0.20.1 ships and
//! the engine did not use before.
//!
//! * `order_independent = true`: Bevy's order-independent transparency
//!   (`bevy_core_pipeline` `oit/mod.rs`,
//!   `OrderIndependentTransparencySettings` on the camera). Every
//!   fragment of a material whose alpha mode is blend, premultiplied
//!   or add is appended to a per-pixel linked list instead of being
//!   blended, and a fullscreen resolve pass sorts each pixel's list by
//!   depth and blends it back to front. Knobs: `oit_layers`
//!   (`sorted_fragment_max_count`), `oit_fragments_per_pixel`
//!   (`fragments_per_pixel_average`) and `oit_alpha_threshold`
//!   (`alpha_threshold`).
//! * `transmission_steps` / `transmission_quality`: Bevy's
//!   `ScreenSpaceTransmission` (`bevy_pbr` `transmission/mod.rs`), the
//!   component the engine already inserts whenever a material uses
//!   specular transmission; the table overrides its two fields.
//!
//! The table is optional and absent by default: without it nothing is
//! inserted and every scene renders exactly as before. The OIT plugin
//! itself is part of Bevy's `CorePipelinePlugin` and already registered
//! in every App, so enabling OIT adds a camera component only. Unknown
//! keys, out-of-range values, knobs without their switch and
//! combinations Bevy cannot render correctly are hard errors naming the
//! rule (see [`check_transparency`]).

use super::*;

/// Valid `transmission_quality` values.
pub(crate) const VALID_TRANSMISSION_QUALITY: &str = "low, medium, high, ultra";

/// The `[transparency]` table. Unknown keys are a hard error.
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct TransparencyDto {
    /// `true` = Bevy's order-independent transparency on the camera
    /// (`OrderIndependentTransparencySettings`). pbr only; turns MSAA
    /// off (Bevy panics on OIT with MSAA). Default false.
    #[serde(default)]
    pub(super) order_independent: Option<bool>,
    /// `sorted_fragment_max_count`, 1..=32 (Bevy default 8): fragments
    /// per pixel sorted exactly; more are merged approximately.
    #[serde(default)]
    pub(super) oit_layers: Option<u32>,
    /// `fragments_per_pixel_average`, (0, 16] (Bevy default 4): size of
    /// the fragment buffer, in fragments per pixel of the frame. A frame
    /// with more transparent fragments than this drops the excess.
    #[serde(default)]
    pub(super) oit_fragments_per_pixel: Option<FlexF32>,
    /// `alpha_threshold`, [0, 1] (Bevy default 0): a fragment whose
    /// premultiplied red, green, blue and alpha are all below it is not
    /// stored.
    #[serde(default)]
    pub(super) oit_alpha_threshold: Option<FlexF32>,
    /// `ScreenSpaceTransmission::steps`, 0..=16 (Bevy default 1): how
    /// many times the transmissive phase copies the frame, so stacked
    /// transmissive objects refract each other. 0 = refraction of the
    /// environment map only. Needs a transmissive material.
    #[serde(default)]
    pub(super) transmission_steps: Option<u32>,
    /// `ScreenSpaceTransmission::quality`: "low" (4 taps), "medium"
    /// (8, Bevy default), "high" (16) or "ultra" (32) blur taps for
    /// rough transmissive materials. Needs a transmissive material.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_TRANSMISSION_QUALITY))))]
    pub(super) transmission_quality: Option<String>,
}

/// Resolved OIT knobs (Bevy's three fields).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OitKnobs {
    pub layers: u32,
    pub fragments_per_pixel: f32,
    pub alpha_threshold: f32,
}

/// Bevy `ScreenSpaceTransmissionQuality`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransmissionQuality {
    Low,
    Medium,
    High,
    Ultra,
}

impl TransmissionQuality {
    pub fn name(self) -> &'static str {
        match self {
            TransmissionQuality::Low => "low",
            TransmissionQuality::Medium => "medium",
            TransmissionQuality::High => "high",
            TransmissionQuality::Ultra => "ultra",
        }
    }
}

/// Resolved `[transparency]` table. `Default` = absent: nothing
/// inserted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransparencySettings {
    pub oit: Option<OitKnobs>,
    pub transmission_steps: Option<u32>,
    pub transmission_quality: Option<TransmissionQuality>,
}

impl TransparencySettings {
    /// The camera's OIT component, when `order_independent = true`.
    pub fn oit_component(&self) -> Option<bevy::core_pipeline::oit::OrderIndependentTransparencySettings> {
        self.oit.map(|k| bevy::core_pipeline::oit::OrderIndependentTransparencySettings {
            sorted_fragment_max_count: k.layers,
            fragments_per_pixel_average: k.fragments_per_pixel,
            alpha_threshold: k.alpha_threshold,
        })
    }

    /// Bevy's `ScreenSpaceTransmission` with the table's overrides
    /// (Bevy's default when the table sets neither).
    pub fn transmission_component(&self) -> bevy::pbr::ScreenSpaceTransmission {
        use bevy::pbr::ScreenSpaceTransmissionQuality as Q;
        let mut t = bevy::pbr::ScreenSpaceTransmission::default();
        if let Some(s) = self.transmission_steps {
            t.steps = s as usize;
        }
        if let Some(q) = self.transmission_quality {
            t.quality = match q {
                TransmissionQuality::Low => Q::Low,
                TransmissionQuality::Medium => Q::Medium,
                TransmissionQuality::High => Q::High,
                TransmissionQuality::Ultra => Q::Ultra,
            };
        }
        t
    }

    /// JSON for MCP `describe_scene` (null when absent).
    #[allow(dead_code)]
    pub fn describe(&self) -> serde_json::Value {
        if *self == TransparencySettings::default() {
            return serde_json::Value::Null;
        }
        let mut j = serde_json::Map::new();
        j.insert("order_independent".into(), self.oit.is_some().into());
        if let Some(k) = self.oit {
            j.insert("oit_layers".into(), k.layers.into());
            j.insert("oit_fragments_per_pixel".into(), k.fragments_per_pixel.into());
            j.insert("oit_alpha_threshold".into(), k.alpha_threshold.into());
        }
        if let Some(s) = self.transmission_steps {
            j.insert("transmission_steps".into(), s.into());
        }
        if let Some(q) = self.transmission_quality {
            j.insert("transmission_quality".into(), q.name().into());
        }
        serde_json::Value::Object(j)
    }
}

/// Resolve the table itself (ranges, switch rules). Cross-table rules
/// are in [`check_transparency`].
pub(super) fn resolve_transparency(
    dto: Option<&TransparencyDto>,
    source: &str,
) -> Result<TransparencySettings, String> {
    let Some(d) = dto else {
        return Ok(TransparencySettings::default());
    };
    let oit_on = d.order_independent == Some(true);
    let oit_keys: Vec<&str> = [
        (d.oit_layers.is_some(), "oit_layers"),
        (d.oit_fragments_per_pixel.is_some(), "oit_fragments_per_pixel"),
        (d.oit_alpha_threshold.is_some(), "oit_alpha_threshold"),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .map(|(_, k)| k)
    .collect();
    if !oit_on && !oit_keys.is_empty() {
        return Err(format!(
            "{source}: [transparency] {} only configure order-independent transparency, which is off (order_independent is false or absent); set order_independent = true or remove them",
            oit_keys.join(", ")
        ));
    }
    if d.order_independent.is_none() && d.transmission_steps.is_none() && d.transmission_quality.is_none() {
        return Err(format!(
            "{source}: [transparency] sets nothing; set order_independent = true, transmission_steps or transmission_quality, or remove the table"
        ));
    }
    let oit = if oit_on {
        let layers = match d.oit_layers {
            None => 8,
            Some(v) if (1..=32).contains(&v) => v,
            Some(v) => {
                return Err(format!(
                    "{source}: [transparency] oit_layers (Bevy sorted_fragment_max_count: fragments per pixel sorted exactly) must be an integer in 1..=32, got {v}"
                ));
            }
        };
        let fragments_per_pixel = match d.oit_fragments_per_pixel.map(|f| f.0) {
            None => 4.0,
            Some(v) if v.is_finite() && v > 0.0 && v <= 16.0 => v,
            Some(v) => {
                return Err(format!(
                    "{source}: [transparency] oit_fragments_per_pixel (Bevy fragments_per_pixel_average: the fragment buffer holds width * height * this many fragments) must be finite and in (0, 16], got {v}"
                ));
            }
        };
        let alpha_threshold = match d.oit_alpha_threshold.map(|f| f.0) {
            None => 0.0,
            Some(v) if v.is_finite() && (0.0..=1.0).contains(&v) => v,
            Some(v) => {
                return Err(format!(
                    "{source}: [transparency] oit_alpha_threshold must be finite and in [0, 1], got {v}"
                ));
            }
        };
        Some(OitKnobs { layers, fragments_per_pixel, alpha_threshold })
    } else {
        None
    };
    let transmission_steps = match d.transmission_steps {
        None => None,
        Some(v) if v <= 16 => Some(v),
        Some(v) => {
            return Err(format!(
                "{source}: [transparency] transmission_steps (Bevy ScreenSpaceTransmission::steps: one frame copy per step) must be an integer in 0..=16, got {v}"
            ));
        }
    };
    let transmission_quality = match d.transmission_quality.as_deref() {
        None => None,
        Some("low") => Some(TransmissionQuality::Low),
        Some("medium") => Some(TransmissionQuality::Medium),
        Some("high") => Some(TransmissionQuality::High),
        Some("ultra") => Some(TransmissionQuality::Ultra),
        Some(other) => {
            return Err(format!(
                "{source}: [transparency] unknown transmission_quality {other:?}; valid: {VALID_TRANSMISSION_QUALITY}"
            ));
        }
    };
    Ok(TransparencySettings { oit, transmission_steps, transmission_quality })
}

/// What the cross-table rules need from the rest of the scene.
pub(super) struct TransparencyCtx<'a> {
    pub source: &'a str,
    pub style: &'a str,
    /// (name, material) of every shape entity and heightmap.
    pub materials: Vec<(&'a str, &'a EntityMaterial)>,
    pub sim_emitters: &'a [crate::particle_sim::SimEmitter],
    /// `[aa] msaa` as written (None = Bevy's default 4x).
    pub msaa: Option<Msaa>,
    /// Something else forces `Msaa::Off`: `[ao]` or `[reflections] ssr`.
    pub msaa_forced_off: Option<&'static str>,
    /// Entities with an `[entity.reflector]` table.
    pub reflector_entities: Vec<&'a str>,
    /// A transmissive material exists (shape, water or glTF model).
    pub any_transmission: bool,
}

/// The cross-table rules of WP-B4: the alpha modes against MSAA, and
/// `[transparency]` against everything that cannot take part in OIT.
pub(super) fn check_transparency(t: &TransparencySettings, c: &TransparencyCtx) -> Result<(), String> {
    use crate::material::AlphaModeKnob as A;
    let source = c.source;
    let oit = t.oit.is_some();
    // MSAA as the camera will have it.
    let msaa_off_reason: Option<String> = if oit {
        Some("[transparency] order_independent = true (it turns MSAA off)".into())
    } else if c.msaa == Some(Msaa::Off) {
        Some("[aa] msaa = 0".into())
    } else {
        c.msaa_forced_off.map(|r| format!("{r} (it turns MSAA off)"))
    };
    for (name, m) in &c.materials {
        let mode = m.standard.alpha_mode_or_opaque();
        if mode == A::AlphaToCoverage {
            if let Some(r) = &msaa_off_reason {
                return Err(format!(
                    "{source}: entity {name:?} [entity.material] alpha_mode = \"alpha_to_coverage\" needs MSAA (without it Bevy renders it exactly like alpha_mode = \"mask\" with cutoff 0.5), and MSAA is off here because of {r}; use alpha_mode = \"mask\" or turn MSAA back on"
                ));
            }
        }
        if mode.reads_alpha() && c.reflector_entities.contains(name) {
            return Err(format!(
                "{source}: entity {name:?} has an [entity.reflector] table and [entity.material] alpha_mode = {:?}; a planar reflector is an opaque mirror surface (its material extension composites the reflection over an opaque base), so remove alpha_mode or the reflector",
                mode.name()
            ));
        }
    }
    if (t.transmission_steps.is_some() || t.transmission_quality.is_some()) && !c.any_transmission {
        return Err(format!(
            "{source}: [transparency] transmission_steps / transmission_quality configure Bevy's screen-space transmission, and no material uses it (no [entity.material] transmission > 0, no [water], no glTF model with KHR_materials_transmission); set a transmission or remove them"
        ));
    }
    if !oit {
        return Ok(());
    }
    if c.style != "pbr" {
        return Err(format!(
            "{source}: [transparency] order_independent = true only applies to style \"pbr\": Bevy's OIT needs each transparent material's fragment shader to write into the OIT buffer (oit_draw in Bevy's StandardMaterial shader), and the {} materials have no transparent alpha mode and no such call; remove order_independent or switch the scene to pbr",
            c.style
        ));
    }
    if let Some(m) = c.msaa {
        if m != Msaa::Off {
            return Err(format!(
                "{source}: [transparency] order_independent = true cannot be combined with [aa] msaa = {} (Bevy 0.20.1 panics: \"MSAA is not supported when using OrderIndependentTransparency\", oit/mod.rs check_msaa); OIT turns MSAA off, so set [aa] msaa = 0 or remove it",
                m.samples()
            ));
        }
    }
    let mut participants = 0usize;
    for (name, m) in &c.materials {
        let mode = m.standard.alpha_mode_or_opaque();
        if mode == A::Multiply {
            return Err(format!(
                "{source}: entity {name:?} [entity.material] alpha_mode = \"multiply\" cannot take part in order-independent transparency (Bevy's OIT takes blend, premultiplied and add only; a multiply surface would be blended before every OIT fragment, whatever its depth); use another alpha_mode or remove [transparency] order_independent"
            ));
        }
        if mode.takes_part_in_oit() && m.needs_transmission_pass() {
            return Err(format!(
                "{source}: entity {name:?} [entity.material] combines transmission > 0 with alpha_mode = {:?}; under order-independent transparency Bevy would route it through the transmissive phase into the OIT buffer, two transparency models on one surface; remove alpha_mode or transmission",
                mode.name()
            ));
        }
        if mode.takes_part_in_oit() {
            participants += 1;
        }
    }
    for e in c.sim_emitters {
        if e.soft_distance > 0.0 {
            return Err(format!(
                "{source}: emitter {:?} sets soft_distance, and soft particles cannot take part in order-independent transparency (their material extension has its own fragment shader, which does not write into Bevy's OIT buffer, so they would be drawn unblended); remove soft_distance or [transparency] order_independent",
                e.name
            ));
        }
        if e.blend != crate::particle_sim::Blend::Opaque {
            participants += 1;
        }
    }
    if participants == 0 {
        return Err(format!(
            "{source}: [transparency] order_independent = true is inert: no material takes part (an [entity.material] alpha_mode of \"blend\", \"premultiplied\" or \"add\", or an [entity.emitter] with blend = \"alpha\" or \"additive\"); add one or remove order_independent"
        ));
    }
    Ok(())
}
