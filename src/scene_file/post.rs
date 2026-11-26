use super::*;

/// Post-processing for one scene file (loop 7): the `[post]` table.
/// `tonemapping` is the Bevy enum; `bloom` is `None` unless
/// `[post] bloom = true`, in which case it carries the resolved bloom
/// knobs as plain data. The knobs are deliberately NOT a Bevy `Bloom`
/// component: `Bloom` has no `Debug` impl, and `ParsedScene` requires
/// one — so the component is built at the spawn site instead (see
/// [`PostSettings::bloom_component`]).
///
/// Loop 9 adds the same plain-data shape for the cheap wins:
/// `vignette` / `chromatic_aberration` / `film_grain` are `None` unless
/// their strength knob is set and > 0 (the strength IS the switch — 0 =
/// off); `auto_exposure` is `None` unless `[post] auto_exposure = true`.
#[derive(Clone, Debug)]
pub struct PostSettings {
    pub tonemapping: Tonemapping,
    pub bloom: Option<BloomKnobs>,
    pub vignette: Option<VignetteKnobs>,
    pub chromatic_aberration: Option<ChromaticAberrationKnobs>,
    pub film_grain: Option<FilmGrainKnobs>,
    pub halftone: Option<HalftoneKnobs>,
    pub auto_exposure: Option<AutoExposureKnobs>,
    /// WP-B1: Bevy's `LensDistortion` knobs from `[post]
    /// lens_distortion_*`; `None` unless `lens_distortion_intensity`
    /// is set and non-zero (the intensity is the switch).
    pub lens_distortion: Option<LensDistortionKnobs>,
    /// WP-B1: Bevy's `ColorGrading` from the `[color-grading]` table
    /// (resolved in `resolve_color_grading`, stored here so every
    /// consumer of `PostSettings` sees it). `None` = no table: the
    /// camera keeps the default `ColorGrading` Bevy's
    /// `register_required_components::<Camera3d, ColorGrading>` gives
    /// it, and nothing is inserted.
    pub color_grading: Option<ColorGrading>,
    /// WP-J2: `[color-grading.channels]` (None = off, no pass).
    pub channel_grade: Option<crate::channel_grade::DirectorChannelGrade>,
}

impl Default for PostSettings {
    fn default() -> Self {
        Self {
            tonemapping: Tonemapping::Linear,
            bloom: None,
            vignette: None,
            chromatic_aberration: None,
            film_grain: None,
            halftone: None,
            auto_exposure: None,
            lens_distortion: None,
            color_grading: None,
            channel_grade: None,
        }
    }
}

impl PostSettings {
    /// Build Bevy's `LensDistortion` component (WP-B1) from the
    /// resolved knobs. Every field is a scene knob; unset knobs take
    /// Bevy's `LensDistortion::default()` (scale 1.0, multiplier
    /// [1, 1], center [0.5, 0.5], edge curvature 0.0).
    pub fn lens_distortion_component(&self) -> Option<LensDistortion> {
        let k = self.lens_distortion.as_ref()?;
        Some(LensDistortion {
            intensity: k.intensity,
            scale: k.scale,
            multiplier: Vec2::from_array(k.multiplier),
            center: Vec2::from_array(k.center),
            edge_curvature: k.edge_curvature,
        })
    }

    /// Bevy's `ColorGrading` for the camera (WP-B1); `None` when the
    /// scene has no `[color-grading]` table.
    pub fn color_grading_component(&self) -> Option<ColorGrading> {
        self.color_grading.clone()
    }

    /// Build Bevy's `Bloom` component for the camera from the resolved
    /// knobs. `max_mip_dimension` takes Bevy's `Bloom::NATURAL` value
    /// (not a scene knob — Bevy: "only tweak if you are seeing visual
    /// artifacts"); `scale` is `[post] bloom_scale` (WP-G, default the
    /// NATURAL [1, 1]). Spawning the component
    /// auto-inserts `Hdr` (`#[require(Hdr)]`), so bloom thresholds run
    /// in HDR space.
    pub fn bloom_component(&self) -> Option<Bloom> {
        let k = self.bloom.as_ref()?;
        let natural = Bloom::NATURAL;
        Some(Bloom {
            intensity: k.intensity,
            low_frequency_boost: k.low_frequency_boost,
            low_frequency_boost_curvature: k.low_frequency_boost_curvature,
            high_pass_frequency: k.high_pass_frequency,
            prefilter: BloomPrefilter {
                threshold: k.threshold,
                threshold_softness: k.threshold_softness,
            },
            composite_mode: match k.composite {
                BloomComposite::EnergyConserving => {
                    BloomCompositeMode::EnergyConserving
                }
                BloomComposite::Additive => BloomCompositeMode::Additive,
            },
            max_mip_dimension: natural.max_mip_dimension,
            scale: Vec2::from_array(k.scale),
        })
    }

    /// Build Bevy's `Vignette` component from the resolved knobs (loop 9).
    /// The strength and (WP-G) radius / smoothness / roundness are scene
    /// knobs; unset ones and center / edge compensation / color take
    /// Bevy's `Vignette::default` (radius 0.75, smoothness 5.0,
    /// roundness 1.0, center, black).
    pub fn vignette_component(&self) -> Option<Vignette> {
        let k = self.vignette.as_ref()?;
        let d = Vignette::default();
        Some(Vignette {
            intensity: k.strength,
            radius: k.radius.unwrap_or(d.radius),
            smoothness: k.smoothness.unwrap_or(d.smoothness),
            roundness: k.roundness.unwrap_or(d.roundness),
            ..d
        })
    }

    /// Build Bevy's `ChromaticAberration` component (loop 9). Only the
    /// strength is a scene knob; `max_samples` stays at Bevy's default
    /// (8) and the LUT is Bevy's default 3x1 red/green/blue gradient.
    pub fn chromatic_aberration_component(&self) -> Option<ChromaticAberration> {
        let k = self.chromatic_aberration.as_ref()?;
        Some(ChromaticAberration {
            intensity: k.strength,
            ..Default::default()
        })
    }

    /// Build the engine's `DirectorFilmGrain` component (loop 9).
    pub fn film_grain_component(&self) -> Option<DirectorFilmGrain> {
        let k = self.film_grain.as_ref()?;
        Some(DirectorFilmGrain {
            strength: k.strength,
            seed: k.seed,
        })
    }

    /// Build the engine's `DirectorHalftone` component (loop 15).
    pub fn halftone_component(&self) -> Option<DirectorHalftone> {
        let k = self.halftone.as_ref()?;
        Some(DirectorHalftone {
            strength: k.strength,
            dot_size: k.dot_size,
            angle_rad: k.angle_rad,
            color: k.color,
        })
    }

    /// Build the engine's `DirectorAutoExposure` component (loop 9).
    pub fn auto_exposure_component(&self) -> Option<DirectorAutoExposure> {
        let k = self.auto_exposure.as_ref()?;
        Some(DirectorAutoExposure {
            target: k.target,
            speed: k.speed,
        })
    }
}

/// Resolved vignette knob (loop 9): the strength IS the switch — `None`
/// means the knob was absent or 0.0.
#[derive(Clone, Copy, Debug)]
pub struct VignetteKnobs {
    pub strength: f32,
    /// WP-G: Bevy `Vignette::radius / smoothness / roundness`; `None` =
    /// Bevy's default (0.75 / 5.0 / 1.0).
    pub radius: Option<f32>,
    pub smoothness: Option<f32>,
    pub roundness: Option<f32>,
}

/// Resolved chromatic-aberration knob (loop 9): the strength IS the
/// switch — `None` means the knob was absent or 0.0.
#[derive(Clone, Copy, Debug)]
pub struct ChromaticAberrationKnobs {
    pub strength: f32,
}

/// Resolved film-grain knobs (loop 9): strength is the switch, seed is a
/// fixed deterministic seed (default `DEFAULT_FILM_GRAIN_SEED`).
#[derive(Clone, Copy, Debug)]
pub struct FilmGrainKnobs {
    pub strength: f32,
    pub seed: u32,
}

/// Resolved halftone knobs (loop 15): strength is the switch; dot size
/// is in pixels; angle is in radians (normalized mod 180, degrees →
/// radians in `resolve`); colour is `[f32; 3]` in display space (each
/// sRGB channel from the TOML `[0..255]` triple as `channel / 255.0` —
/// no linear conversion, the colour is mixed in display space).
#[derive(Clone, Copy, Debug)]
pub struct HalftoneKnobs {
    pub strength: f32,
    pub dot_size: u32,
    pub angle_rad: f32,
    pub color: [f32; 3],
}

/// Resolved lens-distortion knobs (WP-B1): Bevy's `LensDistortion`
/// fields as plain data (`LensDistortion` has no `Debug` impl).
#[derive(Clone, Copy, Debug)]
pub struct LensDistortionKnobs {
    pub intensity: f32,
    pub scale: f32,
    pub multiplier: [f32; 2],
    pub center: [f32; 2],
    pub edge_curvature: f32,
}

/// Resolved auto-exposure knobs (loop 9): target mean luminance (linear)
/// + speed (fraction of the metered correction applied per frame).
#[derive(Clone, Copy, Debug)]
pub struct AutoExposureKnobs {
    pub target: f32,
    pub speed: f32,
}

/// Ambient occlusion for one scene file (loop 9): the `[ao]` table.
///
/// Bevy 0.20.1's `ScreenSpaceAmbientOcclusion` (VBAO/XeGTAO, see
/// `bevy_pbr/src/ssao/` in the local registry source) — the plugin is
/// already added by Bevy's `PbrPlugin`, so the engine only has to put
/// the component on the camera. `enabled = false` (or no `[ao]` table
/// at all) means no component and no camera change: the render is
/// bit-identical to before. `enabled = true` also inserts
/// `Msaa::Off` on the camera: Bevy's SSAO extract skips any camera
/// whose MSAA is not off (`ssao/mod.rs`: `extract_ssao_settings`
/// logs "SSAO is being used which requires Msaa::Off" and drops the
/// camera), and every Director camera otherwise carries Bevy's
/// default MSAA 4x (`register_required_components::<Camera, Msaa>`).
/// The MSAA switch is part of the mechanism, not a side effect to
/// hide: the `[ao]` pin differs from the no-AO pin by SSAO + the
/// MSAA switch together, and the SSAO-only contribution is isolated
/// by the radius probes (same `Msaa::Off`, different radius ->
/// different hashes).
///
/// Determinism: without TAA the `TEMPORAL_JITTER` shader def is off,
/// so the SSAO shader's noise comes only from the fixed 64x64
/// Hilbert LUT (`load_noise` in `ssao.wesl` — the `frame_count`
/// term is inside the `@if(TEMPORAL_JITTER)` branch), and the
/// spatial denoiser has no frame input at all. The engine never adds
/// `TemporalAntiAliasing` / `TemporalJitter`, so the SSAO texture is
/// a pure function of the frame's depth + normals — repeat renders
/// are identical (verified: render-twice on the AO example scenes).
///
/// There is NO strength/intensity knob: Bevy 0.20.1's component
/// exposes only `quality_level`, `radius`, and
/// `constant_object_thickness` — no strength field exists to expose,
/// so the engine does not invent one. `radius` is the breadth
/// control (larger = broader occlusion, more haloing/noise).
#[derive(Clone, Debug)]
pub struct AoSettings {
    pub enabled: bool,
    pub quality: ScreenSpaceAmbientOcclusionQualityLevel,
    pub radius: f32,
    pub thickness: f32,
}

impl Default for AoSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            quality: ScreenSpaceAmbientOcclusionQualityLevel::default(),
            radius: 0.7285,
            thickness: 0.25,
        }
    }
}

impl AoSettings {
    /// Build Bevy's `ScreenSpaceAmbientOcclusion` component for the
    /// camera from the resolved knobs. `None` when AO is off — the
    /// caller then inserts nothing (no component, no `Msaa::Off`).
    /// Defaults are Bevy's own (`DEFAULT_SSAO_RADIUS` =
    /// 0.5 * 1.457 = 0.7285, thickness 0.25, quality High).
    pub fn ssao_component(&self) -> Option<ScreenSpaceAmbientOcclusion> {
        if !self.enabled {
            return None;
        }
        Some(ScreenSpaceAmbientOcclusion {
            quality_level: self.quality,
            radius: self.radius,
            constant_object_thickness: self.thickness,
        })
    }
}

/// Depth of field for one scene file (loop 10): the `[dof]` table.
///
/// Bevy 0.20.1's `DepthOfField` (`bevy_post_process/src/dof/mod.rs`,
/// in the local registry source) — the plugin is already added by
/// Bevy's `PostProcessPlugin` (via `DefaultPlugins`, `bevy_post_process`
/// feature), so the engine only has to put the component on the camera.
/// `enabled = false` (or no `[dof]` table at all) means no component
/// and no camera change: the render is bit-identical to before.
///
/// Spike findings (local Bevy 0.20.1 source, not memory):
/// * No prepass is required: `configure_depth_of_field_view_targets`
///   sets `TEXTURE_BINDING` on the view's depth texture itself, and
///   the bind-group layout reads the multisampled depth texture when
///   MSAA is on, the plain one when it is off — DoF works with any
///   `Msaa`, including the default 4x and the `Msaa::Off` AO forces.
/// * Runs after bloom, before tonemapping (`depth_of_field.after(bloom)
///   .before(tonemapping)` in `Core3d`).
/// * Defaults are Bevy's own `DepthOfField::default()`: focal distance
///   10.0 m, aperture f/1.0 (`PhysicalCameraParameters::default()`),
///   sensor height 0.01866 m (Super 35), max circle of confusion 64 px,
///   mode Gaussian, max depth infinity.
/// * `max_depth` (WP-G): Bevy's `DepthOfField::max_depth`, metres,
///   finite and > 0; absent = Bevy's default (infinity), so the sky /
///   clear colour blurs at most to the max circle of confusion. A
///   finite value treats everything farther (and the sky) as that far.
///
/// Determinism: a pure function of the frame's color + depth buffers
/// — no temporal state, no frame-count term anywhere in the pass —
/// so repeat renders are identical and frame-range shards match full
/// renders (unlike motion blur / TAA).
#[derive(Clone, Debug)]
pub struct DofSettings {
    pub enabled: bool,
    pub mode: DepthOfFieldMode,
    pub focal_distance: f32,
    pub aperture_f_stops: f32,
    pub sensor_height: f32,
    pub max_circle_of_confusion_diameter: f32,
    /// WP-G: `DepthOfField::max_depth` (infinity = Bevy's default).
    pub max_depth: f32,
}

impl Default for DofSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: DepthOfFieldMode::default(),
            focal_distance: 10.0,
            aperture_f_stops: 1.0,
            sensor_height: 0.01866,
            max_circle_of_confusion_diameter: 64.0,
            max_depth: f32::INFINITY,
        }
    }
}

impl DofSettings {
    /// Build Bevy's `DepthOfField` component for the camera from the
    /// resolved knobs. `None` when DoF is off — the caller then
    /// inserts nothing. `max_depth` is infinity (Bevy's default)
    /// unless `[dof] max_depth` sets it.
    pub fn dof_component(&self) -> Option<DepthOfField> {
        if !self.enabled {
            return None;
        }
        Some(DepthOfField {
            mode: self.mode,
            focal_distance: self.focal_distance,
            sensor_height: self.sensor_height,
            aperture_f_stops: self.aperture_f_stops,
            max_circle_of_confusion_diameter: self.max_circle_of_confusion_diameter,
            max_depth: self.max_depth,
        })
    }
}

/// Motion blur for one scene file (loop 10): the `[motion-blur]` table.
///
/// Bevy 0.20.1's `MotionBlur` (`bevy_post_process/src/motion_blur/`,
/// local registry source) — also already in `PostProcessPlugin`, so
/// the engine only puts the component on the camera. `enabled = false`
/// (or no table at all) means no component and no camera change:
/// the render is bit-identical to before.
///
/// Spike findings (local Bevy 0.20.1 source):
/// * The component `#[require]`s `MotionVectorPrepass`, which Bevy
///   auto-inserts — the engine never adds a prepass by hand. The
///   pipeline reads `Msaa` and specialises on the sample count, so
///   motion blur works with the default MSAA 4x (and with Off).
/// * Runs before bloom in `Core3d` post-processing.
/// * Defaults are Bevy's own `MotionBlur::default()`: shutter angle
///   0.5 (180 degrees at 24 fps), samples 1 (3 taps per pixel).
/// * Bevy's docs: shutter > 1 is non-physical (blur stretches past
///   the frame's travel) but allowed for artistic effect; samples 0
///   is equivalent to disabling. The engine hard-errors both
///   degenerate inputs instead (shutter must be > 0, samples >= 1)
///   so a present table can never be a silent no-op.
///
/// Determinism — the one temporal mechanism that lands, and the
/// reason it is bounded: a frame's blur reads the per-pixel motion
/// vectors, which span exactly ONE previous frame (current vs
/// previous clip-space positions). The previous frame is itself a
/// pure function of its frame index, so a full run from frame 0 is
/// reproducible — repeat renders are bit-identical (pinned frame
/// 12, plus a render-twice registry entry). But a frame is NOT a
/// pure function of its own index alone, so frame-range shards do
/// NOT match full runs for motion-blur scenes: a shard starting at
/// frame S renders S's content during pre-roll (the tick is frozen
/// there), so its "previous" frame IS S and the blur is zero,
/// while the full run's frame S blurs from S-1. This is a
/// documented limitation, not a silent one — see the header docs
/// and docs/mechanisms.md. Frame 0 of any run has
/// no motion for the same reason (pre-roll renders the frozen
/// tick 0, so previous == current) and is byte-identical with the
/// table on or off — the pin is frame 12, never frame 0.
#[derive(Clone, Debug)]
pub struct MotionBlurSettings {
    pub enabled: bool,
    pub shutter_angle: f32,
    pub samples: u32,
}

impl Default for MotionBlurSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shutter_angle: 0.5,
            samples: 1,
        }
    }
}

impl MotionBlurSettings {
    /// Build Bevy's `MotionBlur` component for the camera from the
    /// resolved knobs. `None` when motion blur is off — the caller
    /// then inserts nothing (no component, no prepass).
    pub fn motion_blur_component(&self) -> Option<MotionBlur> {
        if !self.enabled {
            return None;
        }
        Some(MotionBlur {
            shutter_angle: self.shutter_angle,
            samples: self.samples,
        })
    }
}

/// Anti-aliasing for one scene file (loop 10): the `[aa]` table.
///
/// Resolved anti-aliasing knobs (loop 10): plain data mirroring
/// Bevy's `Msaa` / `Fxaa` / `Smaa` components for the camera.
/// `None` on every field = the table is absent (or sets nothing),
/// and the camera keeps Bevy's default MSAA 4x with no post AA.
///
/// MSAA (`bevy_render::view::Msaa`): Off = 1, Sample2, Sample4
/// [default], Sample8 in Bevy — but only 0 (Off) and 4 render on
/// lavapipe; 2 and 8 are hard errors in `resolve_aa` (the
/// view-target texture creation fails and the render exits 1 with
/// no frame). The camera otherwise carries Bevy's default Sample4
/// via `register_required_components::<Camera, Msaa>` — so a scene
/// without `[aa]`, and a scene with `[aa] msaa = 4`, render
/// byte-identically (proven by the pin), and `msaa` is `None`
/// unless the table explicitly sets it.
///
/// FXAA (`bevy_anti_alias::fxaa::Fxaa`): one fullscreen pass after
/// tonemapping, reading the finished frame. `enabled` is the switch
/// (the engine only inserts the component when `fxaa = true`);
/// `edge_threshold` / `edge_threshold_min` share one scene knob
/// (`fxaa_sensitivity`, Bevy default High / High) — the two
/// thresholds are not split because no probe distinguishes them on
/// lavapipe. SMAA (`bevy_anti_alias::smaa::Smaa`) is a documented
/// NO-GO on lavapipe (`resolve_aa` hard-errors `smaa = true`):
/// three passes with one `preset` knob, real LUTs from the
/// `smaa_luts` Cargo feature, all components ready — yet the
/// output is byte-identical to no-SMAA on every frame and preset
/// (see docs/mechanisms.md, Anti-aliasing). The `smaa` field
/// stays (always `None`) so re-enabling is a one-line change.
///
/// Determinism: MSAA resolve on lavapipe is a fixed sample pattern
/// — a pure function of the frame, no temporal state — so repeat
/// renders are identical and frame-range shards match full runs.
/// The same holds for FXAA (no history, no frame-count term).
#[derive(Clone)]
pub struct AaSettings {
    pub msaa: Option<Msaa>,
    pub fxaa: Option<Fxaa>,
    pub smaa: Option<Smaa>,
    /// WP-B1: Bevy's `ContrastAdaptiveSharpening`
    /// (`bevy_anti_alias::contrast_adaptive_sharpening`), `None`
    /// unless `[aa] sharpening_strength` is set and > 0 (the strength
    /// is the switch).
    pub cas: Option<ContrastAdaptiveSharpening>,
}

// Manual Debug: neither `Fxaa` nor `Smaa` (nor `SmaaPreset`) derives
// Debug in Bevy 0.20.1, but `ParsedScene` derives Debug, so this
// struct must too. Format the knobs as their scene-file spellings.
impl std::fmt::Debug for AaSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let fxaa = self.fxaa.as_ref().map(|fx| {
            format!(
                "enabled={} sensitivity={}",
                fx.enabled,
                fx.edge_threshold.get_str()
            )
        });
        let smaa = self.smaa.as_ref().map(|sm| {
            match sm.preset {
                SmaaPreset::Low => "low",
                SmaaPreset::Medium => "medium",
                SmaaPreset::High => "high",
                SmaaPreset::Ultra => "ultra",
            }
        });
        let cas = self
            .cas
            .as_ref()
            .map(|c| format!("sharpening_strength={} denoise={}", c.sharpening_strength, c.denoise));
        f.debug_struct("AaSettings")
            .field("msaa", &self.msaa)
            .field("fxaa", &fxaa)
            .field("smaa", &smaa)
            .field("cas", &cas)
            .finish()
    }
}

impl Default for AaSettings {
    fn default() -> Self {
        Self {
            msaa: None,
            fxaa: None,
            smaa: None,
            cas: None,
        }
    }
}

impl AaSettings {
    /// Build Bevy's `Msaa` component for the camera. `None` when the
    /// table is absent or sets no `msaa` — the caller then inserts
    /// nothing and the camera keeps Bevy's default Sample4.
    pub fn msaa_component(&self) -> Option<Msaa> {
        self.msaa
    }

    /// Build Bevy's `Fxaa` component for the camera. `None` when the
    /// table is absent or sets `fxaa = false` — nothing inserted,
    /// bit-identical to before.
    pub fn fxaa_component(&self) -> Option<Fxaa> {
        self.fxaa.clone()
    }

    /// Build Bevy's `Smaa` component for the camera. `None` when the
    /// table is absent or sets `smaa = false` — nothing inserted,
    /// bit-identical to before.
    pub fn smaa_component(&self) -> Option<Smaa> {
        self.smaa
    }

    /// Build Bevy's `ContrastAdaptiveSharpening` component (WP-B1).
    /// `None` when `[aa] sharpening_strength` is absent or 0 —
    /// nothing inserted, bit-identical to before.
    pub fn cas_component(&self) -> Option<ContrastAdaptiveSharpening> {
        self.cas.clone()
    }
}

/// Resolved bloom knobs (loop 7): plain data mirroring Bevy's `Bloom`
/// fields that the `[post]` table exposes. Unset knobs take Bevy's
/// `Bloom::NATURAL` defaults (see `resolve_post`).
#[derive(Clone, Copy, Debug)]
pub struct BloomKnobs {
    pub intensity: f32,
    pub low_frequency_boost: f32,
    pub low_frequency_boost_curvature: f32,
    pub high_pass_frequency: f32,
    pub threshold: f32,
    pub threshold_softness: f32,
    pub composite: BloomComposite,
    /// WP-G: `Bloom::scale` (default `Bloom::NATURAL.scale` = [1, 1]).
    pub scale: [f32; 2],
}

/// Bloom composite mode, as named in the scene file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BloomComposite {
    EnergyConserving,
    Additive,

}

/// The `[ao]` table (loop 9): ambient occlusion. Every field is
/// optional; each defaults independently (`enabled` true when the
/// table is present at all — writing the table IS opting in, like
/// `[post] bloom = true` is the bloom opt-in; `quality` High,
/// `radius` 0.7285, `thickness` 0.25 are Bevy's own defaults).
/// Unknown keys are a hard error (`deny_unknown_fields`, like
/// `[style-params]` / `[environment]` — a typo'd knob silently
/// falling back to Bevy's default would be a silently ignored AO
/// decision).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct AoDto {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_AO_QUALITIES))))]
    quality: Option<String>,
    #[serde(default)]
    radius: Option<FlexF32>,
    #[serde(default)]
    thickness: Option<FlexF32>,
}

/// The `[dof]` table (loop 10): depth of field. Every field is
/// optional; each defaults independently (`enabled` true when the
/// table is present at all — writing the table IS opting in, like
/// `[ao]`; the rest are Bevy's own `DepthOfField::default()` values:
/// mode Gaussian, focal distance 10.0, aperture f/1.0, sensor height
/// 0.01866, max circle of confusion 64.0). Unknown keys are a hard
/// error (`deny_unknown_fields`, like `[ao]` — a typo'd knob silently
/// falling back to Bevy's default would be a silently ignored DoF
/// decision).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct DofDto {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_DOF_MODES))))]
    mode: Option<String>,
    #[serde(default)]
    focal_distance: Option<FlexF32>,
    #[serde(default)]
    pub(super) aperture_f_stops: Option<FlexF32>,
    #[serde(default)]
    pub(super) sensor_height: Option<FlexF32>,
    #[serde(default)]
    max_circle_of_confusion_diameter: Option<FlexF32>,
    /// WP-G: Bevy `DepthOfField::max_depth`, metres, finite and > 0;
    /// absent = infinity (Bevy's default).
    #[serde(default)]
    max_depth: Option<FlexF32>,
}

/// The `[motion-blur]` table (loop 10): motion blur. Every field is
/// optional; each defaults independently (`enabled` true when the
/// table is present at all; shutter angle 0.5 and samples 1 are
/// Bevy's own `MotionBlur::default()` values). Unknown keys are a
/// hard error (`deny_unknown_fields`, like `[ao]`).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct MotionBlurDto {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    shutter_angle: Option<FlexF32>,
    #[serde(default)]
    samples: Option<u32>,
}

/// The `[aa]` table (loop 10): anti-aliasing. MSAA + FXAA + SMAA
/// (see `AaSettings`); every field is optional. `msaa` is the sample
/// count: 0 | 2 | 4 | 8 — absent means "do not touch the camera", i.e.
/// Bevy's default Sample4, NOT an implicit off. `fxaa` / `smaa` are
/// bool switches (false = absent); `fxaa_sensitivity` /
/// `smaa_preset` are string knobs that error without their switch.
/// Unknown keys are a hard error (`deny_unknown_fields`, like `[ao]`).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct AaDto {
    #[serde(default)]
    msaa: Option<u32>,
    #[serde(default)]
    fxaa: Option<bool>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_FXAA_SENSITIVITY))))]
    fxaa_sensitivity: Option<String>,
    #[serde(default)]
    smaa: Option<bool>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SMAA_PRESET))))]
    smaa_preset: Option<String>,
    /// WP-B1: Bevy `ContrastAdaptiveSharpening::sharpening_strength`,
    /// (0, 1]; absent or 0 = off (the strength is the switch).
    #[serde(default)]
    sharpening_strength: Option<FlexF32>,
    /// WP-B1: Bevy `ContrastAdaptiveSharpening::denoise`; needs
    /// `sharpening_strength` > 0.
    #[serde(default)]
    sharpening_denoise: Option<bool>,
}

/// The `[post]` table (loop 7): tonemapping mode + bloom. Every bloom
/// knob is `Option` so `convert()` can tell "explicitly set" from
/// "default" — knobs without `bloom = true` are a hard error, not
/// silently ignored (see `resolve_post`).
///
/// Loop 9 adds the cheap wins in the same table: `vignette_strength`,
/// `chromatic_aberration_strength` and `film_grain_strength` are the
/// switch (absent or 0.0 = off — no separate bool, so a set knob can
/// never be silently ignored); `film_grain_seed` is an optional fixed
/// seed; `auto_exposure` is a bool switch with `auto_exposure_target` /
/// `auto_exposure_speed` knobs that error without the switch, exactly
/// like the `bloom_*` knobs.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct PostDto {
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_TONEMAPPINGS))))]
    tonemapping: Option<String>,
    #[serde(default)]
    bloom: Option<bool>,
    #[serde(default)]
    bloom_intensity: Option<FlexF32>,
    #[serde(default)]
    bloom_low_frequency_boost: Option<FlexF32>,
    #[serde(default)]
    bloom_low_frequency_boost_curvature: Option<FlexF32>,
    #[serde(default)]
    bloom_high_pass_frequency: Option<FlexF32>,
    #[serde(default)]
    bloom_threshold: Option<FlexF32>,
    #[serde(default)]
    bloom_threshold_softness: Option<FlexF32>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_BLOOM_COMPOSITES))))]
    bloom_composite: Option<String>,
    /// WP-G: Bevy `Bloom::scale` [x, y], each finite and > 0, default
    /// [1, 1]; a large x stretches the glow sideways (anamorphic).
    /// Needs `bloom = true`.
    #[serde(default)]
    bloom_scale: Option<[FlexF32; 2]>,
    #[serde(default)]
    vignette_strength: Option<FlexF32>,
    /// WP-G: Bevy `Vignette::radius` (size of the clear centre), > 0,
    /// default 0.75. Needs `vignette_strength` > 0.
    #[serde(default)]
    vignette_radius: Option<FlexF32>,
    /// WP-G: Bevy `Vignette::smoothness` (falloff exponent), > 0,
    /// default 5.0. Needs `vignette_strength` > 0.
    #[serde(default)]
    vignette_smoothness: Option<FlexF32>,
    /// WP-G: Bevy `Vignette::roundness` (1 = circle; > 1 wider than
    /// tall), > 0, default 1.0. Needs `vignette_strength` > 0.
    #[serde(default)]
    vignette_roundness: Option<FlexF32>,
    #[serde(default)]
    chromatic_aberration_strength: Option<FlexF32>,
    #[serde(default)]
    film_grain_strength: Option<FlexF32>,
    #[serde(default)]
    film_grain_seed: Option<u32>,
    #[serde(default)]
    halftone_strength: Option<FlexF32>,
    #[serde(default)]
    halftone_dot_size: Option<u32>,
    #[serde(default)]
    halftone_angle: Option<FlexF32>,
    #[serde(default)]
    halftone_color: Option<[u8; 3]>,
    #[serde(default)]
    auto_exposure: Option<bool>,
    #[serde(default)]
    auto_exposure_target: Option<FlexF32>,
    #[serde(default)]
    auto_exposure_speed: Option<FlexF32>,
    /// WP-B1: Bevy `LensDistortion::intensity` (k1-like; > 0 barrel,
    /// < 0 pincushion). Absent or 0 = off (the intensity is the
    /// switch); otherwise |intensity| must exceed Bevy's 1e-4 skip
    /// threshold.
    #[serde(default)]
    lens_distortion_intensity: Option<FlexF32>,
    /// WP-B1: Bevy `LensDistortion::scale` (zoom after distortion),
    /// > 0, default 1.0.
    #[serde(default)]
    lens_distortion_scale: Option<FlexF32>,
    /// WP-B1: Bevy `LensDistortion::multiplier` [x, y], each >= 0,
    /// not both 0, default [1, 1].
    #[serde(default)]
    lens_distortion_multiplier: Option<[FlexF32; 2]>,
    /// WP-B1: Bevy `LensDistortion::center` in UV [x, y], each in
    /// [0, 1], default [0.5, 0.5].
    #[serde(default)]
    lens_distortion_center: Option<[FlexF32; 2]>,
    /// WP-B1: Bevy `LensDistortion::edge_curvature` (indirect k2),
    /// finite, default 0.0.
    #[serde(default)]
    lens_distortion_edge_curvature: Option<FlexF32>,
}

/// One `[color-grading.shadows]` / `.midtones` / `.highlights`
/// sub-table (WP-B1): Bevy's `ColorGradingSection` fields. Unset
/// fields take Bevy's `ColorGradingSection::default()` (saturation,
/// contrast, gamma, gain 1.0; lift 0.0).
#[derive(Deserialize, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ColorGradingSectionDto {
    #[serde(default)]
    saturation: Option<FlexF32>,
    #[serde(default)]
    contrast: Option<FlexF32>,
    #[serde(default)]
    gamma: Option<FlexF32>,
    #[serde(default)]
    gain: Option<FlexF32>,
    #[serde(default)]
    lift: Option<FlexF32>,
}

/// The `[color-grading]` table (WP-B1): Bevy's `ColorGrading`
/// (`bevy_render::view::ColorGrading`). The global fields are
/// `ColorGradingGlobal`'s, with Bevy's names and units; the three
/// per-range sections are sub-tables. Writing the table is the
/// opt-in (like `[dof]`); `enabled = false` with any other key is a
/// contradiction (hard error). Unknown keys are hard errors.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ColorGradingDto {
    #[serde(default)]
    enabled: Option<bool>,
    /// Exposure offset in stops (EV), applied before tonemapping.
    #[serde(default)]
    exposure: Option<FlexF32>,
    /// CIE 1931 x chromaticity shift of the white point (positive =
    /// warmer / redder).
    #[serde(default)]
    temperature: Option<FlexF32>,
    /// CIE 1931 y chromaticity shift of the white point (positive =
    /// more magenta, negative = greener).
    #[serde(default)]
    tint: Option<FlexF32>,
    /// Hue rotation in radians (any finite value; normalised mod 2 pi).
    #[serde(default)]
    hue: Option<FlexF32>,
    /// Saturation applied AFTER tonemapping (0 = greyscale), >= 0.
    #[serde(default)]
    post_saturation: Option<FlexF32>,
    /// [low, high] scene-luminance bounds of the midtones section,
    /// 0 <= low < high (Bevy default [0.2, 0.7]).
    #[serde(default)]
    midtones_range: Option<[FlexF32; 2]>,
    #[serde(default)]
    pub(super) shadows: Option<ColorGradingSectionDto>,
    #[serde(default)]
    pub(super) midtones: Option<ColorGradingSectionDto>,
    #[serde(default)]
    pub(super) highlights: Option<ColorGradingSectionDto>,
    /// WP-J2: per-channel (RGB) lift / gamma / gain after the tonemapper,
    /// in sRGB-encoded display space: lift tints the shadows, gain the
    /// highlights, gamma the midtones (split toning). Absent = off.
    #[serde(default)]
    pub(super) channels: Option<ChannelGradeDto>,
}

/// WP-J2: `[color-grading.channels]` — per-channel lift / gamma / gain
/// (Nuke Grade / ASC style: black -> lift, white -> gain, then the
/// 1 / gamma power), applied per R, G, B after Bevy's tonemapping.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ChannelGradeDto {
    /// [r, g, b] output level of black, each in [-0.5, 0.5] (default 0):
    /// tints / lifts the shadows, no effect at white.
    #[serde(default)]
    lift: Option<[FlexF32; 3]>,
    /// [r, g, b] midtone power, each in [0.1, 10] (default 1; > 1
    /// brightens that channel's midtones).
    #[serde(default)]
    gamma: Option<[FlexF32; 3]>,
    /// [r, g, b] output level of white, each in [0, 4] (default 1):
    /// tints the highlights, no effect at black.
    #[serde(default)]
    gain: Option<[FlexF32; 3]>,
}

/// Loop 7 `[post]`: kebab-case names of Bevy's ten `Tonemapping`
/// variants (see `headless::tonemapping_from_name` — keep in sync).
pub(super) const VALID_TONEMAPPINGS: &str = "none, linear, reinhard, reinhard-luminance, aces-fitted, agx, somewhat-boring-display-transform, tony-mc-mapface, blender-filmic, khronos-pbr-neutral";
pub(super) const VALID_BLOOM_COMPOSITES: &str = "energy-conserving, additive";
/// Loop 9 `[ao]`: the four `ScreenSpaceAmbientOcclusionQualityLevel`
/// variants with a scene name (see `resolve_ao` — keep in sync).
/// `Custom` (slice/sample counts) is deliberately not a scene knob:
/// it is a tuning escape hatch, not a look, and the four named levels
/// already span 4–54 samples per pixel.
pub(super) const VALID_AO_QUALITIES: &str = "low, medium, high, ultra";
/// Loop 10 `[dof]`: the two `DepthOfFieldMode` variants with a scene
/// name (see `resolve_dof` — keep in sync).
pub(super) const VALID_DOF_MODES: &str = "gaussian, bokeh";
/// Loop 10 `[aa]`: `fxaa_sensitivity` names (see `resolve_aa` — keep in
/// sync).
pub(super) const VALID_FXAA_SENSITIVITY: &str = "low | medium | high | ultra | extreme";
/// Loop 10 `[aa]`: `smaa_preset` names (see `resolve_aa` — keep in sync).
pub(super) const VALID_SMAA_PRESET: &str = "low | medium | high | ultra";

/// Resolve the loop-9 `[post]` cheap wins (vignette, chromatic
/// aberration, film grain, auto-exposure). Returns the four resolved
/// `Option` knob sets, in `PostSettings` field order.
///
/// Strength knobs are the switch: absent or 0.0 = `None` (off). Ranges
/// follow Bevy's docs where they exist — vignette intensity 0..=1
/// (Bevy: "0.0 (No effect) to 1.0 (Fully black corners)"); chromatic
/// aberration and film grain are 0..=1 by the same convention (a
/// strength above 1.0 has no meaning for either: CA 1.0 is already
/// streaks as wide as the screen, grain 1.0 already swings every pixel
/// by +-0.5). Auto-exposure mirrors the bloom rule: its knobs without
/// `auto_exposure = true` are a hard error. Its target must be in
/// (0, 1] (0 would be -inf in log2 space); its speed is the fraction
/// of the metered correction applied per frame, 0..=1 (see `post.rs`
/// for why it is a fraction and not Bevy's temporal stops/second).
fn resolve_post_loop9(
    dto: &PostDto,
    source: &str,
) -> Result<
    (
        Option<VignetteKnobs>,
        Option<ChromaticAberrationKnobs>,
        Option<FilmGrainKnobs>,
        Option<HalftoneKnobs>,
        Option<AutoExposureKnobs>,
    ),
    String,
> {
    let finite_unit = |key: &str, v: f32| post_finite_unit(source, key, v);
    let vignette = match dto.vignette_strength {
        Some(v) => {
            let s = finite_unit("vignette_strength", v.0)?;
            if s == 0.0 {
                None
            } else {
                Some(VignetteKnobs { strength: s, radius: None, smoothness: None, roundness: None })
            }
        }
        None => None,
    };
    // WP-G: the vignette's shape. Each knob needs the strength (the
    // switch), like the bloom knobs need `bloom = true`; radius and
    // roundness are divisors in Bevy's shader and smoothness is a pow
    // exponent (0 = no vignette at all), so all three are > 0.
    let shape = [
        ("vignette_radius", dto.vignette_radius),
        ("vignette_smoothness", dto.vignette_smoothness),
        ("vignette_roundness", dto.vignette_roundness),
    ];
    let mut resolved_shape = [None; 3];
    for (i, (key, v)) in shape.iter().enumerate() {
        let Some(v) = v else { continue };
        if vignette.is_none() {
            return Err(format!(
                "{source}: [post] {key} is set but the vignette is off; it needs `vignette_strength` > 0 (the strength is the switch)"
            ));
        }
        if !v.0.is_finite() || v.0 <= 0.0 {
            return Err(format!("{source}: [post] {key} must be finite and > 0, got {}", v.0));
        }
        resolved_shape[i] = Some(v.0);
    }
    let vignette = vignette.map(|k| VignetteKnobs {
        radius: resolved_shape[0],
        smoothness: resolved_shape[1],
        roundness: resolved_shape[2],
        ..k
    });
    let chromatic_aberration = match dto.chromatic_aberration_strength {
        Some(v) => {
            let s = finite_unit("chromatic_aberration_strength", v.0)?;
            if s == 0.0 {
                None
            } else {
                Some(ChromaticAberrationKnobs { strength: s })
            }
        }
        None => None,
    };
    let film_grain = match dto.film_grain_strength {
        Some(v) => {
            let s = finite_unit("film_grain_strength", v.0)?;
            if s == 0.0 {
                None
            } else {
                Some(FilmGrainKnobs {
                    strength: s,
                    seed: dto.film_grain_seed.unwrap_or(DEFAULT_FILM_GRAIN_SEED),
                })
            }
        }
        None => None,
    };
    // Halftone (loop 15): resolved HERE, inside `resolve_post_loop9`
    // and BEFORE the AE-off early return below — the return fires on
    // the common AE-off case (including the example scene), and a
    // team placing halftone resolution after it would silently drop
    // halftone whenever AE is off. The sub-knob check runs on "set",
    // not on "resolved", so a sub-knob with strength 0.0 still errors,
    // and it sits before the early return so it fires regardless of AE.
    let halftone_strength = match dto.halftone_strength {
        Some(v) => finite_unit("halftone_strength", v.0)?,
        None => 0.0,
    };
    if halftone_strength == 0.0 {
        if let Some(key) = [
            ("halftone_dot_size", dto.halftone_dot_size.is_some()),
            ("halftone_angle", dto.halftone_angle.is_some()),
            ("halftone_color", dto.halftone_color.is_some()),
        ]
        .iter()
        .find(|(_, set)| *set)
        .map(|(key, _)| *key)
        {
            return Err(format!(
                "{source}: {key} is set but halftone_strength is off; halftone knobs need `halftone_strength` set in [post]"
            ));
        }
    }
    let halftone = if halftone_strength == 0.0 {
        None
    } else {
        let dot_size = match dto.halftone_dot_size {
            Some(v) => {
                if v < 1 {
                    return Err(format!(
                        "{source}: halftone_dot_size must be >= 1, got {v}"
                    ));
                }
                v
            }
            None => 4,
        };
        let angle_rad = match dto.halftone_angle {
            Some(v) => {
                if !v.0.is_finite() {
                    return Err(format!(
                        "{source}: halftone_angle must be finite, got {}",
                        v.0
                    ));
                }
                // Any finite value is accepted; angles are periodic, so
                // normalize mod 180, then degrees -> radians.
                (v.0.rem_euclid(180.0)) * PI / 180.0
            }
            None => 45.0 * PI / 180.0,
        };
        let color = match dto.halftone_color {
            Some(c) => [
                c[0] as f32 / 255.0,
                c[1] as f32 / 255.0,
                c[2] as f32 / 255.0,
            ],
            None => [0.0, 0.0, 0.0],
        };
        Some(HalftoneKnobs {
            strength: halftone_strength,
            dot_size,
            angle_rad,
            color,
        })
    };
    let ae_on = dto.auto_exposure.unwrap_or(false);
    if !ae_on {
        if let Some(key) = [
            ("auto_exposure_target", dto.auto_exposure_target.is_some()),
            ("auto_exposure_speed", dto.auto_exposure_speed.is_some()),
        ]
        .iter()
        .find(|(_, set)| *set)
        .map(|(key, _)| *key)
        {
            return Err(format!(
                "{source}: {key} is set but auto_exposure is off; auto_exposure knobs need `auto_exposure = true` in [post]"
            ));
        }
        return Ok((vignette, chromatic_aberration, film_grain, halftone, None));
    }
    let target = match dto.auto_exposure_target {
        Some(v) => auto_exposure_target_check(source, v.0)?,
        None => DEFAULT_AUTO_EXPOSURE_TARGET,
    };
    let speed = match dto.auto_exposure_speed {
        Some(v) => finite_unit("auto_exposure_speed", v.0)?,
        None => DEFAULT_AUTO_EXPOSURE_SPEED,
    };
    Ok((
        vignette,
        chromatic_aberration,
        film_grain,
        halftone,
        Some(AutoExposureKnobs { target, speed }),
    ))
}

/// Resolve a `[post]` table (loop 7): tonemapping name → Bevy enum,
/// bloom knobs → `Bloom` component. Hard errors name the bad value and
/// the rule; any `bloom_*` knob without `bloom = true` is an error,
/// not silently ignored. Unset knobs take Bevy's `Bloom::NATURAL`
/// defaults (intensity 0.15, low-frequency boost 0.7, curvature 0.95,
/// high-pass 1.0, threshold 0.0, softness 0.0, energy-conserving);
/// `max_mip_dimension` / `scale` are not scene knobs (Bevy: "only tweak
/// if you are seeing visual artifacts") and always stay at NATURAL.
pub(super) fn resolve_post(dto: &PostDto, source: &str) -> Result<PostSettings, String> {
    let tonemapping = match &dto.tonemapping {
        None => Tonemapping::Linear,
        Some(name) => match tonemapping_from_name(name) {
            Some(t) => t,
            None => {
                return Err(format!(
                    "{source}: unknown tonemapping {name:?}; valid tonemappings: {VALID_TONEMAPPINGS}"
                ));
            }
        },
    };
    let bloom_on = dto.bloom.unwrap_or(false);
    // Loop 9 cheap wins: resolved before the bloom early-return so both
    // return paths below carry them.
    let (vignette, chromatic_aberration, film_grain, halftone, auto_exposure) =
        resolve_post_loop9(dto, source)?;
    // WP-B1 lens distortion: same position and reason as the loop-9
    // knobs (both return paths carry it).
    let lens_distortion = resolve_lens_distortion(dto, source)?;
    // Knobs without the switch: hard error naming the rule.
    let knob_set = [
        ("bloom_intensity", dto.bloom_intensity.is_some()),
        (
            "bloom_low_frequency_boost",
            dto.bloom_low_frequency_boost.is_some(),
        ),
        (
            "bloom_low_frequency_boost_curvature",
            dto.bloom_low_frequency_boost_curvature.is_some(),
        ),
        (
            "bloom_high_pass_frequency",
            dto.bloom_high_pass_frequency.is_some(),
        ),
        ("bloom_threshold", dto.bloom_threshold.is_some()),
        (
            "bloom_threshold_softness",
            dto.bloom_threshold_softness.is_some(),
        ),
        ("bloom_composite", dto.bloom_composite.is_some()),
        ("bloom_scale", dto.bloom_scale.is_some()),
    ];
    if !bloom_on {
        if let Some((key, _)) = knob_set.iter().find(|(_, set)| *set) {
            return Err(format!(
                "{source}: {key} is set but bloom is off; bloom knobs need `bloom = true` in [post]"
            ));
        }
        return Ok(PostSettings {
            tonemapping,
            bloom: None,
            vignette,
            chromatic_aberration,
            film_grain,
            halftone,
            auto_exposure,
            lens_distortion,
            color_grading: None,
            channel_grade: None,
        });
    }
    // Range rules follow Bevy's `Bloom` docs: intensity and
    // low-frequency boost are >= 0 with no upper bound (Additive mode
    // legitimately exceeds 1.0); curvature, high-pass frequency and
    // threshold softness have documented valid range 0..=1 (Bevy would
    // silently clamp softness, so the engine errors instead);
    // threshold is >= 0. Non-finite values are rejected everywhere.
    let finite_nonneg = |key: &str, v: f32| post_finite_nonneg(source, key, v);
    let finite_unit = |key: &str, v: f32| post_finite_unit(source, key, v);
    let natural = Bloom::NATURAL;
    let intensity = match dto.bloom_intensity {
        Some(v) => finite_nonneg("bloom_intensity", v.0)?,
        None => natural.intensity,
    };
    let low_frequency_boost = match dto.bloom_low_frequency_boost {
        Some(v) => finite_nonneg("bloom_low_frequency_boost", v.0)?,
        None => natural.low_frequency_boost,
    };
    let low_frequency_boost_curvature = match dto.bloom_low_frequency_boost_curvature
    {
        Some(v) => finite_unit("bloom_low_frequency_boost_curvature", v.0)?,
        None => natural.low_frequency_boost_curvature,
    };
    let high_pass_frequency = match dto.bloom_high_pass_frequency {
        Some(v) => finite_unit("bloom_high_pass_frequency", v.0)?,
        None => natural.high_pass_frequency,
    };
    let threshold = match dto.bloom_threshold {
        Some(v) => finite_nonneg("bloom_threshold", v.0)?,
        None => natural.prefilter.threshold,
    };
    let threshold_softness = match dto.bloom_threshold_softness {
        Some(v) => finite_unit("bloom_threshold_softness", v.0)?,
        None => natural.prefilter.threshold_softness,
    };
    let scale = match dto.bloom_scale {
        None => [natural.scale.x, natural.scale.y],
        Some([x, y]) => {
            if !(x.0.is_finite() && y.0.is_finite() && x.0 > 0.0 && y.0 > 0.0) {
                return Err(format!(
                    "{source}: [post] bloom_scale must be [x, y] with both finite and > 0, got [{}, {}]",
                    x.0, y.0
                ));
            }
            [x.0, y.0]
        }
    };
    let composite_mode = match dto.bloom_composite.as_deref() {
        None => match natural.composite_mode {
            BloomCompositeMode::EnergyConserving => BloomComposite::EnergyConserving,
            BloomCompositeMode::Additive => BloomComposite::Additive,
        },
        Some("energy-conserving") => BloomComposite::EnergyConserving,
        Some("additive") => BloomComposite::Additive,
        Some(other) => {
            return Err(format!(
                "{source}: unknown bloom_composite {other:?}; valid bloom composites: {VALID_BLOOM_COMPOSITES}"
            ));
        }
    };
    Ok(PostSettings {
        tonemapping,
        bloom: Some(BloomKnobs {
            intensity,
            low_frequency_boost,
            low_frequency_boost_curvature,
            high_pass_frequency,
            threshold,
            threshold_softness,
            composite: composite_mode,
            scale,
        }),
        vignette,
        chromatic_aberration,
        film_grain,
        halftone,
        auto_exposure,
        lens_distortion,
        color_grading: None,
        channel_grade: None,
    })
}
/// Resolve the WP-B1 `[post] lens_distortion_*` knobs into Bevy's
/// `LensDistortion` fields (`bevy_post_process::effect_stack::
/// lens_distortion`). `lens_distortion_intensity` is the switch:
/// absent or 0.0 = off, and its sub-knobs without it are a hard error
/// (the bloom / halftone rule). A non-zero intensity at or below
/// Bevy's extract threshold (|intensity| <= 1e-4: `extract_component`
/// returns `None` and the shader returns the uv unchanged) would be a
/// silent no-op, so it is a hard error. Ranges: intensity finite (no
/// documented bound; the sign picks barrel / pincushion); scale > 0
/// (Bevy divides by it); multiplier each >= 0 and not both 0 (Bevy: a
/// zero component applies no distortion along that axis); center
/// each in [0, 1] (UV space); edge curvature finite.
fn resolve_lens_distortion(dto: &PostDto, source: &str) -> Result<Option<LensDistortionKnobs>, String> {
    let intensity = match dto.lens_distortion_intensity {
        None => 0.0,
        Some(v) if v.0 == 0.0 => 0.0,
        Some(v) => lens_distortion_intensity_check(source, v.0)?,
    };
    if intensity == 0.0 {
        if let Some(key) = [
            ("lens_distortion_scale", dto.lens_distortion_scale.is_some()),
            ("lens_distortion_multiplier", dto.lens_distortion_multiplier.is_some()),
            ("lens_distortion_center", dto.lens_distortion_center.is_some()),
            ("lens_distortion_edge_curvature", dto.lens_distortion_edge_curvature.is_some()),
        ]
        .iter()
        .find(|(_, set)| *set)
        .map(|(k, _)| *k)
        {
            return Err(format!(
                "{source}: {key} is set but lens_distortion_intensity is off; lens distortion knobs need a non-zero `lens_distortion_intensity` in [post]"
            ));
        }
        return Ok(None);
    }
    let scale = match dto.lens_distortion_scale {
        None => 1.0,
        Some(v) => lens_distortion_scale_check(source, v.0)?,
    };
    let multiplier = match dto.lens_distortion_multiplier {
        None => [1.0, 1.0],
        Some(m) => {
            let m = [m[0].0, m[1].0];
            if m.iter().any(|x| !x.is_finite() || *x < 0.0) || m == [0.0, 0.0] {
                return Err(format!(
                    "{source}: lens_distortion_multiplier must be [x, y] with each finite and >= 0 and not both 0 (Bevy: a 0 component applies no distortion along that axis), got {m:?}"
                ));
            }
            m
        }
    };
    let center = match dto.lens_distortion_center {
        None => [0.5, 0.5],
        Some(c) => {
            let c = [c[0].0, c[1].0];
            if c.iter().any(|x| !x.is_finite() || !(0.0..=1.0).contains(x)) {
                return Err(format!(
                    "{source}: lens_distortion_center must be [x, y] in UV space with each in [0, 1], got {c:?}"
                ));
            }
            c
        }
    };
    let edge_curvature = match dto.lens_distortion_edge_curvature {
        None => 0.0,
        Some(v) => lens_distortion_edge_curvature_check(source, v.0)?,
    };
    Ok(Some(LensDistortionKnobs { intensity, scale, multiplier, center, edge_curvature }))
}

/// Resolve the optional `[color-grading]` table (WP-B1) into Bevy's
/// `ColorGrading` (`bevy_render::view::ColorGrading`). Absent =
/// `None` (nothing inserted). Present = on; `enabled = false` with any
/// other key is a contradiction. Unset fields take Bevy's defaults
/// (`ColorGradingGlobal::default`, `ColorGradingSection::default`).
/// Ranges, each a hard error naming the key (Bevy documents no
/// bounds; these are the domains where its formulas are defined):
/// * `exposure`, `temperature`, `tint`, section `lift`: finite; the
///   white point shifted by temperature / tint must stay a real
///   chromaticity with a positive LMS response ([`white_balance_check`]).
/// * `hue`: finite radians, normalised to [0, 2 pi) here — Bevy's
///   shader adds it to an HSV hue with a truncating `%`, so a
///   negative rotation would leave the hue range.
/// * `post_saturation`, section `saturation`, `contrast`, `gain`:
///   finite and >= 0 (a negative value inverts the colour about grey).
/// * section `gamma`: finite and > 0 (the shader raises to 1 / gamma).
/// * `midtones_range`: finite, 0 <= low < high.
pub(super) fn resolve_color_grading(
    dto: Option<ColorGradingDto>,
    source: &str,
) -> Result<(Option<ColorGrading>, Option<crate::channel_grade::DirectorChannelGrade>), String> {
    let Some(mut dto) = dto else {
        return Ok((None, None));
    };
    let channels = match dto.channels.take() {
        None => None,
        Some(c) => Some(resolve_channel_grade(c, source)?),
    };
    if dto.enabled == Some(false) {
        let any = dto.exposure.is_some()
            || dto.temperature.is_some()
            || dto.tint.is_some()
            || dto.hue.is_some()
            || dto.post_saturation.is_some()
            || dto.midtones_range.is_some()
            || dto.shadows.is_some()
            || dto.midtones.is_some()
            || dto.highlights.is_some()
            || channels.is_some();
        if any {
            return Err(format!(
                "{source}: [color-grading] enabled = false contradicts the grading keys set in the table — remove the keys, or remove `enabled = false`"
            ));
        }
        return Ok((None, None));
    }
    let mut g = ColorGrading::default();
    if let Some(v) = dto.exposure {
        g.global.exposure = grading_finite(source, "exposure", v.0)?;
    }
    if let Some(v) = dto.temperature {
        g.global.temperature = grading_finite(source, "temperature", v.0)?;
    }
    if let Some(v) = dto.tint {
        g.global.tint = grading_finite(source, "tint", v.0)?;
    }
    white_balance_check(source, g.global.temperature, g.global.tint)?;
    if let Some(v) = dto.hue {
        g.global.hue = grading_hue(source, v.0)?;
    }
    if let Some(v) = dto.post_saturation {
        g.global.post_saturation = grading_nonneg(source, "post_saturation", v.0)?;
    }
    if let Some(r) = dto.midtones_range {
        let (lo, hi) = (r[0].0, r[1].0);
        if !lo.is_finite() || !hi.is_finite() || lo < 0.0 || lo >= hi {
            return Err(format!(
                "{source}: [color-grading] midtones_range must be [low, high] with 0 <= low < high (finite scene-luminance levels; Bevy default [0.2, 0.7]), got [{lo}, {hi}]"
            ));
        }
        g.global.midtones_range = lo..hi;
    }
    for (name, sec, out) in [
        ("shadows", dto.shadows, &mut g.shadows),
        ("midtones", dto.midtones, &mut g.midtones),
        ("highlights", dto.highlights, &mut g.highlights),
    ] {
        let Some(sec) = sec else { continue };
        let key = |k: &str| format!("{name}.{k}");
        if let Some(v) = sec.saturation {
            out.saturation = grading_nonneg(source, &key("saturation"), v.0)?;
        }
        if let Some(v) = sec.contrast {
            out.contrast = grading_nonneg(source, &key("contrast"), v.0)?;
        }
        if let Some(v) = sec.gamma {
            out.gamma = grading_gamma(source, &key("gamma"), v.0)?;
        }
        if let Some(v) = sec.gain {
            out.gain = grading_nonneg(source, &key("gain"), v.0)?;
        }
        if let Some(v) = sec.lift {
            out.lift = grading_finite(source, &key("lift"), v.0)?;
        }
    }
    Ok((Some(g), channels))
}

/// WP-J2: resolve `[color-grading.channels]`. Ranges are hard errors
/// naming the key and channel; a table that leaves every value at its
/// identity would do nothing and is refused.
fn resolve_channel_grade(
    c: ChannelGradeDto,
    source: &str,
) -> Result<crate::channel_grade::DirectorChannelGrade, String> {
    let read = |key: &str, v: Option<[FlexF32; 3]>, lo: f32, hi: f32, default: f32| -> Result<[f32; 3], String> {
        let Some(v) = v else {
            return Ok([default; 3]);
        };
        let out = [v[0].0, v[1].0, v[2].0];
        for (ch, x) in ["r", "g", "b"].iter().zip(out) {
            if !x.is_finite() || x < lo || x > hi {
                return Err(format!(
                    "{source}: [color-grading.channels] {key} {ch} = {x} is out of range; valid: [{lo}, {hi}]"
                ));
            }
        }
        Ok(out)
    };
    let g = crate::channel_grade::DirectorChannelGrade {
        lift: read("lift", c.lift, -0.5, 0.5, 0.0)?,
        gamma: read("gamma", c.gamma, 0.1, 10.0, 1.0)?,
        gain: read("gain", c.gain, 0.0, 4.0, 1.0)?,
    };
    if g.lift == [0.0; 3] && g.gamma == [1.0; 3] && g.gain == [1.0; 3] {
        return Err(format!(
            "{source}: [color-grading.channels] leaves lift [0, 0, 0], gamma [1, 1, 1] and gain [1, 1, 1] at their identity, so it would do nothing — set a value or remove the table"
        ));
    }
    Ok(g)
}

/// The tonemapping-pipeline variant a `ColorGrading` selects (Bevy
/// `prepare_view_tonemapping_pipelines`: `HUE_ROTATE` when hue != 0,
/// `WHITE_BALANCE` when temperature or tint != 0,
/// `SECTIONAL_COLOR_GRADING` when any section differs from the
/// default). An animated grading knob must keep this constant over
/// the shot: a change mid-shot compiles a new pipeline, and a frame
/// rendered while it compiles skips tonemapping, which a shard
/// starting at that frame would not (its pre-roll absorbs the
/// compile).
pub fn grading_variant(g: &ColorGrading) -> (bool, bool, bool) {
    (
        g.global.hue != 0.0,
        g.global.temperature != 0.0 || g.global.tint != 0.0,
        g.all_sections().any(|s| *s != ColorGradingSection::default()),
    )
}
/// Resolve the optional `[ao]` table into the [`AoSettings`] the
/// camera spawn reads (loop 9). Absent = off (the `AoSettings`
/// default). Present without `enabled` = on — writing the table is
/// the opt-in. Hard errors name the bad value and the rule:
/// unknown `quality` lists the four levels; `radius` must be finite
/// and > 0 (Bevy's own rule: "This value must be greater than 0.0"
/// — a zero radius samples nothing and a negative one is
/// meaningless); `thickness` must be finite and >= 0 (Bevy does not
/// validate it, so the engine errors instead of passing a negative
/// thickness into the shader). No upper bound on either: a broader
/// radius / thicker object is a legitimate aesthetic choice.
/// A `[ao]` table on a `wire` scene is a hard error (same idiom as
/// `[outline]` on a non-toon scene): the wire look is unlit
/// triangle edges from `WireframePlugin`, not a material, so there
/// is no diffuse term for SSAO to occlude — the table would be
/// silently meaningless. PBR gets Bevy's SSAO natively
/// (`pbr_fragment.wesl`: `diffuse_occlusion`); toon/flat sample the
/// same SSAO texture in their own fragment shaders (see
/// `toon.wesl` / `flat.wesl`).
pub(super) fn resolve_ao(dto: Option<AoDto>, style: &str, source: &str) -> Result<AoSettings, String> {
    let Some(dto) = dto else {
        return Ok(AoSettings::default());
    };
    if style == "wire" {
        return Err(format!(
            "{source}: [ao] does not apply to style \"wire\"; the wire look is unlit triangle edges with no diffuse term for ambient occlusion to darken — remove the [ao] table or switch the scene to pbr, toon, or flat"
        ));
    }
    let enabled = dto.enabled.unwrap_or(true);
    let quality = match dto.quality.as_deref() {
        None => ScreenSpaceAmbientOcclusionQualityLevel::default(),
        Some("low") => ScreenSpaceAmbientOcclusionQualityLevel::Low,
        Some("medium") => ScreenSpaceAmbientOcclusionQualityLevel::Medium,
        Some("high") => ScreenSpaceAmbientOcclusionQualityLevel::High,
        Some("ultra") => ScreenSpaceAmbientOcclusionQualityLevel::Ultra,
        Some(other) => {
            return Err(format!(
                "{source}: [ao] quality {other:?} is unknown; valid qualities: {VALID_AO_QUALITIES}"
            ));
        }
    };
    let radius = match dto.radius.map(|f| f.0) {
        None => 0.7285,
        Some(v) => ao_radius_check(source, v)?,
    };
    let thickness = match dto.thickness.map(|f| f.0) {
        None => 0.25,
        Some(v) => ao_thickness_check(source, v)?,
    };
    Ok(AoSettings {
        enabled,
        quality,
        radius,
        thickness,
    })
}

/// Resolve the optional `[dof]` table into the [`DofSettings`] the
/// camera spawn reads (loop 10). Absent = off (the `DofSettings`
/// default). Present without `enabled` = on — writing the table is
/// the opt-in. Hard errors name the bad value and the rule: unknown
/// `mode` lists the two modes; focal distance / aperture / sensor
/// height / max circle of confusion must all be finite and > 0
/// (Bevy would divide by the aperture and sensor height and scale
/// by the focal distance, so 0 / negative / non-finite values are
/// meaningless there — the engine errors instead of passing them
/// into the shader). No upper bound on any knob: a farther focus or
/// wider blur is a legitimate aesthetic choice.
pub(super) fn resolve_dof(dto: Option<DofDto>, source: &str) -> Result<DofSettings, String> {
    let Some(dto) = dto else {
        return Ok(DofSettings::default());
    };
    let enabled = dto.enabled.unwrap_or(true);
    let mode = match dto.mode.as_deref() {
        None => DepthOfFieldMode::default(),
        Some("gaussian") => DepthOfFieldMode::Gaussian,
        Some("bokeh") => DepthOfFieldMode::Bokeh,
        Some(other) => {
            return Err(format!(
                "{source}: [dof] mode {other:?} is unknown; valid modes: {VALID_DOF_MODES}"
            ));
        }
    };
    let finite_pos = |key: &str, v: f32| dof_finite_pos(source, key, v);
    let focal_distance = match dto.focal_distance.map(|f| f.0) {
        None => 10.0,
        Some(v) => finite_pos("focal_distance", v)?,
    };
    let aperture_f_stops = match dto.aperture_f_stops.map(|f| f.0) {
        None => 1.0,
        Some(v) => finite_pos("aperture_f_stops", v)?,
    };
    let sensor_height = match dto.sensor_height.map(|f| f.0) {
        None => 0.01866,
        Some(v) => finite_pos("sensor_height", v)?,
    };
    let max_circle_of_confusion_diameter =
        match dto.max_circle_of_confusion_diameter.map(|f| f.0) {
            None => 64.0,
            Some(v) => finite_pos("max_circle_of_confusion_diameter", v)?,
        };
    let max_depth = match dto.max_depth.map(|f| f.0) {
        None => f32::INFINITY,
        Some(v) => finite_pos("max_depth", v)?,
    };
    Ok(DofSettings {
        enabled,
        mode,
        focal_distance,
        aperture_f_stops,
        sensor_height,
        max_circle_of_confusion_diameter,
        max_depth,
    })
}

/// Resolve the optional `[motion-blur]` table into the
/// [`MotionBlurSettings`] the camera spawn reads (loop 10). Absent =
/// off (the `MotionBlurSettings` default). Present without `enabled`
/// = on — writing the table is the opt-in. Hard errors name the bad
/// value and the rule: shutter angle must be finite and > 0 (0 would
/// be a zero-length exposure — no blur at all — so a present table
/// with shutter 0 would be a silent no-op; remove the table instead)
/// and samples must be >= 1 (Bevy: samples 0 is equivalent to
/// disabling, same silent-no-op trap). No upper bound on the shutter
/// angle: Bevy documents > 1 as non-physical but legitimate for
/// artistic effect, and the engine does not second-guess it.
pub(super) fn resolve_motion_blur(
    dto: Option<MotionBlurDto>,
    source: &str,
) -> Result<MotionBlurSettings, String> {
    let Some(dto) = dto else {
        return Ok(MotionBlurSettings::default());
    };
    let enabled = dto.enabled.unwrap_or(true);
    let shutter_angle = match dto.shutter_angle.map(|f| f.0) {
        None => 0.5,
        Some(v) => motion_blur_shutter_check(source, v)?,
    };
    let samples = match dto.samples {
        None => 1,
        Some(0) => {
            return Err(format!(
                "{source}: [motion-blur] samples must be >= 1 (Bevy: samples = 0 disables motion blur; remove the [motion-blur] table instead)"
            ));
        }
        Some(v) => v,
    };
    Ok(MotionBlurSettings {
        enabled,
        shutter_angle,
        samples,
    })
}

/// Resolve the optional `[aa]` table into the [`AaSettings`] the
/// camera spawn reads (loop 10). Absent = off (the `AaSettings`
/// default: nothing inserted, Bevy's default MSAA 4x). Hard errors
/// name the bad value and the rule: `msaa` must be 0 or 4 — 2x and
/// 8x are rejected, not because Bevy lacks them (`Msaa` has
/// Sample2/Sample8) but because they do not render on lavapipe:
/// the view-target texture creation fails (wgpu validation) and
/// the render exits 1 with no frame and no message (Bevy's error
/// is logged to the global logger installed once in `main()`,
/// loop 13 B3);
/// `fxaa_sensitivity` without its switch errors like the bloom
/// knobs; `smaa = true` is a hard error — SMAA is a documented
/// NO-GO on lavapipe (the three passes run with all components
/// ready and the real LUTs loaded, yet change no pixels). `smaa_preset` without `smaa = true` still errors
/// first (so a preset typo is reported as such). TAA has no key
/// here: it is a documented NO-GO (see docs/mechanisms.md, Anti-aliasing).
pub(super) fn resolve_aa(dto: Option<AaDto>, source: &str) -> Result<AaSettings, String> {
    let Some(dto) = dto else {
        return Ok(AaSettings::default());
    };
    let msaa = match dto.msaa {
        None => None,
        Some(0) => Some(Msaa::Off),
        Some(4) => Some(Msaa::Sample4),
        Some(2) | Some(8) => {
            return Err(format!(
                "{source}: [aa] msaa = {} does not render on lavapipe — the view-target texture creation fails (wgpu validation) and the render exits 1 with no frame and no message; only msaa = 0 (off) and msaa = 4 render on this driver",
                dto.msaa.unwrap()
            ));
        }
        Some(other) => {
            return Err(format!(
                "{source}: [aa] msaa must be 0 or 4 (Bevy Msaa sample counts that render on lavapipe), got {other}"
            ));
        }
    };
    let fxaa_sensitivity = match dto.fxaa_sensitivity.as_deref() {
        None => None,
        Some("low") => Some(Sensitivity::Low),
        Some("medium") => Some(Sensitivity::Medium),
        Some("high") => Some(Sensitivity::High),
        Some("ultra") => Some(Sensitivity::Ultra),
        Some("extreme") => Some(Sensitivity::Extreme),
        Some(other) => {
            return Err(format!(
                "{source}: [aa] fxaa_sensitivity must be {VALID_FXAA_SENSITIVITY}, got {other:?}"
            ));
        }
    };
    if fxaa_sensitivity.is_some() && dto.fxaa != Some(true) {
        return Err(format!(
            "{source}: [aa] fxaa_sensitivity is set but fxaa is not true — set fxaa = true or remove the knob"
        ));
    }
    let smaa_preset = match dto.smaa_preset.as_deref() {
        None => None,
        Some("low") => Some(SmaaPreset::Low),
        Some("medium") => Some(SmaaPreset::Medium),
        Some("high") => Some(SmaaPreset::High),
        Some("ultra") => Some(SmaaPreset::Ultra),
        Some(other) => {
            return Err(format!(
                "{source}: [aa] smaa_preset must be {VALID_SMAA_PRESET}, got {other:?}"
            ));
        }
    };
    if smaa_preset.is_some() && dto.smaa != Some(true) {
        return Err(format!(
            "{source}: [aa] smaa_preset is set but smaa is not true — set smaa = true or remove the knob"
        ));
    }
    // SMAA is a documented NO-GO on lavapipe (see the doc comment
    // above): the key still parses so the error can name it, but
    // `smaa = true` never builds a component.
    if dto.smaa == Some(true) {
        return Err(format!(
            "{source}: [aa] smaa = true is a documented NO-GO on lavapipe — the SMAA passes run with all components ready and the real LUTs loaded, yet change no pixels (byte-identical to no SMAA on every frame and preset); use fxaa = true or msaa = 4 instead"
        ));
    }
    let fxaa = match dto.fxaa {
        Some(true) => {
            let sensitivity = fxaa_sensitivity.unwrap_or(Sensitivity::High);
            Some(Fxaa {
                enabled: true,
                edge_threshold: sensitivity,
                edge_threshold_min: sensitivity,
            })
        }
        _ => None,
    };
    // `smaa` is always None here (the `Some(true)` arm errors above);
    // the field stays so re-enabling SMAA is a one-line change once
    // the lavapipe pass-chain issue is root-caused.
    let smaa = None;
    // WP-B1 sharpening: Bevy's contrast adaptive sharpening (CAS,
    // `bevy_anti_alias::contrast_adaptive_sharpening`), a fullscreen
    // pass after FXAA / SMAA, i.e. after tonemapping. The strength is
    // the switch (absent or 0 = off; Bevy's extract also skips 0);
    // Bevy clamps it to [0, 1], so a value above 1 is a hard error
    // instead of a silent clamp. `sharpening_denoise` without a
    // strength errors like `fxaa_sensitivity` without `fxaa`.
    let strength = match dto.sharpening_strength {
        None => 0.0,
        Some(v) if v.0 == 0.0 => 0.0,
        Some(v) => sharpening_strength_check(source, v.0)?,
    };
    if strength == 0.0 && dto.sharpening_denoise.is_some() {
        return Err(format!(
            "{source}: [aa] sharpening_denoise is set but sharpening_strength is off — set sharpening_strength in (0, 1] or remove the knob"
        ));
    }
    let cas = (strength > 0.0).then(|| ContrastAdaptiveSharpening {
        enabled: true,
        sharpening_strength: strength,
        denoise: dto.sharpening_denoise.unwrap_or(false),
    });
    Ok(AaSettings { msaa, fxaa, smaa, cas })
}

// ---------------------------------------------------------------------------
// Knob range validators. One function per rule, shared by the static
// resolvers above and by `param` tracks (`scene_file::params`), so an
// animated knob is held to exactly the static knob's range and message.
// ---------------------------------------------------------------------------

/// `[post]` strength / unit knobs: finite and in 0..=1.
pub(super) fn post_finite_unit(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(format!(
            "{source}: {key} must be finite and in 0..=1, got {v}"
        ));
    }
    Ok(v)
}

/// `[post]` bloom intensity / boost / threshold: finite and >= 0.
pub(super) fn post_finite_nonneg(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!(
            "{source}: {key} must be finite and >= 0, got {v}"
        ));
    }
    Ok(v)
}

/// `[post] auto_exposure_target`: finite and in (0, 1].
pub(super) fn auto_exposure_target_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 || v > 1.0 {
        return Err(format!(
            "{source}: auto_exposure_target must be finite and in (0, 1], got {v}"
        ));
    }
    Ok(v)
}

/// `[dof]` numeric knobs: finite and > 0.
pub(super) fn dof_finite_pos(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!(
            "{source}: [dof] {key} must be finite and > 0, got {v}"
        ));
    }
    Ok(v)
}

/// `[ao] radius`: finite and > 0.
pub(super) fn ao_radius_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!(
            "{source}: [ao] radius must be finite and > 0 (Bevy: the maximum sample distance, in view-space units), got {v}"
        ));
    }
    Ok(v)
}

/// `[ao] thickness`: finite and >= 0.
pub(super) fn ao_thickness_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!(
            "{source}: [ao] thickness must be finite and >= 0 (a constant estimated object thickness, in view-space units), got {v}"
        ));
    }
    Ok(v)
}

/// `[motion-blur] shutter_angle`: finite and > 0.
pub(super) fn motion_blur_shutter_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!(
            "{source}: [motion-blur] shutter_angle must be finite and > 0 (0 = no blur; remove the [motion-blur] table instead), got {v}"
        ));
    }
    Ok(v)
}

/// `[post] lens_distortion_intensity` (static, non-zero) and every
/// animated frame: finite, and |v| above Bevy's 1e-4 extract
/// threshold (at or below it Bevy drops the component, so a set
/// knob would silently do nothing).
pub(super) fn lens_distortion_intensity_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v.abs() <= 1e-4 {
        return Err(format!(
            "{source}: lens_distortion_intensity must be finite with |intensity| > 1e-4 (Bevy skips the effect at or below 1e-4; use 0 / remove the key for off), got {v}"
        ));
    }
    Ok(v)
}

/// `[post] lens_distortion_scale`: finite and > 0.
pub(super) fn lens_distortion_scale_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!(
            "{source}: lens_distortion_scale must be finite and > 0 (Bevy divides the distorted uv offset by it; 1.0 = no zoom), got {v}"
        ));
    }
    Ok(v)
}

/// `[post] lens_distortion_edge_curvature`: finite.
pub(super) fn lens_distortion_edge_curvature_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() {
        return Err(format!(
            "{source}: lens_distortion_edge_curvature must be finite, got {v}"
        ));
    }
    Ok(v)
}

/// `[aa] sharpening_strength` (static, non-zero) and every animated
/// frame: finite and in (0, 1] (Bevy clamps to [0, 1]; 0 skips the
/// pass).
pub(super) fn sharpening_strength_check(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 || v > 1.0 {
        return Err(format!(
            "{source}: [aa] sharpening_strength must be finite and in (0, 1] (Bevy clamps to [0, 1] and skips the pass at 0; remove the key for off), got {v}"
        ));
    }
    Ok(v)
}

/// `[color-grading]` keys with no bound: finite.
pub(super) fn grading_finite(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() {
        return Err(format!("{source}: [color-grading] {key} must be finite, got {v}"));
    }
    Ok(v)
}

/// `[color-grading]` saturation / contrast / gain / post_saturation:
/// finite and >= 0.
pub(super) fn grading_nonneg(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!(
            "{source}: [color-grading] {key} must be finite and >= 0 (1 = unchanged; a negative value would invert the colour about grey), got {v}"
        ));
    }
    Ok(v)
}

/// `[color-grading]` section gamma: finite and > 0.
pub(super) fn grading_gamma(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!(
            "{source}: [color-grading] {key} must be finite and > 0 (Bevy raises the colour to 1 / gamma; 1 = unchanged), got {v}"
        ));
    }
    Ok(v)
}

/// `[color-grading] hue`: finite radians, normalised to [0, 2 pi).
pub(super) fn grading_hue(source: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() {
        return Err(format!("{source}: [color-grading] hue must be finite radians, got {v}"));
    }
    Ok(v.rem_euclid(std::f32::consts::TAU))
}

/// `[color-grading] temperature` / `tint`: Bevy shifts the D65 white
/// point (CIE 1931 x 0.31272, y 0.32903) by (-temperature, +tint) and
/// divides by its y, then scales LMS by D65 / white point
/// (`ColorGradingUniform::from`, bevy_render `view/mod.rs`). The
/// shifted point must be a real chromaticity (x > 0, y > 0,
/// x + y < 1) with all three LMS responses > 0, or the balance matrix
/// is infinite or flips channels. The LMS formula is Bevy's own.
pub(super) fn white_balance_check(source: &str, temperature: f32, tint: f32) -> Result<(), String> {
    let (x, y) = (0.31272 - temperature, 0.32903 + tint);
    let l = 0.701634 + (-0.051461 + 0.452749 * x) / y;
    let m = 1.15856 + (0.045854 - 0.296122 * x) / y;
    let s = -0.904175 + (0.953127 - 0.955206 * x) / y;
    if !(x > 0.0 && y > 0.0 && x + y < 1.0 && l > 0.0 && m > 0.0 && s > 0.0) {
        return Err(format!(
            "{source}: [color-grading] temperature {temperature} / tint {tint} move the white point to CIE xy ({x}, {y}), which is not a valid white (it must have x > 0, y > 0, x + y < 1 and a positive LMS response; temperature shifts x by -temperature, tint shifts y by +tint from D65 (0.3127, 0.3290))"
        ));
    }
    Ok(())
}
