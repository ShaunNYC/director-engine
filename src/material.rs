//! Loop 9, Engineer C: material / texture system.
//!
//! One `[entity.material]` table per entity (see `docs/mechanisms.md`
//! §8) turns a flat-color surface into a textured one, from procedural
//! textures generated in code — no binary image files are shipped, so
//! the repo stays small and every texture is a pure function of its
//! seed.
//!
//! The pipeline, per entity material:
//!
//! 1. A deterministic value-noise fBm heightfield (256x256), a pure
//!    function of (`noise_seed`, `noise_scale`, `noise_octaves`). The
//!    lattice wraps modulo `noise_scale`, so the texture tiles
//!    seamlessly — that is why `noise_scale` is an INTEGER cell count
//!    (1..=32): a fractional scale cannot wrap a lattice exactly, and
//!    a silently rounded scale would be a knob that sometimes changes
//!    nothing.
//! 2. Three encodings of that one heightfield, generated on demand:
//!    * albedo noise — a grayscale sRGB texture that multiplies the
//!      base color (`albedo_noise` = how far the noise darkens it);
//!    * normal map — Sobel gradients of the heightfield, tangent-space
//!      (`normal_strength` scales the cell-space gradient);
//!    * metallic-roughness — G = roughness noise, B = metalness noise
//!      (Bevy's `metallic_roughness_texture` channel layout), with the
//!      unmapped channel at 1.0 so the scalar still controls it.
//! 3. Application is per style: PBR takes all three through Bevy's
//!    `StandardMaterial`; toon/flat take the albedo texture through
//!    their existing `base_color_texture` sampling ("sample then
//!    quantize" — the texture survives cel quantization exactly like a
//!    glTF texture does); wire takes nothing (a `[entity.material]`
//!    table on a wire scene is a parse-time hard error).
//!
//! Determinism: the noise is integer-hash lattice noise with
//! smoothstep interpolation — no wall clock, no unseeded randomness,
//! no trig, no platform-dependent libm calls. The same
//! (`noise_seed`, `noise_scale`, `noise_octaves`) rebuilds the same
//! bytes on every run, and textures are cached by those parameters so
//! two entities sharing them share one `Image` asset.

use bevy::prelude::*;
use bevy::asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::collections::HashMap;

/// Texture resolution: 256x256 for every generated texture. Fixed, not
/// a knob — 256 is fine enough that a noise bump reads on a 640x360
/// frame and small enough that generation is instant (65k texels).
pub const NOISE_TEXTURE_SIZE: u32 = 256;

/// Default noise cells across the texture (see `EntityMaterial`).
pub const DEFAULT_NOISE_SCALE: u32 = 4;
/// Default fBm octaves.
pub const DEFAULT_NOISE_OCTAVES: u32 = 3;

// ---------------------------------------------------------------------------
// EntityMaterial: the resolved `[entity.material]` table
// ---------------------------------------------------------------------------

/// One entity's material, resolved from its `[entity.material]` table
/// (see `scene_file::resolve_material`). `Default` is the flat-color
/// material every existing scene has: no textures, Bevy's
/// `StandardMaterial::from(Color)` scalars (roughness 0.5, metallic
/// 0.0). A scene without the table renders bit-for-bit as before —
/// `setup_scene_file` only takes the textured path when
/// `!material.is_default()`.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityMaterial {
    /// Noise seed. Same seed -> same texture, across runs and platforms.
    pub noise_seed: u64,
    /// Noise cells across the texture (1..=32). Integer: the lattice
    /// wraps modulo this count, so the texture tiles seamlessly.
    pub noise_scale: u32,
    /// fBm octaves (1..=8). More octaves = finer detail.
    pub noise_octaves: u32,
    /// Albedo-noise strength (0..=1). 0 = off (no texture). The
    /// texture texel is `1 - s + s * noise`, so 1 = full black-to-white
    /// noise, 0.5 = noise between 0.5 and 1.0 (darkens, never
    /// brightens past the base color).
    pub albedo_noise: f32,
    /// Normal-map strength (0..=4). 0 = off (no normal map, no
    /// tangents generated). Scales the cell-space heightfield gradient
    /// baked into the map; 1.0 is "as generated".
    pub normal_strength: f32,
    /// WP8: V orientation of the noise normal map. `false` (default,
    /// `noise_normal_v = "legacy"`) keeps the loop-9 encoding, whose
    /// green channel has the opposite sign of the noise height's V
    /// slope (bumps along V read as dents); `true` (`"height"`) encodes
    /// the slope of the noise height itself, the convention of
    /// `[entity.material.maps.height]` and displacement.
    pub normal_v_from_height: bool,
    /// Scalar perceptual roughness (0..=1). `None` = Bevy's default
    /// (0.5, from `StandardMaterial::from(Color)`). When a roughness
    /// map is on, the scalar MULTIPLIES the texture (Bevy's rule) —
    /// see `apply_to_standard`.
    pub roughness: Option<f32>,
    /// Noise drives the roughness (G) channel of the
    /// metallic-roughness texture.
    pub roughness_map: bool,
    /// Scalar metallic (0..=1). `None` = Bevy's default (0.0).
    pub metalness: Option<f32>,
    /// Noise drives the metalness (B) channel of the
    /// metallic-roughness texture.
    pub metalness_map: bool,
    /// Diffuse transmission (0..=1, loop 10): Bevy's
    /// `StandardMaterial::diffuse_transmission` — a second, flipped
    /// Lambertian lobe, an inexpensive translucency approximation
    /// (skin, wax, leaves). 0 = off. PBR only: the toon/flat shaders
    /// have no transmission model and ignore it.
    /// Specular transmission (0..=1): Bevy's screen-space refraction
    /// (`StandardMaterial::specular_transmission`). 0 = off (the
    /// default — the material renders in the opaque pass, exactly as
    /// before). > 0 = the material renders in Bevy's `Transmissive3d`
    /// pass and refracts the scene behind it through the transmission
    /// texture; the camera MUST carry `ScreenSpaceTransmission` for
    /// that to happen (see `scene_file::setup_scene_file` — without
    /// the component Bevy silently falls back to opaque routing, so
    /// the engine inserts it whenever any entity uses this). The
    /// base color modulates the transmitted light; the diffuse term
    /// is scaled by (1 - transmission).
    pub transmission: f32,
    /// Thickness of the volume beneath the surface, in metres
    /// (`StandardMaterial::thickness`). 0 = infinitely-thin film: the
    /// light is transmitted without distortion. > 0 = the refracted
    /// ray is propagated through this thickness (thick-lens
    /// distortion) and the attenuation below applies. Inert without
    /// `transmission > 0` or `diffuse_transmission > 0` — setting it
    /// alone is a parse-time hard error (see `resolve_material`).
    pub thickness: f32,
    /// Index of refraction (`StandardMaterial::ior`, Bevy default
    /// 1.5). Glass 1.52, water 1.33. Only meaningful with
    /// `transmission > 0` — setting it alone is a parse-time hard
    /// error. Finite and > 0.
    pub ior: f32,
    /// Color white light takes after traveling `attenuation_distance`
    /// under the surface (`StandardMaterial::attenuation_color`,
    /// sRGB). Default white = no tint. Inert without a transmission
    /// switch — setting it alone is a parse-time hard error.
    pub attenuation_color: [u8; 3],
    /// Distance over which light is absorbed toward
    /// `attenuation_color` (`StandardMaterial::attenuation_distance`).
    /// `None` = Bevy's default (infinity — no absorption). Only
    /// meaningful with `thickness > 0` and a transmission switch —
    /// setting it alone is a parse-time hard error.
    pub attenuation_distance: Option<f32>,
    pub diffuse_transmission: f32,
    /// Texture input: the resolved `[entity.material.maps]` image maps
    /// (see `crate::texture`). `None` = no image maps. Shared between
    /// an entity's instances / kit parts, so each map's texture is
    /// built once.
    pub maps: Option<std::sync::Arc<crate::texture::MaterialMaps>>,
    /// Height-driven relief: `[entity.material.parallax]` (Bevy parallax
    /// mapping from the height slot; PBR only). `None` = off.
    pub parallax: Option<crate::relief::Parallax>,
    /// Height-driven relief: `[entity.material.displacement]` (CPU mesh
    /// subdivision + displacement along normals). `None` = off.
    pub displacement: Option<crate::relief::Displacement>,
    /// WP-B2: the other `StandardMaterial` scalars (clearcoat,
    /// anisotropy, emissive, reflectance / specular tint, culling,
    /// unlit, fog). Every field `None` = Bevy's own value, untouched.
    pub standard: StandardKnobs,
}

/// How a `StandardMaterial` culls faces (`StandardMaterial::cull_mode`):
/// `Back` is Bevy's default, `None` draws both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CullMode {
    Back,
    Front,
    None,
}

impl CullMode {
    pub const VALID: &'static str = "back, front, none";

    pub fn parse(s: &str) -> Option<CullMode> {
        match s {
            "back" => Some(CullMode::Back),
            "front" => Some(CullMode::Front),
            "none" => Some(CullMode::None),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            CullMode::Back => "back",
            CullMode::Front => "front",
            CullMode::None => "none",
        }
    }

    pub fn face(self) -> Option<bevy::render::render_resource::Face> {
        use bevy::render::render_resource::Face;
        match self {
            CullMode::Back => Some(Face::Back),
            CullMode::Front => Some(Face::Front),
            CullMode::None => None,
        }
    }
}

/// WP-B2: `StandardMaterial` fields the engine exposes one to one, by
/// Bevy's own names (see `docs/mechanisms.md`, `material.standard`).
/// `None` = the key is absent and the field keeps the value Bevy (or
/// the glTF loader) gave it, so a material without any of these keys
/// is built exactly as before. Validated in
/// `scene_file::resolve_standard_knobs`; applied by [`Self::apply`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StandardKnobs {
    /// `clearcoat`, [0, 1]: strength of a second, thin specular layer
    /// on top of the base layer. Bevy default 0 (no layer).
    pub clearcoat: Option<f32>,
    /// `clearcoat_perceptual_roughness`, [0, 1]. Bevy default 0.5.
    pub clearcoat_perceptual_roughness: Option<f32>,
    /// `anisotropy_strength`, [0, 1]: stretches the specular lobe
    /// along the mesh tangent. Bevy default 0.
    pub anisotropy_strength: Option<f32>,
    /// `anisotropy_rotation`, radians about the normal, relative to
    /// the mesh tangent. Bevy default 0.
    pub anisotropy_rotation: Option<f32>,
    /// `emissive`, linear RGB radiance (Bevy's `LinearRgba`, nits).
    /// Bevy default black.
    pub emissive: Option<[f32; 3]>,
    /// `emissive_exposure_weight`, [0, 1]: how far the camera exposure
    /// scales the emission. Bevy default 0.
    pub emissive_exposure_weight: Option<f32>,
    /// `reflectance`, [0, 1]: dielectric specular intensity (0.5 = 4 %).
    pub reflectance: Option<f32>,
    /// `specular_tint`, sRGB: colour of the dielectric specular.
    pub specular_tint: Option<[u8; 3]>,
    /// `double_sided`: flip the normal on back faces when lighting.
    pub double_sided: Option<bool>,
    /// `cull_mode`.
    pub cull_mode: Option<CullMode>,
    /// `unlit`: output the base colour only.
    pub unlit: Option<bool>,
    /// `fog_enabled`: distance fog applies to this material.
    pub fog_enabled: Option<bool>,
    /// WP-B4: `alpha_mode` (Bevy's `AlphaMode`, `bevy_material`
    /// `alpha.rs`). `None` = Bevy's default, `Opaque`.
    pub alpha_mode: Option<AlphaModeKnob>,
    /// WP-B4: `alpha`, [0, 1]: the alpha of `base_color` (the entity
    /// `color` is RGB). Needs a non-opaque `alpha_mode`.
    pub alpha: Option<f32>,
    /// WP-B4: `depth_bias` (`StandardMaterial::depth_bias`): added to
    /// the sort distance of the transparent / transmissive phases and,
    /// truncated to an integer, to the pipeline's constant depth bias.
    pub depth_bias: Option<f32>,
}

/// WP-B4: Bevy's `AlphaMode` variants, by TOML name. `Mask` carries
/// its cutoff (`alpha_cutoff`, default 0.5 like Bevy's glTF loader).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AlphaModeKnob {
    Opaque,
    Mask(f32),
    Blend,
    Premultiplied,
    AlphaToCoverage,
    Add,
    Multiply,
}

impl AlphaModeKnob {
    pub const VALID: &'static str =
        "opaque, mask, blend, premultiplied, alpha_to_coverage, add, multiply";

    /// Parse a TOML name (`Mask` gets the cutoff later).
    pub fn parse(s: &str) -> Option<AlphaModeKnob> {
        Some(match s {
            "opaque" => AlphaModeKnob::Opaque,
            "mask" => AlphaModeKnob::Mask(0.5),
            "blend" => AlphaModeKnob::Blend,
            "premultiplied" => AlphaModeKnob::Premultiplied,
            "alpha_to_coverage" => AlphaModeKnob::AlphaToCoverage,
            "add" => AlphaModeKnob::Add,
            "multiply" => AlphaModeKnob::Multiply,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            AlphaModeKnob::Opaque => "opaque",
            AlphaModeKnob::Mask(_) => "mask",
            AlphaModeKnob::Blend => "blend",
            AlphaModeKnob::Premultiplied => "premultiplied",
            AlphaModeKnob::AlphaToCoverage => "alpha_to_coverage",
            AlphaModeKnob::Add => "add",
            AlphaModeKnob::Multiply => "multiply",
        }
    }

    pub fn bevy(self) -> bevy_material::AlphaMode {
        use bevy_material::AlphaMode;
        match self {
            AlphaModeKnob::Opaque => AlphaMode::Opaque,
            AlphaModeKnob::Mask(c) => AlphaMode::Mask(c),
            AlphaModeKnob::Blend => AlphaMode::Blend,
            AlphaModeKnob::Premultiplied => AlphaMode::Premultiplied,
            AlphaModeKnob::AlphaToCoverage => AlphaMode::AlphaToCoverage,
            AlphaModeKnob::Add => AlphaMode::Add,
            AlphaModeKnob::Multiply => AlphaMode::Multiply,
        }
    }

    /// The material reads its alpha (anything but `Opaque`).
    pub fn reads_alpha(self) -> bool {
        self != AlphaModeKnob::Opaque
    }

    /// Bevy's order-independent transparency takes the fragment
    /// (`bevy_pbr` `material.rs` specialize: Blend, Premultiplied, Add).
    pub fn takes_part_in_oit(self) -> bool {
        matches!(self, AlphaModeKnob::Blend | AlphaModeKnob::Premultiplied | AlphaModeKnob::Add)
    }
}

impl StandardKnobs {
    /// WP-I1: `self` with every key `over` sets replaced by `over`'s.
    pub fn overlay(&self, over: &StandardKnobs) -> StandardKnobs {
        StandardKnobs {
            clearcoat: over.clearcoat.or(self.clearcoat),
            clearcoat_perceptual_roughness: over
                .clearcoat_perceptual_roughness
                .or(self.clearcoat_perceptual_roughness),
            anisotropy_strength: over.anisotropy_strength.or(self.anisotropy_strength),
            anisotropy_rotation: over.anisotropy_rotation.or(self.anisotropy_rotation),
            emissive: over.emissive.or(self.emissive),
            emissive_exposure_weight: over.emissive_exposure_weight.or(self.emissive_exposure_weight),
            reflectance: over.reflectance.or(self.reflectance),
            specular_tint: over.specular_tint.or(self.specular_tint),
            double_sided: over.double_sided.or(self.double_sided),
            cull_mode: over.cull_mode.or(self.cull_mode),
            unlit: over.unlit.or(self.unlit),
            fog_enabled: over.fog_enabled.or(self.fog_enabled),
            alpha_mode: over.alpha_mode.or(self.alpha_mode),
            alpha: over.alpha.or(self.alpha),
            depth_bias: over.depth_bias.or(self.depth_bias),
        }
    }

    /// No key set.
    pub fn is_empty(&self) -> bool {
        *self == StandardKnobs::default()
    }

    /// `unlit = true` was set.
    pub fn is_unlit(&self) -> bool {
        self.unlit == Some(true)
    }

    /// A clearcoat layer is on (`clearcoat > 0`).
    pub fn clearcoat_on(&self) -> bool {
        self.clearcoat.is_some_and(|c| c > 0.0)
    }

    /// Anisotropy is on: the mesh needs tangents.
    pub fn anisotropy_on(&self) -> bool {
        self.anisotropy_strength.is_some_and(|a| a > 0.0)
    }

    /// WP-B4: the alpha mode, `Opaque` when unset.
    pub fn alpha_mode_or_opaque(&self) -> AlphaModeKnob {
        self.alpha_mode.unwrap_or(AlphaModeKnob::Opaque)
    }

    /// JSON of the set fields for MCP `describe_scene` (null when none
    /// is set). Reporting only; used by `mcp.rs`, which only the
    /// native binary compiles.
    #[allow(dead_code)]
    pub fn describe(&self) -> serde_json::Value {
        if self.is_empty() {
            return serde_json::Value::Null;
        }
        let mut j = serde_json::Map::new();
        let mut put = |k: &str, v: serde_json::Value| {
            j.insert(k.to_string(), v);
        };
        if let Some(v) = self.clearcoat {
            put("clearcoat", v.into());
        }
        if let Some(v) = self.clearcoat_perceptual_roughness {
            put("clearcoat_perceptual_roughness", v.into());
        }
        if let Some(v) = self.anisotropy_strength {
            put("anisotropy_strength", v.into());
        }
        if let Some(v) = self.anisotropy_rotation {
            put("anisotropy_rotation", v.into());
        }
        if let Some(v) = self.emissive {
            put("emissive", serde_json::json!(v));
        }
        if let Some(v) = self.emissive_exposure_weight {
            put("emissive_exposure_weight", v.into());
        }
        if let Some(v) = self.reflectance {
            put("reflectance", v.into());
        }
        if let Some(v) = self.specular_tint {
            put("specular_tint", serde_json::json!(v));
        }
        if let Some(v) = self.double_sided {
            put("double_sided", v.into());
        }
        if let Some(v) = self.cull_mode {
            put("cull_mode", v.name().into());
        }
        if let Some(v) = self.unlit {
            put("unlit", v.into());
        }
        if let Some(v) = self.fog_enabled {
            put("fog_enabled", v.into());
        }
        if let Some(v) = self.alpha_mode {
            put("alpha_mode", v.name().into());
            if let AlphaModeKnob::Mask(c) = v {
                put("alpha_cutoff", c.into());
            }
        }
        if let Some(v) = self.alpha {
            put("alpha", v.into());
        }
        if let Some(v) = self.depth_bias {
            put("depth_bias", v.into());
        }
        serde_json::Value::Object(j)
    }

    /// Write every set field into `std`. Absent fields are left alone.
    pub fn apply(&self, std: &mut StandardMaterial) {
        if let Some(v) = self.clearcoat {
            std.clearcoat = v;
        }
        if let Some(v) = self.clearcoat_perceptual_roughness {
            std.clearcoat_perceptual_roughness = v;
        }
        if let Some(v) = self.anisotropy_strength {
            std.anisotropy_strength = v;
        }
        if let Some(v) = self.anisotropy_rotation {
            std.anisotropy_rotation = v;
        }
        if let Some([r, g, b]) = self.emissive {
            std.emissive = LinearRgba::rgb(r, g, b);
        }
        if let Some(v) = self.emissive_exposure_weight {
            std.emissive_exposure_weight = v;
        }
        if let Some(v) = self.reflectance {
            std.reflectance = v;
        }
        if let Some([r, g, b]) = self.specular_tint {
            std.specular_tint = Color::srgb_u8(r, g, b);
        }
        if let Some(v) = self.double_sided {
            std.double_sided = v;
        }
        if let Some(c) = self.cull_mode {
            std.cull_mode = c.face();
        }
        if let Some(v) = self.unlit {
            std.unlit = v;
        }
        if let Some(v) = self.fog_enabled {
            std.fog_enabled = v;
        }
        if let Some(v) = self.alpha_mode {
            std.alpha_mode = v.bevy();
        }
        if let Some(a) = self.alpha {
            std.base_color.set_alpha(a);
        }
        if let Some(v) = self.depth_bias {
            std.depth_bias = v;
        }
    }
}

/// WP-I1: the `StandardMaterial` factors a glTF model's
/// `[entity.material]` may override. Bevy multiplies `base_color` by the
/// base-colour texture and `perceptual_roughness` / `metallic` by the
/// metallic-roughness texture's G / B channels (`bevy_pbr`
/// `pbr_fragment.wesl`, `pbr_input_from_standard_material`), so with the
/// file's texture kept these are FACTORS on the texture; the `drop_*`
/// switches remove the texture so the factor is the flat value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FactorOverride {
    /// `base_color`, sRGB: the base colour factor (alpha kept).
    pub base_color: Option<[u8; 3]>,
    /// `roughness`, [0, 1]: `perceptual_roughness`.
    pub roughness: Option<f32>,
    /// `metalness`, [0, 1]: `metallic`.
    pub metalness: Option<f32>,
    /// `base_color_texture = "drop"`.
    pub drop_base_color_texture: Option<bool>,
    /// `metallic_roughness_texture = "drop"`.
    pub drop_metallic_roughness_texture: Option<bool>,
}

impl FactorOverride {
    pub fn is_empty(&self) -> bool {
        *self == FactorOverride::default()
    }

    /// `self`, with every field `over` sets replaced by `over`'s value.
    pub fn overlay(&self, over: &FactorOverride) -> FactorOverride {
        FactorOverride {
            base_color: over.base_color.or(self.base_color),
            roughness: over.roughness.or(self.roughness),
            metalness: over.metalness.or(self.metalness),
            drop_base_color_texture: over.drop_base_color_texture.or(self.drop_base_color_texture),
            drop_metallic_roughness_texture: over
                .drop_metallic_roughness_texture
                .or(self.drop_metallic_roughness_texture),
        }
    }

    pub fn apply(&self, std: &mut StandardMaterial) {
        if let Some([r, g, b]) = self.base_color {
            let a = std.base_color.alpha();
            std.base_color = Color::srgb_u8(r, g, b).with_alpha(a);
        }
        if let Some(v) = self.roughness {
            std.perceptual_roughness = v;
        }
        if let Some(v) = self.metalness {
            std.metallic = v;
        }
        if self.drop_base_color_texture == Some(true) {
            std.base_color_texture = None;
        }
        if self.drop_metallic_roughness_texture == Some(true) {
            std.metallic_roughness_texture = None;
        }
    }

    fn describe_into(&self, j: &mut serde_json::Map<String, serde_json::Value>) {
        if let Some(v) = self.base_color {
            j.insert("base_color".into(), serde_json::json!(v));
        }
        if let Some(v) = self.roughness {
            j.insert("roughness".into(), v.into());
        }
        if let Some(v) = self.metalness {
            j.insert("metalness".into(), v.into());
        }
        if let Some(v) = self.drop_base_color_texture {
            j.insert("base_color_texture".into(), if v { "drop" } else { "keep" }.into());
        }
        if let Some(v) = self.drop_metallic_roughness_texture {
            j.insert("metallic_roughness_texture".into(), if v { "drop" } else { "keep" }.into());
        }
    }
}

/// WP-I1: the overrides of one glTF material (or of every material).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialOverride {
    pub knobs: StandardKnobs,
    pub factors: FactorOverride,
}

impl MaterialOverride {
    pub fn is_empty(&self) -> bool {
        self.knobs.is_empty() && self.factors.is_empty()
    }

    /// `self` with `over`'s set keys taking precedence.
    pub fn overlay(&self, over: &MaterialOverride) -> MaterialOverride {
        MaterialOverride { knobs: self.knobs.overlay(&over.knobs), factors: self.factors.overlay(&over.factors) }
    }

    /// JSON of the set keys (reporting only, `describe_scene`).
    #[allow(dead_code)]
    pub fn describe(&self) -> serde_json::Value {
        let mut j = match self.knobs.describe() {
            serde_json::Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        self.factors.describe_into(&mut j);
        serde_json::Value::Object(j)
    }
}

/// WP-B2 / WP-I1: `[entity.material]` on a glTF model. `all` applies to
/// every material of the model; `per_material` entries (glTF material
/// index, overrides) are laid over `all` for that material, their keys
/// winning. `animated` = a `param` track writes the model's colour /
/// roughness / metalness, so the materials are copied even when no
/// static key is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelOverrides {
    pub all: MaterialOverride,
    pub per_material: Vec<(usize, MaterialOverride)>,
    pub animated: bool,
}

impl ModelOverrides {
    /// No key set and no track: the loader's materials are used as is.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.per_material.is_empty() && !self.animated
    }

    /// The overrides of the material with glTF index `index` (`None` =
    /// the glTF default material, which only `all` reaches).
    pub fn for_material(&self, index: Option<usize>) -> MaterialOverride {
        match index.and_then(|i| self.per_material.iter().find(|(j, _)| *j == i)) {
            Some((_, m)) => self.all.overlay(m),
            None => self.all.clone(),
        }
    }

    /// Write the overrides of material `index` into `std`.
    pub fn apply(&self, index: Option<usize>, std: &mut StandardMaterial) {
        let m = self.for_material(index);
        m.knobs.apply(std);
        m.factors.apply(std);
    }

    /// Some static key (in `all` or any `per_material` entry) passes
    /// `pred`.
    pub fn any_factor(&self, pred: impl Fn(&FactorOverride) -> bool) -> bool {
        pred(&self.all.factors) || self.per_material.iter().any(|(_, m)| pred(&m.factors))
    }
}

/// The first `StandardKnobs` key that is set, by its TOML name (for
/// "only applies to style pbr" errors).
pub fn first_standard_key(k: &StandardKnobs) -> Option<&'static str> {
    [
        (k.clearcoat.is_some(), "clearcoat"),
        (k.clearcoat_perceptual_roughness.is_some(), "clearcoat_perceptual_roughness"),
        (k.anisotropy_strength.is_some(), "anisotropy_strength"),
        (k.anisotropy_rotation.is_some(), "anisotropy_rotation"),
        (k.emissive.is_some(), "emissive"),
        (k.emissive_exposure_weight.is_some(), "emissive_exposure_weight"),
        (k.reflectance.is_some(), "reflectance"),
        (k.specular_tint.is_some(), "specular_tint"),
        (k.double_sided.is_some(), "double_sided"),
        (k.cull_mode.is_some(), "cull_mode"),
        (k.unlit.is_some(), "unlit"),
        (k.fog_enabled.is_some(), "fog_enabled"),
        (k.alpha_mode.is_some(), "alpha_mode"),
        (k.alpha.is_some(), "alpha"),
        (k.depth_bias.is_some(), "depth_bias"),
    ]
    .into_iter()
    .find(|(set, _)| *set)
    .map(|(_, name)| name)
}

impl Default for EntityMaterial {
    fn default() -> Self {
        EntityMaterial {
            noise_seed: 0,
            noise_scale: DEFAULT_NOISE_SCALE,
            noise_octaves: DEFAULT_NOISE_OCTAVES,
            albedo_noise: 0.0,
            normal_strength: 0.0,
            normal_v_from_height: false,
            roughness: None,
            roughness_map: false,
            metalness: None,
            metalness_map: false,
            transmission: 0.0,
            thickness: 0.0,
            ior: 1.5,
            attenuation_color: [255, 255, 255],
            attenuation_distance: None,
            diffuse_transmission: 0.0,
            maps: None,
            parallax: None,
            displacement: None,
            standard: StandardKnobs::default(),
        }
    }
}

impl EntityMaterial {
    /// True when the table is absent or sets nothing: the flat-color
    /// path, bit-identical to before this system existed. The seed /
    /// scale / octaves alone do not count — they only matter when a
    /// map is on (a seed with no map is inert, not a material).
    /// Thickness / ior / attenuation alone do not count either: they
    /// are inert without a transmission switch (and `resolve_material`
    /// hard-errors them when the switch is off, so a resolved
    /// non-default material never carries a lone thickness/ior).
    pub fn is_default(&self) -> bool {
        self.albedo_noise == 0.0
            && self.normal_strength == 0.0
            && self.roughness.is_none()
            && !self.roughness_map
            && self.metalness.is_none()
            && !self.metalness_map
            && self.transmission == 0.0
            && self.diffuse_transmission == 0.0
            && self.maps.is_none()
            && self.standard.is_empty()
    }

    /// Specular transmission wanted: the material must render in
    /// Bevy's `Transmissive3d` pass, which only happens when the
    /// camera carries `ScreenSpaceTransmission` (see `setup_scene_file`).
    pub fn needs_transmission_pass(&self) -> bool {
        self.transmission > 0.0
    }

    /// Albedo-noise texture wanted.
    pub fn needs_albedo_texture(&self) -> bool {
        self.albedo_noise > 0.0
    }

    /// Normal map wanted (also the signal to generate mesh tangents).
    pub fn needs_normal_map(&self) -> bool {
        self.normal_strength > 0.0
            || self.maps.as_ref().is_some_and(|m| m.produces_normal())
    }

    /// WP-B2: the clearcoat layer is on: `clearcoat > 0`, or a clearcoat
    /// map with the scalar unset (it then becomes 1.0, see
    /// `apply_to_standard`).
    pub fn clearcoat_layer_on(&self) -> bool {
        self.standard.clearcoat_on()
            || (self.standard.clearcoat.is_none()
                && self
                    .maps
                    .as_ref()
                    .is_some_and(|m| m.has(crate::texture::MapSlot::Clearcoat)))
    }

    /// Mesh tangents wanted: a normal map, or anisotropy (WP-B2: Bevy
    /// stretches the lobe along the tangent and skips anisotropy on a
    /// mesh without `VERTEX_TANGENTS`).
    pub fn needs_tangents(&self) -> bool {
        self.needs_normal_map()
            || self.standard.anisotropy_on()
            || self
                .maps
                .as_ref()
                .is_some_and(|m| m.has(crate::texture::MapSlot::ClearcoatNormal))
    }

    /// Metallic-roughness texture wanted (either map on).
    pub fn needs_metallic_roughness_texture(&self) -> bool {
        self.roughness_map || self.metalness_map
    }

    /// Any texture at all (albedo, normal, or metallic-roughness).
    pub fn uses_textures(&self) -> bool {
        self.needs_albedo_texture()
            || self.needs_normal_map()
            || self.needs_metallic_roughness_texture()
            || self.maps.is_some()
    }

    /// Apply this material to a PBR `StandardMaterial` built from the
    /// entity's color (`StandardMaterial::from(Color)` — roughness 0.5,
    /// metallic 0.0). Textures come from `textures_for` below.
    ///
    /// The scalar/map interaction follows Bevy's rule: the
    /// metallic-roughness texture MULTIPLIES the scalar. So when a map
    /// is on and the author did NOT set the scalar, the scalar is
    /// reset to 1.0 first — otherwise the default 0.5 roughness /
    /// 0.0 metallic would halve / zero the texture (metalness 0.0
    /// would make a metalness map render as all-dielectric, a silent
    /// no-op). When the author DID set the scalar, it multiplies the
    /// texture, as documented.
    pub fn apply_to_standard(
        &self,
        std: &mut StandardMaterial,
        textures: &MaterialTextures,
    ) {
        if let Some(tex) = &textures.albedo {
            std.base_color_texture = Some(tex.clone());
        }
        if let Some(tex) = &textures.normal {
            std.normal_map_texture = Some(tex.clone());
        }
        if let Some(tex) = &textures.metallic_roughness {
            std.metallic_roughness_texture = Some(tex.clone());
            if self.roughness_map && self.roughness.is_none() {
                std.perceptual_roughness = 1.0;
            }
            if self.metalness_map && self.metalness.is_none() {
                std.metallic = 1.0;
            }
        }
        // Texture input (`[entity.material.maps]`): the same
        // scalar/map rule for file-backed roughness / metallic maps
        // (an unset scalar becomes 1.0 so the map is not halved /
        // zeroed), plus emissive, occlusion and the material's single
        // UV placement. Absent maps leave every field untouched.
        if let Some(maps) = &self.maps {
            use crate::texture::MapSlot;
            if maps.has(MapSlot::Roughness) && self.roughness.is_none() {
                std.perceptual_roughness = 1.0;
            }
            if maps.has(MapSlot::Metallic) && self.metalness.is_none() {
                std.metallic = 1.0;
            }
            if let Some(tex) = &textures.emissive {
                std.emissive_texture = Some(tex.clone());
                let s = maps.get(MapSlot::Emissive).map(|m| m.strength).unwrap_or(1.0);
                std.emissive = LinearRgba::rgb(s, s, s);
            }
            if let Some(tex) = &textures.occlusion {
                std.occlusion_texture = Some(tex.clone());
            }
            // Parallax: Bevy's depth map is the inverted height, its
            // depth scale the height map's strength (both "relief
            // depth relative to one texture repeat").
            if let (Some(p), Some(tex)) = (&self.parallax, &textures.depth) {
                std.depth_map = Some(tex.clone());
                std.parallax_depth_scale =
                    maps.get(MapSlot::Height).map(|m| m.strength).unwrap_or(0.0);
                std.parallax_mapping_method = p.bevy_method();
                std.max_parallax_layer_count = p.layers as f32;
            }
            // WP-B2: clearcoat maps. Same scalar/map rule as roughness:
            // the texture multiplies the scalar, so an unset scalar
            // becomes 1.0 (Bevy's clearcoat default 0 would switch the
            // layer off; its roughness default 0.5 would halve the map).
            if let Some(tex) = &textures.clearcoat {
                std.clearcoat_texture = Some(tex.clone());
                if self.standard.clearcoat.is_none() {
                    std.clearcoat = 1.0;
                }
            }
            if let Some(tex) = &textures.clearcoat_roughness {
                std.clearcoat_roughness_texture = Some(tex.clone());
                if self.standard.clearcoat_perceptual_roughness.is_none() {
                    std.clearcoat_perceptual_roughness = 1.0;
                }
            }
            if let Some(tex) = &textures.clearcoat_normal {
                std.clearcoat_normal_texture = Some(tex.clone());
            }
            let uv = maps.uv();
            if !uv.is_identity() {
                std.uv_transform = uv.affine();
            }
        }
        if let Some(r) = self.roughness {
            std.perceptual_roughness = r;
        }
        if let Some(m) = self.metalness {
            std.metallic = m;
        }
        // Diffuse transmission (loop 10): the flipped-Lambertian
        // translucency lobe. `StandardMaterial`'s own default is 0.0,
        // so assigning unconditionally is identical to assigning only
        // when set — one write path, no special case.
        // Transparency / refraction (loop 10): Bevy's screen-space
        // transmission. `specular_transmission > 0` routes the material
        // to the `Transmissive3d` pass (the camera component is the
        // engine's job — see `setup_scene_file`); `thickness` /
        // `ior` / attenuation shape the refraction; `diffuse_transmission`
        // is an opaque-pass translucency term. Defaults are Bevy's own
        // (ior 1.5, attenuation distance infinity, attenuation white),
        // so setting only `transmission` is a complete glass knob.
        std.specular_transmission = self.transmission;
        std.thickness = self.thickness;
        std.ior = self.ior;
        std.attenuation_color = Color::srgb_u8(
            self.attenuation_color[0],
            self.attenuation_color[1],
            self.attenuation_color[2],
        );
        if let Some(d) = self.attenuation_distance {
            std.attenuation_distance = d;
        }
        std.diffuse_transmission = self.diffuse_transmission;
        // WP-B2: the remaining StandardMaterial scalars, each written
        // only when its key is present (absent = Bevy's value).
        self.standard.apply(std);
    }
}

// ---------------------------------------------------------------------------
// Deterministic value-noise fBm (integer hash lattice, no RNG crate)
// ---------------------------------------------------------------------------

/// SplitMix64 finalizer: maps one u64 to a well-mixed u64. The same
/// mixing the scatter placement uses (`scene_file::splitmix64`) — kept
/// local here so this module stands alone.
fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Lattice value at integer lattice point (`ix`, `iy`) for `seed`, in
/// [0, 1). Pure integer math: the same inputs give the same bits on
/// every run and every platform.
fn lattice(ix: i32, iy: i32, seed: u64) -> f32 {
    let h = mix64(
        seed ^ (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (iy as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9),
    );
    (h >> 40) as f32 / 16_777_216.0
}

/// Smoothstep interpolation weight, the standard `t*t*(3-2t)`.
fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise at (`x`, `y`) in lattice-cell coordinates, with the
/// lattice wrapped modulo `period` cells — so `noise(x + period, y) ==
/// noise(x, y)` exactly, and the texture tiles seamlessly. `period`
/// must be >= 1.
fn value_noise(x: f32, y: f32, seed: u64, period: i32) -> f32 {
    let ix0 = x.floor() as i32;
    let iy0 = y.floor() as i32;
    let fx = x - ix0 as f32;
    let fy = y - iy0 as f32;
    // Wrap lattice indices so the field is periodic with `period`.
    let wrap = |i: i32| -> i32 { ((i % period) + period) % period };
    let v00 = lattice(wrap(ix0), wrap(iy0), seed);
    let v10 = lattice(wrap(ix0 + 1), wrap(iy0), seed);
    let v01 = lattice(wrap(ix0), wrap(iy0 + 1), seed);
    let v11 = lattice(wrap(ix0 + 1), wrap(iy0 + 1), seed);
    let sx = smooth(fx);
    let sy = smooth(fy);
    let a = v00 + (v10 - v00) * sx;
    let b = v01 + (v11 - v01) * sx;
    a + (b - a) * sy
}

/// Fractal Brownian motion: `octaves` octaves of value noise, frequency
/// doubling and amplitude halving per octave, normalized to [0, 1].
/// Octave `k` uses lattice period `period * 2^k`, so every octave tiles
/// too. Pure f32 arithmetic on integer-hash inputs: deterministic.
fn fbm(x: f32, y: f32, seed: u64, period: i32, octaves: u32) -> f32 {
    let mut sum = 0.0f32;
    let mut amp = 0.5f32;
    let mut amp_sum = 0.0f32;
    let mut freq = 1.0f32;
    let mut p = period;
    for k in 0..octaves {
        // A fresh seed stream per octave (else every octave would be
        // the same field at a different frequency — the low octaves
        // would correlate visibly).
        let octave_seed = seed ^ (k as u64).wrapping_mul(0xA24B_AED4_963E_E407);
        sum += amp * value_noise(x * freq, y * freq, octave_seed, p);
        amp_sum += amp;
        amp *= 0.5;
        freq *= 2.0;
        p *= 2;
    }
    sum / amp_sum
}

/// Sample the fBm field directly at (`x`, `y`) in lattice-cell
/// coordinates (loop 10): the same field `heightfield` tabulates, for
/// callers that need a height at an arbitrary point instead of a whole
/// texture — the heightmap terrain samples it per vertex, the sky dome
/// samples it per texel for clouds. `scale` is the lattice period in
/// cells (the field tiles with that period); `octaves` as in
/// [`heightfield`]. Returns [0, 1]. Pure function of the inputs, same
/// bits on every run and platform.
pub fn fbm_value(x: f32, y: f32, seed: u64, scale: u32, octaves: u32) -> f32 {
    fbm(x, y, seed, scale.max(1) as i32, octaves)
}

/// The noise heightfield: `NOISE_TEXTURE_SIZE` x `NOISE_TEXTURE_SIZE`
/// fBm values in [0, 1], row-major, row `j` = v, column `i` = u. The
/// field spans `scale` cells across the texture, so cell size in texels
/// is `SIZE / scale`.
fn heightfield(seed: u64, scale: u32, octaves: u32) -> Vec<f32> {
    let n = NOISE_TEXTURE_SIZE as usize;
    let period = scale.max(1) as i32;
    let mut h = vec![0.0f32; n * n];
    for j in 0..n {
        for i in 0..n {
            let x = i as f32 / n as f32 * period as f32;
            let y = j as f32 / n as f32 * period as f32;
            h[j * n + i] = fbm(x, y, seed, period, octaves);
        }
    }
    h
}

// ---------------------------------------------------------------------------
// Texture encodings (one heightfield -> three Bevy Images)
// ----------------------------------------------------------------}

/// Albedo-noise texture: grayscale sRGB, texel `1 - s + s * noise`
/// (s = `albedo_noise`). Multiplies the base color in the shader, so
/// it darkens the surface variably and never brightens past the base
/// color. sRGB format: the sample is converted to linear exactly like
/// a base-color texture from a file.
fn albedo_image(h: &[f32], strength: f32) -> Image {
    let n = NOISE_TEXTURE_SIZE as usize;
    let mut data = vec![0u8; n * n * 4];
    for (px, &v) in h.iter().enumerate() {
        let g = ((1.0 - strength + strength * v).clamp(0.0, 1.0) * 255.0).round() as u8;
        data[px * 4] = g;
        data[px * 4 + 1] = g;
        data[px * 4 + 2] = g;
        data[px * 4 + 3] = 255;
    }
    Image::new(
        Extent3d {
            width: NOISE_TEXTURE_SIZE,
            height: NOISE_TEXTURE_SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// Normal map: Sobel-style central differences of the heightfield,
/// wrapped (the field tiles, so the gradient wraps too). The gradient
/// is measured in CELL space — `g = 0.5 * (SIZE / scale)` converts a
/// per-texel difference to a per-cell slope — so `normal_strength`
/// 1.0 is "as generated" regardless of the cell count. The encoded
/// normal is `normalize(-gx*s, -gy*s, 1)`. Linear format: normal maps
/// are data, not color.
///
/// WP8: that green channel is wrong-signed. Bevy reads normal maps in
/// the glTF/OpenGL convention (green = +bitangent = up in the image =
/// -v), so a height rising toward +v must put +dh/dv in green (as
/// `texture::normal_from_heights` does). Measured: a plane lit along V
/// with this map anti-correlates with the displaced noise height
/// (r = -0.71) while the height-map bump correlates (r = +0.77); lit
/// along U both correlate (+0.80). `v_from_height = true`
/// (`noise_normal_v = "height"`) writes `normalize(-gx*s, +gy*s, 1)`;
/// the default keeps the old map so existing scenes are unchanged.
fn normal_image(h: &[f32], scale: u32, strength: f32, v_from_height: bool) -> Image {
    let n = NOISE_TEXTURE_SIZE as usize;
    let wrap = |i: isize| -> usize { ((i % n as isize) + n as isize) as usize % n };
    // Per-texel central difference -> per-cell slope.
    let g = 0.5 * (n as f32 / scale.max(1) as f32);
    let mut data = vec![0u8; n * n * 4];
    for j in 0..n {
        for i in 0..n {
            let gx = (h[j * n + wrap(i as isize + 1)] - h[j * n + wrap(i as isize - 1)]) * g;
            let gy = (h[wrap(j as isize + 1) * n + i] - h[wrap(j as isize - 1) * n + i]) * g;
            let (nx, ny, nz) = {
                let x = -gx * strength;
                let y = if v_from_height { gy * strength } else { -gy * strength };
                let len = (x * x + y * y + 1.0).sqrt();
                (x / len, y / len, 1.0 / len)
            };
            let px = j * n + i;
            data[px * 4] = ((nx * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
            data[px * 4 + 1] = ((ny * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
            data[px * 4 + 2] = ((nz * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
            data[px * 4 + 3] = 255;
        }
    }
    Image::new(
        Extent3d {
            width: NOISE_TEXTURE_SIZE,
            height: NOISE_TEXTURE_SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// Metallic-roughness texture (Bevy's channel layout: G = roughness,
/// B = metalness; R unused, A opaque). A mapped channel is the noise
/// itself — roughness remapped to [0.05, 0.95] (a roughness of exactly
/// 0 or 1 is a degenerate mirror / Lambert limit; the noise never
/// lands on it), metalness to [0, 1]. An UNMAPPED channel is 1.0, the
/// pass-through: the scalar then controls that channel alone (see
/// `apply_to_standard`). Linear format: data, not color.
fn metallic_roughness_image(h: &[f32], roughness_map: bool, metalness_map: bool) -> Image {
    let n = NOISE_TEXTURE_SIZE as usize;
    let mut data = vec![0u8; n * n * 4];
    for (px, &v) in h.iter().enumerate() {
        let g = if roughness_map {
            ((0.05 + 0.90 * v).clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            255
        };
        let b = if metalness_map {
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            255
        };
        data[px * 4] = 0;
        data[px * 4 + 1] = g;
        data[px * 4 + 2] = b;
        data[px * 4 + 3] = 255;
    }
    Image::new(
        Extent3d {
            width: NOISE_TEXTURE_SIZE,
            height: NOISE_TEXTURE_SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    )
}

// ---------------------------------------------------------------------------
// Texture set + cache (one Image asset per distinct texture)
// ---------------------------------------------------------------------------

/// The texture handles for one entity material. `None` per slot = that
/// map is off.
#[derive(Clone, Debug, Default)]
pub struct MaterialTextures {
    pub albedo: Option<Handle<Image>>,
    pub normal: Option<Handle<Image>>,
    pub metallic_roughness: Option<Handle<Image>>,
    /// Texture input: emissive map (`[entity.material.maps.emissive]`).
    pub emissive: Option<Handle<Image>>,
    /// Texture input: occlusion map (`[entity.material.maps.occlusion]`).
    pub occlusion: Option<Handle<Image>>,
    /// Parallax depth map (inverted height), when parallax is on.
    pub depth: Option<Handle<Image>>,
    /// WP-B2: clearcoat maps (`[entity.material.maps.clearcoat*]`).
    pub clearcoat: Option<Handle<Image>>,
    pub clearcoat_roughness: Option<Handle<Image>>,
    pub clearcoat_normal: Option<Handle<Image>>,
}

/// Cache key for one generated texture: the exact parameters the bytes
/// are a function of. Two entities sharing a key share one `Image`
/// asset (same handle, one upload); different keys never collide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureKey {
    Albedo {
        seed: u64,
        scale: u32,
        octaves: u32,
        strength_bits: u32,
    },
    Normal {
        seed: u64,
        scale: u32,
        octaves: u32,
        strength_bits: u32,
        v_from_height: bool,
    },
    MetallicRoughness {
        seed: u64,
        scale: u32,
        octaves: u32,
        roughness_map: bool,
        metalness_map: bool,
    },
    /// Texture input: the textures built from one resolved
    /// `MaterialMaps` (identified by its shared allocation — every
    /// instance / kit part of one `[[entity]]` shares the `Arc`).
    /// Only a lookup key; the cache is never iterated, so the address
    /// cannot affect pixels.
    Maps { maps_id: usize, slot: u8 },
}

/// Build (or reuse from `cache`) the texture set for `mat`. The
/// heightfield is generated once per distinct (seed, scale, octaves)
/// per call — callers with several entities sharing those parameters
/// still regenerate it per texture kind, which is cheap (65k texels)
/// and keeps this function stateless. `cache` is the per-render map
/// from `TextureKey` to handle, owned by `setup_scene_file`.
pub fn textures_for(
    mat: &EntityMaterial,
    images: &mut Assets<Image>,
    cache: &mut HashMap<TextureKey, Handle<Image>>,
) -> MaterialTextures {
    let mut out = MaterialTextures::default();
    if !mat.uses_textures() {
        return out;
    }
    // Texture input: image maps. Built once per `MaterialMaps`
    // allocation; same-slot noise maps are rejected at parse time, so
    // a slot is filled by at most one source.
    if let Some(maps) = &mat.maps {
        let maps_id = std::sync::Arc::as_ptr(maps) as usize;
        let key = |slot: u8| TextureKey::Maps { maps_id, slot };
        if !cache.contains_key(&key(0)) {
            let built =
                crate::texture::build_map_textures(
                    maps,
                    mat.parallax.is_some(),
                    mat.standard.alpha_mode_or_opaque().reads_alpha(),
                    images,
                );
            // Slot 0 is the "built" marker (an always-present entry);
            // each produced texture is cached under its own slot id.
            let marker = built
                .base_color
                .clone()
                .or_else(|| built.normal.clone())
                .or_else(|| built.metallic_roughness.clone())
                .or_else(|| built.emissive.clone())
                .or_else(|| built.occlusion.clone())
                .or_else(|| built.depth.clone())
                .unwrap_or_default();
            cache.insert(key(0), marker);
            for (slot, h) in [
                (1u8, built.base_color),
                (2, built.normal),
                (3, built.metallic_roughness),
                (4, built.emissive),
                (5, built.occlusion),
                (6, built.depth),
                (7, built.clearcoat),
                (8, built.clearcoat_roughness),
                (9, built.clearcoat_normal),
            ] {
                if let Some(h) = h {
                    cache.insert(key(slot), h);
                }
            }
        }
        out.albedo = cache.get(&key(1)).cloned();
        out.normal = cache.get(&key(2)).cloned();
        out.metallic_roughness = cache.get(&key(3)).cloned();
        out.emissive = cache.get(&key(4)).cloned();
        out.occlusion = cache.get(&key(5)).cloned();
        out.depth = cache.get(&key(6)).cloned();
        out.clearcoat = cache.get(&key(7)).cloned();
        out.clearcoat_roughness = cache.get(&key(8)).cloned();
        out.clearcoat_normal = cache.get(&key(9)).cloned();
    }
    // Noise maps (loop 9): only when a noise knob is on.
    if !(mat.needs_albedo_texture()
        || mat.normal_strength > 0.0
        || mat.needs_metallic_roughness_texture())
    {
        return out;
    }
    // One heightfield serves all three encodings of this material.
    let h = heightfield(mat.noise_seed, mat.noise_scale, mat.noise_octaves);
    if mat.needs_albedo_texture() {
        let key = TextureKey::Albedo {
            seed: mat.noise_seed,
            scale: mat.noise_scale,
            octaves: mat.noise_octaves,
            strength_bits: mat.albedo_noise.to_bits(),
        };
        let handle = cache
            .entry(key)
            .or_insert_with(|| images.add(albedo_image(&h, mat.albedo_noise)))
            .clone();
        out.albedo = Some(handle);
    }
    if mat.normal_strength > 0.0 {
        let key = TextureKey::Normal {
            seed: mat.noise_seed,
            scale: mat.noise_scale,
            octaves: mat.noise_octaves,
            strength_bits: mat.normal_strength.to_bits(),
            v_from_height: mat.normal_v_from_height,
        };
        let handle = cache
            .entry(key)
            .or_insert_with(|| {
                images.add(normal_image(&h, mat.noise_scale, mat.normal_strength, mat.normal_v_from_height))
            })
            .clone();
        out.normal = Some(handle);
    }
    if mat.needs_metallic_roughness_texture() {
        let key = TextureKey::MetallicRoughness {
            seed: mat.noise_seed,
            scale: mat.noise_scale,
            octaves: mat.noise_octaves,
            roughness_map: mat.roughness_map,
            metalness_map: mat.metalness_map,
        };
        let handle = cache
            .entry(key)
            .or_insert_with(|| {
                images.add(metallic_roughness_image(
                    &h,
                    mat.roughness_map,
                    mat.metalness_map,
                ))
            })
            .clone();
        out.metallic_roughness = Some(handle);
    }
    out
}

// ---------------------------------------------------------------------------
// Decal textures (loop 10): generated in code from the same seeded fBm
// heightfield as the material maps, no image files. Both kinds are
// 256x256 sRGB, cached by their exact parameters (see `DecalTextureKey`).
// ---------------------------------------------------------------------------

/// Decal kind, for the texture cache key and the generator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecalKind {
    Stain,
    Poster,
}

/// Cache key for one generated decal texture: the exact parameters the
/// bytes are a function of. Two decals sharing a key share one `Image`
/// asset; different keys never collide. (A poster's seed is accepted
/// and ignored — a poster has no noise in it — so it is not part of
/// the key; the generator takes the seed anyway for one call path.)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecalTextureKey {
    pub kind: DecalKind,
    pub seed: u64,
    pub color: [u8; 3],
}

/// Build the base-color texture for one decal.
///
/// * Stain: RGB is the decal colour; alpha is an irregular noise
///   blotch — the fBm value (scale 4, octaves 3, the material-map
///   defaults) remapped to a mask, times a radial falloff to the quad
///   border, so the blotch fades to transparent before the quad edge
///   and never shows a hard square. `seed` selects the blotch shape.
/// * Poster: opaque (alpha 255 everywhere) — a hard-edged rect whose
///   outer 8% band is the colour shaded to 0.55, a darker border
///   frame.
pub fn decal_image(kind: DecalKind, seed: u64, color: [u8; 3]) -> Image {
    let n = NOISE_TEXTURE_SIZE as usize;
    let mut data = vec![0u8; n * n * 4];
    match kind {
        DecalKind::Stain => {
            let h = heightfield(seed, DEFAULT_NOISE_SCALE, DEFAULT_NOISE_OCTAVES);
            for j in 0..n {
                for i in 0..n {
                    let u = i as f32 / n as f32;
                    let v = j as f32 / n as f32;
                    let dx = u - 0.5;
                    let dy = v - 0.5;
                    let r = (dx * dx + dy * dy).sqrt();
                    // 1 inside r <= 0.48, 0 outside r >= 0.60.
                    let falloff = ((0.60 - r) / 0.12).clamp(0.0, 1.0);
                    // Irregular blotch edge: 0 below n = 0.30, 1 above
                    // n = 0.55 (the fBm mean is ~0.5, so the middle is
                    // mostly opaque with a ragged edge).
                    let mask = ((h[j * n + i] - 0.30) * 4.0).clamp(0.0, 1.0);
                    let a = (mask * falloff).clamp(0.0, 1.0);
                    let px = j * n + i;
                    data[px * 4] = color[0];
                    data[px * 4 + 1] = color[1];
                    data[px * 4 + 2] = color[2];
                    data[px * 4 + 3] = (a * 255.0).round() as u8;
                }
            }
        }
        DecalKind::Poster => {
            // Outer 8% band on every side is the border frame.
            let border = (n as f32 * 0.08) as usize;
            for j in 0..n {
                for i in 0..n {
                    let in_border =
                        i < border || i >= n - border || j < border || j >= n - border;
                    let px = j * n + i;
                    for c in 0..3 {
                        data[px * 4 + c] = if in_border {
                            (color[c] as f32 * 0.55).round() as u8
                        } else {
                            color[c]
                        };
                    }
                    data[px * 4 + 3] = 255;
                }
            }
        }
    }
    Image::new(
        Extent3d {
            width: NOISE_TEXTURE_SIZE,
            height: NOISE_TEXTURE_SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heightfield_is_deterministic_and_tiles() {
        let a = heightfield(42, 4, 3);
        let b = heightfield(42, 4, 3);
        assert_eq!(a, b);
        // Tiling: the field is periodic with `scale` cells, so the
        // first and last rows/columns of one period agree — the value
        // at u=0 and u=1 (same lattice point, wrapped) is identical.
        // (Checked structurally: fbm at (0, y) equals fbm at (4, y).)
        for y in [0.0f32, 0.7, 2.3] {
            assert_eq!(fbm(0.0, y, 42, 4, 3), fbm(4.0, y, 42, 4, 3));
            assert_eq!(fbm(y, 0.0, 42, 4, 3), fbm(y, 4.0, 42, 4, 3));
        }
        // Different seeds differ.
        assert_ne!(a, heightfield(43, 4, 3));
        // Values stay in [0, 1].
        assert!(a.iter().all(|&v| (0.0..=1.0).contains(&v)));
    }

    #[test]
    fn albedo_texture_darkens_only() {
        let h = heightfield(7, 4, 3);
        let img = albedo_image(&h, 0.6);
        // Every texel's R is in [102, 255] (1 - 0.6 = 0.4 -> 102) and
        // grayscale (R == G == B), alpha opaque.
        let data = &img.data.as_ref().expect("image data");
        for px in data.chunks_exact(4) {
            assert!(px[0] >= 102); // u8 max is 255 by type; 102 = 0.4 * 255
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn normal_map_is_unit_length_when_decoded() {
        let h = heightfield(7, 4, 3);
        let img = normal_image(&h, 4, 1.5, false);
        let data = &img.data.as_ref().expect("image data");
        for px in data.chunks_exact(4) {
            let nx = px[0] as f32 / 255.0 * 2.0 - 1.0;
            let ny = px[1] as f32 / 255.0 * 2.0 - 1.0;
            let nz = px[2] as f32 / 255.0 * 2.0 - 1.0;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            assert!((len - 1.0).abs() < 0.02, "len {len}");
            assert!(nz > 0.0, "normal must point out of the surface");
        }
    }

    #[test]
    fn height_v_flips_only_green() {
        let h = heightfield(7, 4, 3);
        let a = normal_image(&h, 4, 1.5, false);
        let b = normal_image(&h, 4, 1.5, true);
        let (a, b) = (a.data.as_ref().unwrap(), b.data.as_ref().unwrap());
        let mut flipped = 0;
        for (pa, pb) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
            assert_eq!((pa[0], pa[2], pa[3]), (pb[0], pb[2], pb[3]));
            // Green mirrors around 127.5 (up to rounding).
            assert!((pa[1] as i32 + pb[1] as i32 - 255).abs() <= 1, "{} {}", pa[1], pb[1]);
            flipped += (pa[1] != pb[1]) as u32;
        }
        assert!(flipped > 1000);
    }

    #[test]
    fn decal_stain_fades_to_transparent_at_the_border() {
        let img = decal_image(DecalKind::Stain, 11, [70, 45, 25]);
        let data = &img.data.as_ref().expect("image data");
        let n = NOISE_TEXTURE_SIZE as usize;
        let alpha = |i: usize, j: usize| data[(j * n + i) * 4 + 3];
        // Corners are fully transparent (radial falloff reaches 0).
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(n - 1, 0), 0);
        assert_eq!(alpha(0, n - 1), 0);
        assert_eq!(alpha(n - 1, n - 1), 0);
        // The centre is mostly opaque (fBm mean ~0.5 -> mask ~0.8).
        assert!(alpha(n / 2, n / 2) > 150, "centre alpha {}", alpha(n / 2, n / 2));
        // A real blotch, not a wash: some texels fully transparent
        // and some nearly opaque.
        let (mut lo, mut hi) = (0, 0);
        for px in data.chunks_exact(4) {
            if px[3] == 0 {
                lo += 1;
            }
            if px[3] > 200 {
                hi += 1;
            }
        }
        assert!(lo > 1000, "transparent texels {lo}");
        assert!(hi > 1000, "opaque texels {hi}");
        // RGB is the decal colour everywhere; different seeds differ.
        for px in data.chunks_exact(4) {
            assert_eq!(&px[0..3], &[70, 45, 25]);
        }
        let other = decal_image(DecalKind::Stain, 12, [70, 45, 25]);
        let other_data = other.data.as_ref().expect("image data");
        // Compare as slices: `data` is a double reference and the
        // assert_ne! expansion compares the dereferenced values,
        // whose types do not line up as PartialEq.
        assert_ne!(data[..], other_data[..]);
    }

    #[test]
    fn decal_poster_is_opaque_with_a_darker_border() {
        let img = decal_image(DecalKind::Poster, 0, [200, 60, 50]);
        let data = &img.data.as_ref().expect("image data");
        let n = NOISE_TEXTURE_SIZE as usize;
        // Alpha is 255 everywhere.
        assert!(data.chunks_exact(4).all(|px| px[3] == 255));
        // Border band is the colour shaded to 0.55; centre is the colour.
        let px = |i: usize, j: usize| &data[(j * n + i) * 4..(j * n + i) * 4 + 3];
        assert_eq!(px(0, 0), &[110, 33, 28]); // 200*0.55=110, 60*0.55=33, 50*0.55=27.5->28
        assert_eq!(px(n / 2, n / 2), &[200, 60, 50]);
    }
}
