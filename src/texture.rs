//! Texture input: external image maps on an entity material.
//!
//! `[entity.material.maps.<slot>]` points one material slot at an image
//! file (path relative to the directory of the file that declares it). Slots:
//! `base_color`, `normal`, `height`, `roughness`, `metallic`,
//! `emissive`, `occlusion`. Every map has the same knob set — sampling
//! (`wrap`, `filter`), placement (`uv_scale`, `uv_offset`,
//! `uv_rotation`), a per-slot `strength`, and a colour-space /
//! channel rule — see `docs/mechanisms.md` ("Texture maps").
//!
//! Pipeline:
//!
//! 1. **Parse time** (`resolve_maps`, called from
//!    `scene_file::resolve_material`): every knob is validated, and every
//!    file is read and decoded with the `image` crate into RGBA16
//!    (`Pixels`). A missing / undecodable / oversized file is a hard
//!    error at validation — `validate_scene` fails exactly like a render
//!    would. Nothing is loaded through the asset server, so there is no
//!    asynchronous load: frame 0 already shows every map.
//! 2. **Spawn time** (`build_map_textures`, called from
//!    `material::textures_for`): each slot is encoded into the GPU
//!    texture Bevy's `StandardMaterial` expects (colour slots sRGB,
//!    data slots linear; roughness + metallic packed into one
//!    `metallic_roughness_texture`, G = roughness, B = metallic), with
//!    the slot's `strength` baked in and the map's sampler (address
//!    mode + filter) attached to the `Image`.
//!
//! Determinism: decoding is a pure function of the file bytes; every
//! conversion is integer or `libm` float math (no platform libm, no
//! wall clock, no randomness). No mipmaps are generated (Bevy does not
//! generate them for code-built images), so minification is a plain
//! single-level `filter` — deterministic, but it can alias when a
//! large texture is minified heavily.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::math::{Affine2, Vec2};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::scene_file::FlexF32;

/// Largest accepted image edge, in pixels. A bigger file is a hard
/// error (it would cost memory and upload time for detail a 640x360
/// frame cannot show).
pub const MAX_MAP_EDGE: u32 = 4096;

/// Largest accepted magnitude of a UV placement component (`uv_scale`,
/// `uv_offset`, cookie `scale` / `offset`). Far past any useful tiling
/// (10^4 repeats); it keeps the CPU samplers' texel indices finite.
pub const MAX_UV_PLACEMENT: f32 = 1.0e4;

/// Default relief depth of a height map (fraction of one texture
/// repeat): used for the bump normal derived from height, and as the
/// parallax depth scale when parallax is on.
pub const DEFAULT_HEIGHT_STRENGTH: f32 = 0.05;

// ---------------------------------------------------------------------------
// TOML DTOs (`[entity.material.maps]`)
// ---------------------------------------------------------------------------

/// One `[entity.material.maps.<slot>]` table. Unknown keys are a hard
/// error.
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MapDto {
    /// Image file, relative to the directory of the file that declares
    /// it: the scene file, or the `[[include]]` fragment it comes from
    /// (inline scenes: relative to the process working directory).
    #[serde(default)]
    pub path: Option<String>,
    /// Read this pattern output instead of a file: `color` | `height` |
    /// `roughness` | `mask` of the material's `[entity.material.pattern]`
    /// (see `crate::pattern`). Exactly one of `path` / `pattern`.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::pattern::VALID_OUTPUTS))))]
    pub pattern: Option<String>,
    /// UV repeat per axis, default [1, 1]. Finite, non-zero.
    #[serde(default)]
    pub uv_scale: Option<[FlexF32; 2]>,
    /// UV offset per axis, default [0, 0]. Finite.
    #[serde(default)]
    pub uv_offset: Option<[FlexF32; 2]>,
    /// UV rotation in degrees, default 0. Finite.
    #[serde(default)]
    pub uv_rotation: Option<FlexF32>,
    /// `repeat` (default) | `clamp` | `mirror`.
    #[serde(default)]
    pub wrap: Option<String>,
    /// `linear` (default) | `nearest`.
    #[serde(default)]
    pub filter: Option<String>,
    /// Per-slot strength (range and meaning per slot — see
    /// `MapSlot::strength_range`).
    #[serde(default)]
    pub strength: Option<FlexF32>,
    /// `srgb` | `linear`. Default per slot: `srgb` for base_color /
    /// emissive (colour), `linear` for every data slot.
    #[serde(default)]
    pub color_space: Option<String>,
    /// Scalar slots only (height / roughness / metallic / occlusion):
    /// which image channel carries the value — `r` (default) | `g` |
    /// `b` | `a` | `luma`.
    #[serde(default)]
    pub channel: Option<String>,
    /// Normal slots only (normal, clearcoat_normal): `true` flips the
    /// green channel (DirectX-style normal maps, +Y down). Default false
    /// (OpenGL / glTF convention).
    #[serde(default)]
    pub flip_y: Option<bool>,
}

/// The `[entity.material.maps]` table: one optional subtable per slot.
#[derive(Deserialize, Clone, Debug, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MapsDto {
    #[serde(default)]
    pub base_color: Option<MapDto>,
    #[serde(default)]
    pub normal: Option<MapDto>,
    #[serde(default)]
    pub height: Option<MapDto>,
    #[serde(default)]
    pub roughness: Option<MapDto>,
    #[serde(default)]
    pub metallic: Option<MapDto>,
    #[serde(default)]
    pub emissive: Option<MapDto>,
    #[serde(default)]
    pub occlusion: Option<MapDto>,
    /// WP-B2: `StandardMaterial::clearcoat_texture` (strength of the
    /// clearcoat layer, multiplies the `clearcoat` scalar).
    #[serde(default)]
    pub clearcoat: Option<MapDto>,
    /// WP-B2: `StandardMaterial::clearcoat_roughness_texture`
    /// (multiplies `clearcoat_perceptual_roughness`).
    #[serde(default)]
    pub clearcoat_roughness: Option<MapDto>,
    /// WP-B2: `StandardMaterial::clearcoat_normal_texture` (a
    /// tangent-space normal map for the clearcoat layer only).
    #[serde(default)]
    pub clearcoat_normal: Option<MapDto>,
}

impl MapsDto {
    /// Every slot table, in `[entity.material.maps]` order.
    pub fn slots(&self) -> [(MapSlot, &Option<MapDto>); 10] {
        [
            (MapSlot::BaseColor, &self.base_color),
            (MapSlot::Normal, &self.normal),
            (MapSlot::Height, &self.height),
            (MapSlot::Roughness, &self.roughness),
            (MapSlot::Metallic, &self.metallic),
            (MapSlot::Emissive, &self.emissive),
            (MapSlot::Occlusion, &self.occlusion),
            (MapSlot::Clearcoat, &self.clearcoat),
            (MapSlot::ClearcoatRoughness, &self.clearcoat_roughness),
            (MapSlot::ClearcoatNormal, &self.clearcoat_normal),
        ]
    }

    /// Every slot table, mutable (path rewriting).
    pub fn slots_mut(&mut self) -> [&mut Option<MapDto>; 10] {
        [
            &mut self.base_color,
            &mut self.normal,
            &mut self.height,
            &mut self.roughness,
            &mut self.metallic,
            &mut self.emissive,
            &mut self.occlusion,
            &mut self.clearcoat,
            &mut self.clearcoat_roughness,
            &mut self.clearcoat_normal,
        ]
    }
}

// ---------------------------------------------------------------------------
// Resolved types
// ---------------------------------------------------------------------------

/// A material slot a map can feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MapSlot {
    BaseColor,
    Normal,
    Height,
    Roughness,
    Metallic,
    Emissive,
    Occlusion,
    /// WP-B2: clearcoat strength (Bevy reads R).
    Clearcoat,
    /// WP-B2: clearcoat roughness (Bevy reads G).
    ClearcoatRoughness,
    /// WP-B2: clearcoat-layer normal map.
    ClearcoatNormal,
}

/// Every slot, in `[entity.material.maps]` order (for error messages).
pub const VALID_SLOTS: &str = "base_color, normal, height, roughness, metallic, emissive, occlusion, clearcoat, clearcoat_roughness, clearcoat_normal";

impl MapSlot {
    pub fn name(self) -> &'static str {
        match self {
            MapSlot::BaseColor => "base_color",
            MapSlot::Normal => "normal",
            MapSlot::Height => "height",
            MapSlot::Roughness => "roughness",
            MapSlot::Metallic => "metallic",
            MapSlot::Emissive => "emissive",
            MapSlot::Occlusion => "occlusion",
            MapSlot::Clearcoat => "clearcoat",
            MapSlot::ClearcoatRoughness => "clearcoat_roughness",
            MapSlot::ClearcoatNormal => "clearcoat_normal",
        }
    }

    /// Tangent-space normal-map slots (vector data: `flip_y` applies,
    /// sRGB and pattern sources do not).
    pub fn is_normal(self) -> bool {
        matches!(self, MapSlot::Normal | MapSlot::ClearcoatNormal)
    }

    /// Colour slots hold colour (default sRGB); the rest hold data.
    pub fn is_color(self) -> bool {
        matches!(self, MapSlot::BaseColor | MapSlot::Emissive)
    }

    /// Scalar slots read one channel (`channel` knob).
    pub fn is_scalar(self) -> bool {
        matches!(
            self,
            MapSlot::Height
                | MapSlot::Roughness
                | MapSlot::Metallic
                | MapSlot::Occlusion
                | MapSlot::Clearcoat
                | MapSlot::ClearcoatRoughness
        )
    }

    /// (min, max, default) of `strength` on this slot.
    pub fn strength_range(self) -> (f32, f32, f32) {
        match self {
            // Lerp from white (0) to the texel (1).
            MapSlot::BaseColor => (0.0, 1.0, 1.0),
            // Scales the tangent-space XY of each normal.
            MapSlot::Normal | MapSlot::ClearcoatNormal => (0.0, 4.0, 1.0),
            // Relief depth as a fraction of one texture repeat.
            MapSlot::Height => (0.0, 1.0, DEFAULT_HEIGHT_STRENGTH),
            // Lerp from 1.0 (scalar alone) to the texel.
            MapSlot::Roughness
            | MapSlot::Metallic
            | MapSlot::Occlusion
            | MapSlot::Clearcoat
            | MapSlot::ClearcoatRoughness => (0.0, 1.0, 1.0),
            // Emissive radiance multiplier (white * strength).
            MapSlot::Emissive => (0.0, 100_000.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wrap {
    Repeat,
    Clamp,
    Mirror,
}

impl Wrap {
    pub fn parse(s: &str) -> Option<Wrap> {
        match s {
            "repeat" => Some(Wrap::Repeat),
            "clamp" => Some(Wrap::Clamp),
            "mirror" => Some(Wrap::Mirror),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Wrap::Repeat => "repeat",
            Wrap::Clamp => "clamp",
            Wrap::Mirror => "mirror",
        }
    }
    fn address_mode(self) -> ImageAddressMode {
        match self {
            Wrap::Repeat => ImageAddressMode::Repeat,
            Wrap::Clamp => ImageAddressMode::ClampToEdge,
            Wrap::Mirror => ImageAddressMode::MirrorRepeat,
        }
    }
    /// Texel index wrap for CPU-side neighbourhood reads (the bump
    /// derivation), matching the GPU address mode.
    pub fn index(self, i: i64, n: i64) -> usize {
        let r = match self {
            Wrap::Repeat => i.rem_euclid(n),
            Wrap::Clamp => i.clamp(0, n - 1),
            Wrap::Mirror => {
                let p = i.rem_euclid(2 * n);
                if p < n {
                    p
                } else {
                    2 * n - 1 - p
                }
            }
        };
        r as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Filter {
    Nearest,
    Linear,
}

impl Filter {
    pub fn parse(s: &str) -> Option<Filter> {
        match s {
            "nearest" => Some(Filter::Nearest),
            "linear" => Some(Filter::Linear),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Filter::Nearest => "nearest",
            Filter::Linear => "linear",
        }
    }
    fn mode(self) -> ImageFilterMode {
        match self {
            Filter::Nearest => ImageFilterMode::Nearest,
            Filter::Linear => ImageFilterMode::Linear,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    Srgb,
    Linear,
}

impl ColorSpace {
    pub fn name(self) -> &'static str {
        match self {
            ColorSpace::Srgb => "srgb",
            ColorSpace::Linear => "linear",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    R,
    G,
    B,
    A,
    Luma,
}

impl Channel {
    pub fn parse(s: &str) -> Option<Channel> {
        match s {
            "r" => Some(Channel::R),
            "g" => Some(Channel::G),
            "b" => Some(Channel::B),
            "a" => Some(Channel::A),
            "luma" => Some(Channel::Luma),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Channel::R => "r",
            Channel::G => "g",
            Channel::B => "b",
            Channel::A => "a",
            Channel::Luma => "luma",
        }
    }
}

/// A UV placement: `uv' = offset + rotate(rotation) * (scale * uv)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvTransform {
    pub scale: [f32; 2],
    pub offset: [f32; 2],
    pub rotation_deg: f32,
}

impl Default for UvTransform {
    fn default() -> Self {
        UvTransform {
            scale: [1.0, 1.0],
            offset: [0.0, 0.0],
            rotation_deg: 0.0,
        }
    }
}

impl UvTransform {
    pub fn is_identity(&self) -> bool {
        *self == UvTransform::default()
    }
    /// Bevy `StandardMaterial::uv_transform` for this placement.
    pub fn affine(&self) -> Affine2 {
        Affine2::from_scale_angle_translation(
            Vec2::from_array(self.scale),
            self.rotation_deg.to_radians(),
            Vec2::from_array(self.offset),
        )
    }
}

/// Decoded image pixels: RGBA, 16 bits per channel, row-major, row 0 at
/// the top of the image (= UV v = 0, Bevy's convention). Values are the
/// stored encoding (no colour-space conversion yet).
#[derive(Clone, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u16>,
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pixels({}x{})", self.width, self.height)
    }
}

impl Pixels {
    fn texel(&self, x: usize, y: usize) -> [u16; 4] {
        let i = (y * self.width as usize + x) * 4;
        [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]]
    }
}

/// Where a map's pixels came from (for reporting and error messages).
#[derive(Clone, Debug, PartialEq)]
pub enum MapSource {
    /// An image file: the path as written in the scene, and the path it
    /// resolved to.
    File { path: String, resolved: PathBuf },
    /// One output of the material's procedural pattern
    /// (`crate::pattern`), baked at parse time.
    Pattern { output: crate::pattern::PatternOutput },
}

/// One resolved map.
#[derive(Clone, Debug, PartialEq)]
pub struct MapSpec {
    pub slot: MapSlot,
    pub source: MapSource,
    pub uv: UvTransform,
    pub wrap: Wrap,
    pub filter: Filter,
    pub strength: f32,
    pub color_space: ColorSpace,
    pub channel: Channel,
    pub flip_y: bool,
    pub pixels: Arc<Pixels>,
}

/// Every map of one material, sorted by slot. Shared (`Arc`) between an
/// entity's instances / kit parts, so its textures are built once.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MaterialMaps {
    pub maps: Vec<MapSpec>,
}

impl MaterialMaps {
    pub fn get(&self, slot: MapSlot) -> Option<&MapSpec> {
        self.maps.iter().find(|m| m.slot == slot)
    }
    pub fn has(&self, slot: MapSlot) -> bool {
        self.get(slot).is_some()
    }
    /// The material's single UV placement (validated equal across every
    /// map at parse time; identity when there are no maps).
    pub fn uv(&self) -> UvTransform {
        self.maps.first().map(|m| m.uv).unwrap_or_default()
    }
    /// A normal map will be bound: an explicit normal map, or one
    /// derived from the height map.
    pub fn produces_normal(&self) -> bool {
        self.has(MapSlot::Normal) || self.has(MapSlot::Height)
    }
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// Read + decode one image file into RGBA16. Errors name the file.
///
/// On the web build there is no filesystem: any file-backed image
/// fails here, before any `std::fs` call, with `wasm_no_filesystem_error`.
/// Pattern sources never reach this function (they bake in memory).
#[cfg(target_arch = "wasm32")]
pub fn decode_file(path: &Path) -> Result<Pixels, String> {
    Err(wasm_no_filesystem_error(path))
}

/// Native definition: body identical to the v1 tree.
#[cfg(not(target_arch = "wasm32"))]
pub fn decode_file(path: &Path) -> Result<Pixels, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("cannot read image {}: {e}", path.display()))?;
    decode_bytes(&bytes).map_err(|e| format!("cannot decode image {}: {e}", path.display()))
}

/// The error a file read returns on the web build. Pure string
/// construction, so the exact text is unit-testable on native
/// (W1). Compiled on wasm and in test builds only.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn wasm_no_filesystem_error(path: &Path) -> String {
    format!(
        "cannot read image {}: the web build has no filesystem — file images cannot be read in a browser; use a pattern source instead, or render this scene natively",
        path.display()
    )
}

/// Decode image bytes (any format the `image` crate recognises from
/// the content) into RGBA16.
pub fn decode_bytes(bytes: &[u8]) -> Result<Pixels, String> {
    // Read the header first (WP8 bound): an oversized file is refused
    // before its pixels are decoded. Same reader `image::load_from_memory`
    // uses (`ImageReader::with_guessed_format`), so valid files decode
    // exactly as before.
    let reader = || {
        image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())
    };
    let (w, h) = reader()?.into_dimensions().map_err(|e| e.to_string())?;
    if w > MAX_MAP_EDGE || h > MAX_MAP_EDGE {
        return Err(format!(
            "image is {w}x{h}; the largest accepted edge is {MAX_MAP_EDGE} px"
        ));
    }
    let img = reader()?.decode().map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err("image is empty (0 pixels)".to_string());
    }
    if w > MAX_MAP_EDGE || h > MAX_MAP_EDGE {
        return Err(format!(
            "image is {w}x{h}; the largest accepted edge is {MAX_MAP_EDGE} px"
        ));
    }
    let rgba = img.to_rgba16();
    Ok(Pixels {
        width: w,
        height: h,
        data: rgba.into_raw(),
    })
}

// ---------------------------------------------------------------------------
// Parse-time resolution
// ---------------------------------------------------------------------------

/// Resolve `[entity.material.maps]`. `base_dir` anchors relative paths
/// (`None` = the process working directory). `ctx` prefixes every error
/// (e.g. `scene.toml: entity "wall" [entity.material.maps`).
pub fn resolve_maps(
    dto: &MapsDto,
    base_dir: Option<&Path>,
    pattern: Option<&crate::pattern::PatternImages>,
    ctx: &str,
) -> Result<MaterialMaps, String> {
    let mut maps = Vec::new();
    for (slot, m) in dto.slots() {
        let Some(m) = m else { continue };
        maps.push(resolve_map(slot, m, base_dir, pattern, ctx)?);
    }
    if maps.is_empty() {
        return Err(format!(
            "{ctx}] is empty — give at least one slot table ({VALID_SLOTS}) or remove the table"
        ));
    }
    // One UV placement per material: Bevy's StandardMaterial has a
    // single `uv_transform` for every texture it samples.
    let first = maps[0].uv;
    if let Some(other) = maps.iter().find(|m| m.uv != first) {
        return Err(format!(
            "{ctx}] {} and {} have different uv_scale / uv_offset / uv_rotation ({:?} vs {:?}); a material has ONE UV placement (Bevy StandardMaterial::uv_transform applies to every texture it samples) — give every map on this material the same uv_* values",
            maps[0].slot.name(),
            other.slot.name(),
            first,
            other.uv
        ));
    }
    // Roughness + metallic are packed into one GPU texture (G / B), so
    // they share one sampler and one size.
    if let (Some(r), Some(mt)) = (
        maps.iter().find(|m| m.slot == MapSlot::Roughness),
        maps.iter().find(|m| m.slot == MapSlot::Metallic),
    ) {
        if r.wrap != mt.wrap || r.filter != mt.filter {
            return Err(format!(
                "{ctx}] roughness and metallic must use the same wrap and filter (they are packed into one metallic_roughness texture with one sampler); got {}/{} vs {}/{}",
                r.wrap.name(),
                r.filter.name(),
                mt.wrap.name(),
                mt.filter.name()
            ));
        }
        if r.pixels.width != mt.pixels.width || r.pixels.height != mt.pixels.height {
            return Err(format!(
                "{ctx}] roughness ({}x{}) and metallic ({}x{}) images must have the same size (they are packed into one metallic_roughness texture)",
                r.pixels.width, r.pixels.height, mt.pixels.width, mt.pixels.height
            ));
        }
    }
    Ok(MaterialMaps { maps })
}

fn resolve_map(
    slot: MapSlot,
    m: &MapDto,
    base_dir: Option<&Path>,
    pattern: Option<&crate::pattern::PatternImages>,
    ctx: &str,
) -> Result<MapSpec, String> {
    let ctx = format!("{ctx}.{}]", slot.name());
    let finite = |label: &str, v: f32| -> Result<f32, String> {
        if v.is_finite() {
            Ok(v)
        } else {
            Err(format!("{ctx} {label} must be finite, got {v}"))
        }
    };
    let uv_scale = match m.uv_scale {
        None => [1.0, 1.0],
        Some([a, b]) => {
            let s = [finite("uv_scale", a.0)?, finite("uv_scale", b.0)?];
            if s[0] == 0.0 || s[1] == 0.0 {
                return Err(format!(
                    "{ctx} uv_scale must be non-zero on both axes (0 collapses the texture to one texel), got {s:?}"
                ));
            }
            s
        }
    };
    let uv_offset = match m.uv_offset {
        None => [0.0, 0.0],
        Some([a, b]) => [finite("uv_offset", a.0)?, finite("uv_offset", b.0)?],
    };
    for (k, v) in [("uv_scale", uv_scale), ("uv_offset", uv_offset)] {
        if v.iter().any(|c| c.abs() > MAX_UV_PLACEMENT) {
            return Err(format!(
                "{ctx} {k} must be within +/-{MAX_UV_PLACEMENT} on both axes (larger values only alias the texture), got {v:?}"
            ));
        }
    }
    let uv_rotation = match m.uv_rotation {
        None => 0.0,
        Some(v) => finite("uv_rotation", v.0)?,
    };
    let wrap = match m.wrap.as_deref() {
        None => Wrap::Repeat,
        Some(s) => Wrap::parse(s).ok_or_else(|| {
            format!("{ctx} unknown wrap {s:?}; valid: repeat, clamp, mirror")
        })?,
    };
    let filter = match m.filter.as_deref() {
        None => Filter::Linear,
        Some(s) => Filter::parse(s)
            .ok_or_else(|| format!("{ctx} unknown filter {s:?}; valid: linear, nearest"))?,
    };
    let (lo, hi, def) = slot.strength_range();
    let strength = match m.strength {
        None => def,
        Some(v) if v.0.is_finite() && v.0 >= lo && v.0 <= hi => v.0,
        Some(v) => {
            return Err(format!(
                "{ctx} strength must be finite and in [{lo}, {hi}] for the {} slot, got {}",
                slot.name(),
                v.0
            ));
        }
    };
    let channel = match m.channel.as_deref() {
        None => Channel::R,
        Some(s) => {
            if !slot.is_scalar() {
                return Err(format!(
                    "{ctx} channel only applies to scalar slots (height, roughness, metallic, occlusion, clearcoat, clearcoat_roughness); the {} slot reads every channel — remove channel",
                    slot.name()
                ));
            }
            Channel::parse(s)
                .ok_or_else(|| format!("{ctx} unknown channel {s:?}; valid: r, g, b, a, luma"))?
        }
    };
    let flip_y = match m.flip_y {
        None => false,
        Some(v) => {
            if !slot.is_normal() {
                return Err(format!(
                    "{ctx} flip_y only applies to the normal slots (normal, clearcoat_normal: it flips the green channel of a tangent-space normal map) — remove flip_y"
                ));
            }
            v
        }
    };
    let uv = UvTransform {
        scale: uv_scale,
        offset: uv_offset,
        rotation_deg: uv_rotation,
    };
    // Pattern source: one output of the material's baked pattern. Its
    // colour space is fixed by the output (colour is sRGB-encoded, the
    // rest are linear data), so `color_space` is not a knob here.
    if let Some(out_name) = &m.pattern {
        if m.path.is_some() {
            return Err(format!(
                "{ctx} gives both `path` and `pattern`; a map reads one source — remove one"
            ));
        }
        let output = crate::pattern::PatternOutput::parse(out_name).ok_or_else(|| {
            format!(
                "{ctx} unknown pattern output {out_name:?}; valid: {}",
                crate::pattern::VALID_OUTPUTS
            )
        })?;
        if slot.is_normal() {
            return Err(format!(
                "{ctx} the {} slot cannot read a pattern output (patterns have no vector output); feed the pattern's height to the height slot instead (pattern = \"height\") — it derives the bump normal",
                slot.name()
            ));
        }
        if m.color_space.is_some() {
            return Err(format!(
                "{ctx} color_space does not apply to a pattern source (the pattern's color output is sRGB, its height/roughness/mask outputs are linear); remove color_space"
            ));
        }
        let Some(images) = pattern else {
            return Err(format!(
                "{ctx} reads pattern = {out_name:?} but the material has no [entity.material.pattern] table"
            ));
        };
        let color_space = if output == crate::pattern::PatternOutput::Color {
            ColorSpace::Srgb
        } else {
            ColorSpace::Linear
        };
        return Ok(MapSpec {
            slot,
            source: MapSource::Pattern { output },
            uv,
            wrap,
            filter,
            strength,
            color_space,
            channel,
            flip_y,
            pixels: Arc::new(images.get(output).clone()),
        });
    }
    let Some(path) = &m.path else {
        return Err(format!(
            "{ctx} needs a `path` (image file, relative to the scene file) or a `pattern` output"
        ));
    };
    let color_space = match m.color_space.as_deref() {
        None if slot.is_color() => ColorSpace::Srgb,
        None => ColorSpace::Linear,
        Some("srgb") => ColorSpace::Srgb,
        Some("linear") => ColorSpace::Linear,
        Some(s) => {
            return Err(format!("{ctx} unknown color_space {s:?}; valid: srgb, linear"));
        }
    };
    if slot.is_normal() && color_space == ColorSpace::Srgb {
        return Err(format!(
            "{ctx} color_space \"srgb\" is not valid on a normal map (it encodes vectors, not colour; decoding it as sRGB would bend every normal) — remove color_space"
        ));
    }
    let resolved = match base_dir {
        Some(b) => b.join(path),
        None => PathBuf::from(path),
    };
    let pixels = decode_file(&resolved).map_err(|e| {
        format!("{ctx} path {path:?}: {e} (map paths resolve relative to the directory of the file that declares them)")
    })?;
    Ok(MapSpec {
        slot,
        source: MapSource::File {
            path: path.clone(),
            resolved,
        },
        uv,
        wrap,
        filter,
        strength,
        color_space,
        channel,
        flip_y,
        pixels: Arc::new(pixels),
    })
}

// ---------------------------------------------------------------------------
// Encoding helpers (deterministic: integer + libm math)
// ---------------------------------------------------------------------------

/// sRGB-encoded [0, 1] -> linear [0, 1].
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        libm::powf((c + 0.055) / 1.055, 2.4)
    }
}

/// Linear [0, 1] -> sRGB-encoded [0, 1].
pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * libm::powf(c, 1.0 / 2.4) - 0.055
    }
}

fn unorm16(v: u16) -> f32 {
    v as f32 / 65535.0
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// 16-bit -> 8-bit with rounding (exact for 8-bit sources, which the
/// decoder widened by * 257).
fn u16_to_u8(v: u16) -> u8 {
    ((v as u32 * 255 + 32767) / 65535) as u8
}

/// One texel channel of `map` as a LINEAR value in [0, 1], honouring
/// the map's colour space and (for scalar slots) its channel.
pub fn scalar_at(map: &MapSpec, x: usize, y: usize) -> f32 {
    let t = map.pixels.texel(x, y);
    let lin = |v: u16| -> f32 {
        let f = unorm16(v);
        match map.color_space {
            ColorSpace::Srgb => srgb_to_linear(f),
            ColorSpace::Linear => f,
        }
    };
    match map.channel {
        Channel::R => lin(t[0]),
        Channel::G => lin(t[1]),
        Channel::B => lin(t[2]),
        // Alpha is always linear coverage.
        Channel::A => unorm16(t[3]),
        Channel::Luma => 0.2126 * lin(t[0]) + 0.7152 * lin(t[1]) + 0.0722 * lin(t[2]),
    }
}

fn sampler_for(wrap: Wrap, filter: Filter) -> ImageSampler {
    let a = wrap.address_mode();
    let f = filter.mode();
    ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: a,
        address_mode_v: a,
        address_mode_w: a,
        mag_filter: f,
        min_filter: f,
        mipmap_filter: f,
        ..Default::default()
    })
}

fn rgba8_image(w: u32, h: u32, data: Vec<u8>, format: TextureFormat, wrap: Wrap, filter: Filter) -> Image {
    let mut img = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        format,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = sampler_for(wrap, filter);
    img
}

// ---------------------------------------------------------------------------
// Spawn-time texture builders
// ---------------------------------------------------------------------------

/// Base-colour / emissive texture: sRGB storage. `strength` (base
/// colour only) lerps every texel from white toward the image in
/// LINEAR space, so strength 0 leaves the entity colour alone.
/// `keep_alpha` (WP-B4: the material has a non-opaque `alpha_mode`)
/// keeps the image's own alpha; otherwise alpha is 255 everywhere.
pub fn color_image(map: &MapSpec, lerp_from_white: bool, keep_alpha: bool) -> Image {
    let p = &map.pixels;
    let n = (p.width * p.height) as usize;
    let mut data = vec![0u8; n * 4];
    let passthrough = map.color_space == ColorSpace::Srgb && (!lerp_from_white || map.strength == 1.0);
    for i in 0..n {
        for c in 0..3 {
            let v = p.data[i * 4 + c];
            data[i * 4 + c] = if passthrough {
                u16_to_u8(v)
            } else {
                let mut lin = match map.color_space {
                    ColorSpace::Srgb => srgb_to_linear(unorm16(v)),
                    ColorSpace::Linear => unorm16(v),
                };
                if lerp_from_white {
                    lin = 1.0 - map.strength + map.strength * lin;
                }
                to_u8(linear_to_srgb(lin))
            };
        }
        // Alpha: opaque unless the material reads alpha (WP-B4
        // `alpha_mode`); then the image's alpha is linear coverage.
        data[i * 4 + 3] = if keep_alpha { u16_to_u8(p.data[i * 4 + 3]) } else { 255 };
    }
    rgba8_image(p.width, p.height, data, TextureFormat::Rgba8UnormSrgb, map.wrap, map.filter)
}

/// Tangent-space normal map from an explicit normal image: decode,
/// optional green flip, XY scaled by `strength`, renormalised.
pub fn normal_from_normal_map(map: &MapSpec) -> Image {
    let p = &map.pixels;
    let n = (p.width * p.height) as usize;
    let mut data = vec![0u8; n * 4];
    for i in 0..n {
        let x = unorm16(p.data[i * 4]) * 2.0 - 1.0;
        let mut y = unorm16(p.data[i * 4 + 1]) * 2.0 - 1.0;
        let z = unorm16(p.data[i * 4 + 2]) * 2.0 - 1.0;
        if map.flip_y {
            y = -y;
        }
        let (x, y) = (x * map.strength, y * map.strength);
        let z = z.max(0.0);
        let len = libm::sqrtf(x * x + y * y + z * z);
        let (x, y, z) = if len > 1e-6 { (x / len, y / len, z / len) } else { (0.0, 0.0, 1.0) };
        data[i * 4] = to_u8(x * 0.5 + 0.5);
        data[i * 4 + 1] = to_u8(y * 0.5 + 0.5);
        data[i * 4 + 2] = to_u8(z * 0.5 + 0.5);
        data[i * 4 + 3] = 255;
    }
    rgba8_image(p.width, p.height, data, TextureFormat::Rgba8Unorm, map.wrap, map.filter)
}

/// Height values (linear [0, 1], white = high) of a height map, row-major.
pub fn height_values(map: &MapSpec) -> Vec<f32> {
    let p = &map.pixels;
    let (w, h) = (p.width as usize, p.height as usize);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            out.push(scalar_at(map, x, y));
        }
    }
    out
}

/// Bump normal map derived from a height field: central differences
/// (neighbours wrapped like the sampler), slope in UV units scaled by
/// `depth` (relief depth as a fraction of one texture repeat), encoded
/// `normalize(-dz/du, dz/dv, 1)` — tangent space, OpenGL / glTF
/// convention (green = +bitangent = up in the image = -v, so a height
/// rising toward +v tilts the normal toward -bitangent... i.e. the
/// green channel carries +dz/dv).
pub fn normal_from_heights(
    h: &[f32],
    w: usize,
    ht: usize,
    depth: f32,
    wrap: Wrap,
    filter: Filter,
) -> Image {
    let mut data = vec![0u8; w * ht * 4];
    for y in 0..ht {
        for x in 0..w {
            let xl = wrap.index(x as i64 - 1, w as i64);
            let xr = wrap.index(x as i64 + 1, w as i64);
            let yu = wrap.index(y as i64 - 1, ht as i64);
            let yd = wrap.index(y as i64 + 1, ht as i64);
            // dh per UV unit: (h[x+1] - h[x-1]) / (2 / w).
            let dhdu = (h[y * w + xr] - h[y * w + xl]) * (w as f32 * 0.5);
            let dhdv = (h[yd * w + x] - h[yu * w + x]) * (ht as f32 * 0.5);
            let nx = -dhdu * depth;
            let ny = dhdv * depth;
            let len = libm::sqrtf(nx * nx + ny * ny + 1.0);
            let i = (y * w + x) * 4;
            data[i] = to_u8(nx / len * 0.5 + 0.5);
            data[i + 1] = to_u8(ny / len * 0.5 + 0.5);
            data[i + 2] = to_u8(1.0 / len * 0.5 + 0.5);
            data[i + 3] = 255;
        }
    }
    rgba8_image(w as u32, ht as u32, data, TextureFormat::Rgba8Unorm, wrap, filter)
}

/// Remapped scalar: `1 - s + s * v` (strength 0 = the scalar alone,
/// 1 = the texel as stored).
fn remap(map: &MapSpec, x: usize, y: usize) -> f32 {
    1.0 - map.strength + map.strength * scalar_at(map, x, y)
}

/// Bevy metallic-roughness texture: G = roughness, B = metallic; an
/// absent slot is 1.0 (pass-through — the scalar alone controls it).
/// The two maps (when both are present) were checked at parse time to
/// share size, wrap and filter.
pub fn metallic_roughness_image(rough: Option<&MapSpec>, metal: Option<&MapSpec>) -> Image {
    let any = rough.or(metal).expect("at least one of roughness/metallic");
    let (w, h) = (any.pixels.width as usize, any.pixels.height as usize);
    let mut data = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            data[i] = 0;
            data[i + 1] = rough.map(|m| to_u8(remap(m, x, y))).unwrap_or(255);
            data[i + 2] = metal.map(|m| to_u8(remap(m, x, y))).unwrap_or(255);
            data[i + 3] = 255;
        }
    }
    rgba8_image(w as u32, h as u32, data, TextureFormat::Rgba8Unorm, any.wrap, any.filter)
}

/// Occlusion texture (Bevy reads R): `1 - s + s * ao`. Also the
/// clearcoat strength / roughness textures (the value is in R, G and B).
pub fn occlusion_image(map: &MapSpec) -> Image {
    let (w, h) = (map.pixels.width as usize, map.pixels.height as usize);
    let mut data = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let v = to_u8(remap(map, x, y));
            let i = (y * w + x) * 4;
            data[i] = v;
            data[i + 1] = v;
            data[i + 2] = v;
            data[i + 3] = 255;
        }
    }
    rgba8_image(w as u32, h as u32, data, TextureFormat::Rgba8Unorm, map.wrap, map.filter)
}

/// The GPU textures built from one material's maps.
#[derive(Clone, Debug, Default)]
pub struct MapTextures {
    pub base_color: Option<Handle<Image>>,
    pub normal: Option<Handle<Image>>,
    pub metallic_roughness: Option<Handle<Image>>,
    pub emissive: Option<Handle<Image>>,
    pub occlusion: Option<Handle<Image>>,
    pub depth: Option<Handle<Image>>,
    /// WP-B2: clearcoat strength / roughness / normal.
    pub clearcoat: Option<Handle<Image>>,
    pub clearcoat_roughness: Option<Handle<Image>>,
    pub clearcoat_normal: Option<Handle<Image>>,
}

/// Parallax depth map: Bevy reads R with white = deepest, so the
/// texel is `1 - height`.
pub fn depth_image(map: &MapSpec) -> Image {
    let (w, h) = (map.pixels.width as usize, map.pixels.height as usize);
    let mut data = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let v = to_u8(1.0 - scalar_at(map, x, y));
            let i = (y * w + x) * 4;
            data[i] = v;
            data[i + 1] = v;
            data[i + 2] = v;
            data[i + 3] = 255;
        }
    }
    rgba8_image(w as u32, h as u32, data, TextureFormat::Rgba8Unorm, map.wrap, map.filter)
}

/// Build every texture of `maps` into `images` (`want_depth`: also the
/// parallax depth map from the height slot).
pub fn build_map_textures(
    maps: &MaterialMaps,
    want_depth: bool,
    keep_alpha: bool,
    images: &mut Assets<Image>,
) -> MapTextures {
    let mut out = MapTextures::default();
    if let Some(m) = maps.get(MapSlot::BaseColor) {
        out.base_color = Some(images.add(color_image(m, true, keep_alpha)));
    }
    if let Some(m) = maps.get(MapSlot::Normal) {
        out.normal = Some(images.add(normal_from_normal_map(m)));
    } else if let Some(m) = maps.get(MapSlot::Height) {
        let h = height_values(m);
        out.normal = Some(images.add(normal_from_heights(
            &h,
            m.pixels.width as usize,
            m.pixels.height as usize,
            m.strength,
            m.wrap,
            m.filter,
        )));
    }
    let rough = maps.get(MapSlot::Roughness);
    let metal = maps.get(MapSlot::Metallic);
    if rough.is_some() || metal.is_some() {
        out.metallic_roughness = Some(images.add(metallic_roughness_image(rough, metal)));
    }
    if let Some(m) = maps.get(MapSlot::Emissive) {
        out.emissive = Some(images.add(color_image(m, false, false)));
    }
    if let Some(m) = maps.get(MapSlot::Occlusion) {
        out.occlusion = Some(images.add(occlusion_image(m)));
    }
    if want_depth {
        if let Some(m) = maps.get(MapSlot::Height) {
            out.depth = Some(images.add(depth_image(m)));
        }
    }
    // WP-B2: clearcoat maps. The scalar images carry the remapped value
    // in R, G and B (Bevy reads R for strength, G for roughness).
    if let Some(m) = maps.get(MapSlot::Clearcoat) {
        out.clearcoat = Some(images.add(occlusion_image(m)));
    }
    if let Some(m) = maps.get(MapSlot::ClearcoatRoughness) {
        out.clearcoat_roughness = Some(images.add(occlusion_image(m)));
    }
    if let Some(m) = maps.get(MapSlot::ClearcoatNormal) {
        out.clearcoat_normal = Some(images.add(normal_from_normal_map(m)));
    }
    out
}

/// JSON summary of one material's maps for MCP `describe_scene`
/// (null when the material has none). Reporting only. Used by
/// `mcp.rs`, which only the native binary compiles.
#[allow(dead_code)]
pub fn describe_maps(maps: Option<&MaterialMaps>) -> serde_json::Value {
    let Some(maps) = maps else {
        return serde_json::Value::Null;
    };
    let uv = maps.uv();
    serde_json::json!({
        "uv_scale": uv.scale,
        "uv_offset": uv.offset,
        "uv_rotation": uv.rotation_deg,
        "slots": maps.maps.iter().map(|m| {
            let source = match &m.source {
                MapSource::File { path, .. } => serde_json::json!({ "path": path }),
                MapSource::Pattern { output } => serde_json::json!({ "pattern": output.name() }),
            };
            serde_json::json!({
                "slot": m.slot.name(),
                "source": source,
                "size": [m.pixels.width, m.pixels.height],
                "wrap": m.wrap.name(),
                "filter": m.filter.name(),
                "strength": m.strength,
                "color_space": m.color_space.name(),
                "channel": if m.slot.is_scalar() { serde_json::json!(m.channel.name()) } else { serde_json::Value::Null },
                "flip_y": m.flip_y,
            })
        }).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, image::Rgba(f(x, y)));
            }
        }
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn spec(slot: MapSlot, pixels: Pixels) -> MapSpec {
        MapSpec {
            slot,
            source: MapSource::File {
                path: "t.png".into(),
                resolved: "t.png".into(),
            },
            uv: UvTransform::default(),
            wrap: Wrap::Repeat,
            filter: Filter::Linear,
            strength: slot.strength_range().2,
            color_space: if slot.is_color() { ColorSpace::Srgb } else { ColorSpace::Linear },
            channel: Channel::R,
            flip_y: false,
            pixels: Arc::new(pixels),
        }
    }

    #[test]
    fn oversized_image_is_refused_from_its_header() {
        // Only the header survives the truncation: the edge check must
        // fire before any pixel data is decoded.
        let bytes = png_bytes(MAX_MAP_EDGE + 1, 1, |_, _| [0, 0, 0, 255]);
        let e = decode_bytes(&bytes[..64]).unwrap_err();
        assert!(e.contains("largest accepted edge"), "{e}");
    }

    #[test]
    fn decode_png_roundtrips_8bit_values() {
        let bytes = png_bytes(3, 2, |x, y| [(x * 100) as u8, (y * 200) as u8, 7, 255]);
        let p = decode_bytes(&bytes).unwrap();
        assert_eq!((p.width, p.height), (3, 2));
        assert_eq!(u16_to_u8(p.texel(2, 1)[0]), 200);
        assert_eq!(u16_to_u8(p.texel(2, 1)[1]), 200);
        assert_eq!(u16_to_u8(p.texel(0, 0)[2]), 7);
    }

    #[test]
    fn decode_rejects_garbage() {
        assert!(decode_bytes(b"not an image").is_err());
    }

    #[test]
    fn srgb_passthrough_is_exact_and_strength_zero_is_white() {
        let bytes = png_bytes(4, 4, |x, _| [(x * 60) as u8, 10, 250, 255]);
        let p = decode_bytes(&bytes).unwrap();
        let mut m = spec(MapSlot::BaseColor, p);
        let img = color_image(&m, true, false);
        let d = img.data.as_ref().unwrap();
        assert_eq!(d[4 * 3], 180);
        assert_eq!(d[1], 10);
        assert_eq!(d[2], 250);
        m.strength = 0.0;
        let img = color_image(&m, true, false);
        assert!(img.data.as_ref().unwrap().iter().all(|&v| v == 255));
    }

    #[test]
    fn base_colour_alpha_is_kept_only_when_asked() {
        // WP-B4: a cut-out (hair card / foliage) needs the image alpha.
        let bytes = png_bytes(2, 1, |x, _| [200, 100, 50, (x * 200) as u8]);
        let p = decode_bytes(&bytes).unwrap();
        let m = spec(MapSlot::BaseColor, p);
        let opaque = color_image(&m, true, false);
        let kept = color_image(&m, true, true);
        let (o, k) = (opaque.data.as_ref().unwrap(), kept.data.as_ref().unwrap());
        assert_eq!((o[3], o[7]), (255, 255));
        assert_eq!((k[3], k[7]), (0, 200));
        assert_eq!(&o[..3], &k[..3], "colour is unchanged");
    }

    #[test]
    fn srgb_linear_roundtrip() {
        for i in 0..=255u32 {
            let f = i as f32 / 255.0;
            assert_eq!(to_u8(linear_to_srgb(srgb_to_linear(f))), i as u8);
        }
    }

    #[test]
    fn flat_height_gives_flat_normal_and_wrap_indices() {
        let h = vec![0.5f32; 16];
        let img = normal_from_heights(&h, 4, 4, 0.1, Wrap::Repeat, Filter::Linear);
        for px in img.data.as_ref().unwrap().chunks_exact(4) {
            assert_eq!(px, &[128, 128, 255, 255]);
        }
        assert_eq!(Wrap::Repeat.index(-1, 4), 3);
        assert_eq!(Wrap::Clamp.index(-1, 4), 0);
        assert_eq!(Wrap::Mirror.index(-1, 4), 0);
        assert_eq!(Wrap::Mirror.index(4, 4), 3);
        assert_eq!(Wrap::Mirror.index(5, 4), 2);
    }

    #[test]
    fn metallic_roughness_packs_channels() {
        let bytes = png_bytes(2, 1, |x, _| [if x == 0 { 0 } else { 255 }, 0, 0, 255]);
        let p = decode_bytes(&bytes).unwrap();
        let r = spec(MapSlot::Roughness, p.clone());
        let img = metallic_roughness_image(Some(&r), None);
        let d = img.data.as_ref().unwrap();
        assert_eq!(&d[0..4], &[0, 0, 255, 255]);
        assert_eq!(&d[4..8], &[0, 255, 255, 255]);
        let mut m = spec(MapSlot::Metallic, p);
        m.strength = 0.5;
        let img = metallic_roughness_image(None, Some(&m));
        let d = img.data.as_ref().unwrap();
        assert_eq!(d[2], 128);
        assert_eq!(d[1], 255);
    }

    // --- scene-file parsing / validation -------------------------------

    use crate::scene_file::{load_scene_file, parse_scene_text};

    /// Inline scene: one sphere carrying `material` (TOML lines placed
    /// after `[[entity]]`), style `style`. Inline paths resolve against
    /// the CWD, which `cargo test` sets to the package root.
    fn scene(style: &str, material: &str) -> String {
        format!(
            "name = \"t\"\nstyle = \"{style}\"\nduration_frames = 1\n\n[[light]]\nkind = \"point\"\nposition = [4.0, 8.0, 4.0]\nintensity = 600.0\n\n[[entity]]\nname = \"ball\"\nshape = \"sphere\"\nsize = [1.0]\nposition = [0.0, 1.0, 0.0]\ncolor = [200, 200, 200]\n{material}\n"
        )
    }

    const TILES: &str = "assets/textures/test-tiles.png";
    const BUMPS: &str = "assets/textures/test-bumps.png";

    fn err(style: &str, material: &str) -> String {
        match parse_scene_text(&scene(style, material), "inline") {
            Ok(_) => panic!("expected an error for:\n{material}"),
            Err(e) => e,
        }
    }

    #[test]
    fn example_scene_parses_with_maps() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scenes/texture-maps.toml");
        let parsed = load_scene_file(&path).expect("texture-maps parses");
        let sphere = parsed.entities.iter().find(|e| e.name == "sphere").unwrap();
        let maps = sphere.material.maps.as_ref().expect("sphere has maps");
        assert!(maps.has(MapSlot::Height) && maps.has(MapSlot::Roughness));
        assert!(sphere.material.needs_normal_map(), "height derives a normal map");
        assert_eq!(maps.uv().scale, [3.0, 2.0]);
        let cube = parsed.entities.iter().find(|e| e.name == "cube").unwrap();
        let m = cube.material.maps.as_ref().unwrap().get(MapSlot::BaseColor).unwrap();
        assert_eq!(m.filter, Filter::Nearest);
        assert_eq!(m.color_space, ColorSpace::Srgb);
        assert_eq!((m.pixels.width, m.pixels.height), (64, 64));
        // Unchanged default: no maps table -> default material.
        let plain = parse_scene_text(&scene("pbr", ""), "inline").unwrap();
        assert!(plain.entities[0].material.is_default());
    }

    #[test]
    fn map_defaults_per_slot() {
        let s = scene(
            "pbr",
            &format!("[entity.material.maps.height]\npath = \"{BUMPS}\"\n[entity.material.maps.emissive]\npath = \"{TILES}\"\n"),
        );
        let parsed = parse_scene_text(&s, "inline").unwrap();
        let maps = parsed.entities[0].material.maps.clone().unwrap();
        let h = maps.get(MapSlot::Height).unwrap();
        assert_eq!(h.color_space, ColorSpace::Linear);
        assert_eq!(h.channel, Channel::R);
        assert_eq!(h.wrap, Wrap::Repeat);
        assert_eq!(h.strength, DEFAULT_HEIGHT_STRENGTH);
        assert_eq!(maps.get(MapSlot::Emissive).unwrap().color_space, ColorSpace::Srgb);
    }

    #[test]
    fn missing_file_is_a_validation_error() {
        let e = err("pbr", "[entity.material.maps.base_color]\npath = \"assets/textures/does-not-exist.png\"\n");
        assert!(e.contains("cannot read image"), "{e}");
        assert!(e.contains("base_color"), "{e}");
    }

    #[test]
    fn undecodable_file_is_a_validation_error() {
        let e = err("pbr", "[entity.material.maps.base_color]\npath = \"Cargo.toml\"\n");
        assert!(e.contains("cannot decode image"), "{e}");
    }

    #[test]
    fn map_knob_validation() {
        let m = |extra: &str| format!("[entity.material.maps.base_color]\npath = \"{TILES}\"\n{extra}");
        assert!(err("pbr", &m("bogus = 1\n")).contains("bogus"));
        assert!(err("pbr", &m("wrap = \"tile\"\n")).contains("repeat, clamp, mirror"));
        assert!(err("pbr", &m("filter = \"cubic\"\n")).contains("linear, nearest"));
        assert!(err("pbr", &m("strength = 1.5\n")).contains("strength"));
        assert!(err("pbr", &m("channel = \"r\"\n")).contains("scalar slots"));
        assert!(err("pbr", &m("flip_y = true\n")).contains("normal slot"));
        assert!(err("pbr", &m("uv_scale = [0.0, 1.0]\n")).contains("non-zero"));
        assert!(err("pbr", &m("color_space = \"rec709\"\n")).contains("srgb, linear"));
        assert!(err("pbr", "[entity.material.maps.base_color]\nfilter = \"nearest\"\n").contains("needs a `path`"));
        assert!(err("pbr", "[entity.material.maps]\n").contains("is empty"));
        assert!(err("pbr", &format!("[entity.material.maps.normal]\npath = \"{TILES}\"\ncolor_space = \"srgb\"\n")).contains("not valid on a normal map"));
        assert!(err("pbr", &format!("[entity.material.maps.bump]\npath = \"{TILES}\"\n")).contains("bump"));
    }

    #[test]
    fn one_uv_placement_per_material() {
        let e = err(
            "pbr",
            &format!("[entity.material.maps.base_color]\npath = \"{TILES}\"\nuv_scale = [2.0, 2.0]\n[entity.material.maps.height]\npath = \"{BUMPS}\"\n"),
        );
        assert!(e.contains("ONE UV placement"), "{e}");
    }

    #[test]
    fn same_slot_sources_conflict() {
        let e = err("pbr", &format!("[entity.material]\nalbedo_noise = 0.5\n[entity.material.maps.base_color]\npath = \"{TILES}\"\n"));
        assert!(e.contains("one slot takes one source"), "{e}");
        let e = err("pbr", &format!("[entity.material]\nnormal_strength = 1.0\n[entity.material.maps.height]\npath = \"{BUMPS}\"\n"));
        assert!(e.contains("one slot takes one source"), "{e}");
        let e = err("pbr", &format!("[entity.material]\nroughness_map = true\n[entity.material.maps.metallic]\npath = \"{BUMPS}\"\n"));
        assert!(e.contains("one slot takes one source"), "{e}");
        let e = err("pbr", &format!("[entity.material.maps.height]\npath = \"{BUMPS}\"\n[entity.material.maps.normal]\npath = \"{TILES}\"\n"));
        assert!(e.contains("inert"), "{e}");
        // Different slots coexist: noise albedo + a height map.
        let s = scene("pbr", &format!("[entity.material]\nalbedo_noise = 0.5\n[entity.material.maps.height]\npath = \"{BUMPS}\"\n"));
        assert!(parse_scene_text(&s, "inline").is_ok());
    }

    #[test]
    fn toon_flat_take_base_color_only() {
        let base = format!("[entity.material.maps.base_color]\npath = \"{TILES}\"\n");
        for style in ["toon", "flat"] {
            assert!(parse_scene_text(&scene(style, &base), "inline").is_ok());
            let e = err(style, &format!("[entity.material.maps.height]\npath = \"{BUMPS}\"\n"));
            assert!(e.contains("only applies to style \"pbr\""), "{e}");
            let e = err(style, &format!("{base}uv_scale = [2.0, 2.0]\n"));
            assert!(e.contains("uv_scale"), "{e}");
        }
        let e = err("wire", &base);
        assert!(e.contains("wire"), "{e}");
    }

    #[test]
    fn pattern_sources_parse_and_validate() {
        let pat = "[entity.material.pattern]\nkind = \"grid\"\nresolution = 32\ngap_width = 0.1\n";
        let ok = scene(
            "pbr",
            &format!("{pat}[entity.material.maps.base_color]\npattern = \"color\"\n[entity.material.maps.height]\npattern = \"height\"\n[entity.material.maps.roughness]\npattern = \"mask\"\n"),
        );
        let parsed = parse_scene_text(&ok, "inline").unwrap();
        let maps = parsed.entities[0].material.maps.clone().unwrap();
        let h = maps.get(MapSlot::Height).unwrap();
        assert_eq!(h.source, MapSource::Pattern { output: crate::pattern::PatternOutput::Height });
        assert_eq!((h.pixels.width, h.pixels.height), (32, 32));
        assert_eq!(maps.get(MapSlot::BaseColor).unwrap().color_space, ColorSpace::Srgb);
        assert_eq!(maps.get(MapSlot::Roughness).unwrap().color_space, ColorSpace::Linear);
        // A pattern nobody reads is inert.
        let e = err("pbr", pat);
        assert!(e.contains("is inert"), "{e}");
        let e = err("pbr", &format!("{pat}[entity.material.maps.base_color]\npath = \"{TILES}\"\n"));
        assert!(e.contains("is inert"), "{e}");
        // Reading a pattern that does not exist.
        let e = err("pbr", "[entity.material.maps.base_color]\npattern = \"color\"\n");
        assert!(e.contains("no [entity.material.pattern]"), "{e}");
        let e = err("pbr", &format!("{pat}[entity.material.maps.base_color]\npattern = \"albedo\"\n"));
        assert!(e.contains("color, height, roughness, mask"), "{e}");
        let e = err("pbr", &format!("{pat}[entity.material.maps.normal]\npattern = \"height\"\n"));
        assert!(e.contains("normal slot cannot read a pattern"), "{e}");
        let e = err("pbr", &format!("{pat}[entity.material.maps.base_color]\npattern = \"color\"\ncolor_space = \"linear\"\n"));
        assert!(e.contains("color_space does not apply"), "{e}");
        let e = err("pbr", &format!("{pat}[entity.material.maps.base_color]\npattern = \"color\"\npath = \"{TILES}\"\n"));
        assert!(e.contains("both `path` and `pattern`"), "{e}");
        let e = err("pbr", "[entity.material.pattern]\nkind = \"brick\"\n[entity.material.maps.base_color]\npattern = \"color\"\n");
        assert!(e.contains("unknown kind"), "{e}");
        // Toon takes a pattern's colour on base_color.
        let toon = scene("toon", &format!("{pat}[entity.material.maps.base_color]\npattern = \"color\"\n"));
        assert!(parse_scene_text(&toon, "inline").is_ok());
        // The example scene parses.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scenes/pattern-cells.toml");
        assert!(load_scene_file(&path).is_ok());
    }

    #[test]
    fn relief_tables_parse_and_validate() {
        let h = format!("[entity.material.maps.height]\npath = \"{BUMPS}\"\n");
        let par = "[entity.material.parallax]\nmethod = \"relief\"\n";
        let disp = "[entity.material.displacement]\nscale = 0.1\nsubdivisions = 1\n";
        let parsed = parse_scene_text(&scene("pbr", &format!("{h}{par}{disp}")), "inline").unwrap();
        let m = &parsed.entities[0].material;
        assert!(m.parallax.is_some() && m.displacement.is_some());
        // Height + explicit normal is fine once a relief table reads the height.
        let n = format!("[entity.material.maps.normal]\npath = \"{TILES}\"\n");
        assert!(parse_scene_text(&scene("pbr", &format!("{h}{n}{par}")), "inline").is_ok());
        // Relief needs a height map.
        assert!(err("pbr", par).contains("needs a height map"));
        assert!(err("pbr", disp).contains("needs a height map"));
        let e = err("pbr", &format!("[entity.material.maps.base_color]\npath = \"{TILES}\"\n{disp}"));
        assert!(e.contains("needs a height map"), "{e}");
        // Parallax is pbr only; displacement (geometry) works in toon/flat
        // and lets the height slot through there.
        for style in ["toon", "flat"] {
            let e = err(style, &format!("{h}{par}"));
            assert!(e.contains("only applies to style \"pbr\""), "{e}");
            assert!(parse_scene_text(&scene(style, &format!("{h}{disp}")), "inline").is_ok());
        }
        // Triangle budget (sphere: 20480 triangles * 4^8).
        let e = err("pbr", &format!("{h}[entity.material.displacement]\nscale = 0.1\nsubdivisions = 8\n"));
        assert!(e.contains("over the"), "{e}");
        // Unknown keys.
        assert!(err("pbr", &format!("{h}[entity.material.parallax]\ndepth = 1.0\n")).contains("depth"));
        assert!(err("pbr", &format!("{h}[entity.material.displacement]\nsubdivisions = 2\n")).contains("scale"));
        // Displacement on a kit entity is a hard error.
        let kit = format!(
            "name = \"t\"\nstyle = \"pbr\"\nduration_frames = 1\n\n[[entity]]\nname = \"tree\"\nkind = \"tree\"\nposition = [0.0, 0.0, 0.0]\n{h}{disp}"
        );
        let e = parse_scene_text(&kit, "inline").unwrap_err();
        assert!(e.contains("only applies to shape entities"), "{e}");
        // The example scene parses.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scenes/relief-height.toml");
        assert!(load_scene_file(&path).is_ok());
    }

    #[test]
    fn normal_map_strength_zero_is_flat() {
        let bytes = png_bytes(2, 2, |_, _| [200, 60, 220, 255]);
        let mut m = spec(MapSlot::Normal, decode_bytes(&bytes).unwrap());
        m.strength = 0.0;
        let img = normal_from_normal_map(&m);
        for px in img.data.as_ref().unwrap().chunks_exact(4) {
            assert_eq!(px, &[128, 128, 255, 255]);
        }
    }

    // Wasm build check: the wasm-only helpers' exact
    // strings, and the native arms they gate, are the contract.

    #[test]
    fn wasm_no_filesystem_error_exact_text() {
        assert_eq!(
            wasm_no_filesystem_error(Path::new("assets/textures/test-tiles.png")),
            "cannot read image assets/textures/test-tiles.png: the web build has no filesystem — file images cannot be read in a browser; use a pattern source instead, or render this scene natively"
        );
    }

    #[test]
    fn decode_file_missing_file_native_error() {
        let err = decode_file(Path::new("no-such-image.png")).unwrap_err();
        assert!(
            err.starts_with("cannot read image no-such-image.png: "),
            "unexpected native error: {err}"
        );
    }

    #[test]
    fn file_map_missing_file_native_error_unchanged() {
        let e = err(
            "pbr",
            "[entity.material.maps.base_color]\npath = \"no-such.png\"\n",
        );
        assert!(e.contains("cannot read image"), "{e}");
        assert!(
            e.ends_with("(map paths resolve relative to the directory of the file that declares them)"),
            "{e}"
        );
        // The same scene with a committed test image parses.
        assert!(parse_scene_text(
            &scene(
                "pbr",
                "[entity.material.maps.base_color]\npath = \"assets/textures/test-tiles.png\"\n"
            ),
            "inline"
        )
        .is_ok());
    }
}
