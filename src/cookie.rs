//! Light cookies: a projected mask on a light.
//!
//! `[light.cookie]` (a subtable of one `[[light]]`) gives a directional,
//! point or spot light a greyscale mask, from an image file or a
//! procedural pattern (`[light.cookie.pattern]`, see `crate::pattern`).
//! The mask is baked on the CPU into one texture — UV placement
//! (`scale`, `offset`, `rotation`, `wrap`), `contrast`, `invert` and
//! `strength` applied per texel — and handed to Bevy 0.20's own light
//! textures (`pbr_light_textures` feature: `DirectionalLightTexture`,
//! `SpotLightTexture`, `PointLightTexture`), which multiply the light's
//! contribution by the texture's R channel in the PBR lighting loop.
//!
//! Projection (Bevy's, verified in `bevy_pbr-0.20.1`
//! `render/pbr_lighting.wesl`):
//! * spot — perspective from the light: the texture spans the square
//!   that bounds the outer cone;
//! * directional — orthographic along the light: one texture tile
//!   covers `size` metres (the engine scales the light's transform by
//!   `size / 2`; Bevy reads only the rotation for lighting and
//!   cascades), tiled across the world or a single tile centred on the
//!   light's translation (`tiled`, `center`);
//! * point — a cubemap: by default the engine bakes the SAME mask onto
//!   all six faces (`SequenceHorizontal` layout), so the pattern repeats
//!   around the light with seams at the cube edges. WP8: `layout =
//!   "cross"` / `"equirect"` resample a horizontal-cross or an
//!   equirectangular source into the six faces instead.
//!
//! Determinism: the bake is f32 + `libm` math over decoded texels or a
//! pattern bake (itself deterministic).

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use serde::Deserialize;
use std::path::{Path, PathBuf};

use crate::pattern::{PatternDto, PatternOutput};
use crate::scene_file::FlexF32;
use crate::texture::{Channel, ColorSpace, Pixels, Wrap};

#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CookieDto {
    /// Image file, relative to the file that declares it (the scene
    /// file or an `[[include]]` fragment). Exactly one of `path` /
    /// `[light.cookie.pattern]`.
    #[serde(default)]
    pub path: Option<String>,
    /// Procedural pattern source.
    #[serde(default)]
    pub pattern: Option<PatternDto>,
    /// Pattern source only: which output is the mask — `mask`
    /// (default) | `height` | `roughness` | `color` (luma).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::pattern::VALID_OUTPUTS))))]
    pub output: Option<String>,
    /// File source only: channel carrying the mask, `r` | `g` | `b` |
    /// `a` | `luma` (default `luma`).
    #[serde(default)]
    pub channel: Option<String>,
    /// File source only: `linear` (default) | `srgb`.
    #[serde(default)]
    pub color_space: Option<String>,
    /// Mask repeats across the projection, per axis (default [1, 1]).
    #[serde(default)]
    pub scale: Option<[FlexF32; 2]>,
    /// Mask offset in mask units (default [0, 0]).
    #[serde(default)]
    pub offset: Option<[FlexF32; 2]>,
    /// Mask rotation in degrees about the projection centre.
    #[serde(default)]
    pub rotation: Option<FlexF32>,
    /// How the mask repeats outside [0, 1] after scale/offset/rotation:
    /// `repeat` (default) | `clamp` | `mirror`.
    #[serde(default)]
    pub wrap: Option<String>,
    /// Contrast about 0.5 (0..=16, default 1): v' = (v - 0.5) * c + 0.5.
    #[serde(default)]
    pub contrast: Option<FlexF32>,
    /// `true` = 1 - v (after contrast).
    #[serde(default)]
    pub invert: Option<bool>,
    /// 0..=1, default 1: lerp from an open light (1) to the mask.
    #[serde(default)]
    pub strength: Option<FlexF32>,
    /// Baked cookie size, texels per edge (16..=2048, default 512).
    #[serde(default)]
    pub resolution: Option<u32>,
    /// Directional only: metres covered by one mask tile [x, y]
    /// (default [8, 8]).
    #[serde(default)]
    pub size: Option<[FlexF32; 2]>,
    /// Directional only: `true` (default) tiles the mask across the
    /// world; `false` = one tile centred on `center`, dark outside.
    #[serde(default)]
    pub tiled: Option<bool>,
    /// Directional only: world point the tile grid is anchored on
    /// (default origin).
    #[serde(default)]
    pub center: Option<[FlexF32; 3]>,
    /// `true` = also build the mask as shadow-only geometry, so the
    /// volumetric shaft is cut by the pattern (see `occludes` in
    /// `LightCookie`). Default false. Requires `volumetric = true` on
    /// the same light (checked in `convert`, not here — this function
    /// does not know the light's flags).
    #[serde(default)]
    pub occludes: Option<bool>,
    /// Point lights only (WP8): how the source maps onto the six cube
    /// faces. `repeat` (default) = the same mask on every face (seams at
    /// the cube edges); `cross` = the source is a horizontal-cross
    /// cubemap (4 x 3 faces, Bevy's `CubemapLayout::CrossHorizontal`
    /// arrangement as its shader samples it); `equirect` = the source is
    /// an equirectangular (longitude x latitude, 2 : 1) image. `cross` /
    /// `equirect` take no scale / offset / rotation / wrap / flip_u / flip_v.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_COOKIE_LAYOUTS))))]
    pub layout: Option<String>,
    /// `true` mirrors the baked mask along its U axis (WP8), any light
    /// kind, layout `repeat` only. Default false (unchanged). Measured
    /// for a straight-down directional light seen from above with -Z at
    /// the top of the frame: the image lands rotated 180 degrees (U and
    /// V both mirrored, Bevy's `vec2(-0.5, 0.5)` projection plus the
    /// light's look rotation); `flip_u = true` + `flip_v = true` make it
    /// read as authored.
    #[serde(default)]
    pub flip_u: Option<bool>,
    /// `true` mirrors the baked mask along its V axis (WP8). Default false.
    #[serde(default)]
    pub flip_v: Option<bool>,
    /// `true` = bake the cookie in RGB instead of one greyscale channel.
    /// The baked mask carries independent R, G, B; the fog and surface
    /// shaders sample `.rgb` (fork). Default `false`.
    #[serde(default)]
    pub color: Option<bool>,
}

/// Valid `[light.cookie] layout` values (WP8).
pub const VALID_COOKIE_LAYOUTS: &str = "repeat, cross, equirect";

/// Point-cookie face layout (WP8; see `CookieDto::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Repeat,
    Cross,
    Equirect,
}

/// Face `f` (Bevy's order +x -x +y -y -z +z, the `SequenceHorizontal`
/// columns the bake writes) at face UV (`u`, `v`) in [0, 1]: the
/// light-local direction Bevy's `cubemap_uv` (`pbr_lighting.wesl`) maps
/// to that face texel. Exact inverse of its per-face table, with
/// a = 2u - 1, b = 2v - 1 and the major axis set to +-1.
fn face_direction(f: usize, u: f32, v: f32) -> [f32; 3] {
    let (a, b) = (2.0 * u - 1.0, 2.0 * v - 1.0);
    match f {
        0 => [1.0, -b, a],   // +X: uv = (z, -y) / x
        1 => [-1.0, -b, -a], // -X: uv = (-z, -y) / -x
        2 => [a, 1.0, -b],   // +Y: uv = (x, -z) / y
        3 => [a, -1.0, b],   // -Y: uv = (x, z) / -y
        4 => [a, -b, -1.0],  // -Z: uv = (x, -y) / -z
        _ => [a, b, 1.0],    // +Z: uv = (x, y) / z
    }
}

/// Face `f`'s cell (column, row) in a horizontal-cross image, from the
/// nibble tables of Bevy's `cubemap_uv` for `CUBEMAP_TYPE_CROSS_HORIZONTAL`
/// (x = 0x131102, y = 0x112011). The shader, not the enum's doc comment,
/// is what samples, so the shader's table is the reference.
fn cross_cell(f: usize) -> (f32, f32) {
    (((0x131102u32 >> (4 * f)) & 0xF) as f32, ((0x112011u32 >> (4 * f)) & 0xF) as f32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookieLightKind {
    Point,
    Directional,
    Spot,
}

/// A resolved cookie: the baked mask plus the directional projection
/// knobs (unused on point / spot lights).
#[derive(Clone, Debug, PartialEq)]
pub struct LightCookie {
    /// Baked mask, linear; R = G = B unless `color`, when R, G, B are independent
    /// (RGBA16, square for spot / directional; 6 faces side by side for point).
    pub mask: Pixels,
    pub source: String,
    pub size: [f32; 2],
    pub tiled: bool,
    pub center: [f32; 3],
    /// `true` = also build the mask as shadow-only geometry, so the
    /// volumetric shaft is cut by the pattern.
    pub occludes: bool,
    /// `true` = the mask was baked in RGB (`color = true` on the dto).
    pub color: bool,
    /// Loop 14: resolved image file (`base_dir`-joined,
    /// NOT canonicalized — collection canonicalizes it). `Some` for a
    /// file source, `None` for a pattern source.
    pub image_path: Option<PathBuf>,
}

pub fn resolve_cookie(
    dto: &CookieDto,
    kind: CookieLightKind,
    base_dir: Option<&Path>,
    ctx: &str,
) -> Result<LightCookie, String> {
    let ranged = |label: &str, v: Option<FlexF32>, lo: f32, hi: f32, def: f32| -> Result<f32, String> {
        match v {
            None => Ok(def),
            Some(f) if f.0.is_finite() && f.0 >= lo && f.0 <= hi => Ok(f.0),
            Some(f) => Err(format!("{ctx} {label} must be finite and in [{lo}, {hi}], got {}", f.0)),
        }
    };
    let finite2 = |label: &str, v: Option<[FlexF32; 2]>, def: [f32; 2]| -> Result<[f32; 2], String> {
        match v {
            None => Ok(def),
            Some([a, b]) if a.0.is_finite() && b.0.is_finite() => Ok([a.0, b.0]),
            Some([a, b]) => Err(format!("{ctx} {label} must be finite, got [{}, {}]", a.0, b.0)),
        }
    };
    // Error 1 (first check in this function): `channel` selects one
    // channel, which contradicts an RGB bake. It fires on either
    // source and wins over every other `resolve_cookie` violation;
    // only `convert`'s PBR-only cookie check (which runs before this
    // function is called) beats it.
    if dto.color == Some(true) && dto.channel.is_some() {
        return Err(format!("{ctx} channel conflicts with color = true (channel selects one channel, color bakes RGB); remove channel"));
    }
    if kind != CookieLightKind::Directional {
        for (k, set) in [
            ("size", dto.size.is_some()),
            ("tiled", dto.tiled.is_some()),
            ("center", dto.center.is_some()),
        ] {
            if set {
                return Err(format!(
                    "{ctx} {k} only applies to a directional light's cookie (spot / point cookies are projected from the light itself); remove {k}"
                ));
            }
        }
    }
    let scale = finite2("scale", dto.scale, [1.0, 1.0])?;
    if scale[0] == 0.0 || scale[1] == 0.0 {
        return Err(format!("{ctx} scale must be non-zero on both axes, got {scale:?}"));
    }
    let offset = finite2("offset", dto.offset, [0.0, 0.0])?;
    for (k, v) in [("scale", scale), ("offset", offset)] {
        if v.iter().any(|c| c.abs() > crate::texture::MAX_UV_PLACEMENT) {
            return Err(format!(
                "{ctx} {k} must be within +/-{} on both axes (larger values only alias the texture), got {v:?}",
                crate::texture::MAX_UV_PLACEMENT
            ));
        }
    }
    let rotation = match dto.rotation {
        None => 0.0,
        Some(f) if f.0.is_finite() => f.0,
        Some(f) => return Err(format!("{ctx} rotation must be finite, got {}", f.0)),
    };
    let wrap = match dto.wrap.as_deref() {
        None => Wrap::Repeat,
        Some(s) => Wrap::parse(s)
            .ok_or_else(|| format!("{ctx} unknown wrap {s:?}; valid: repeat, clamp, mirror"))?,
    };
    let contrast = ranged("contrast", dto.contrast, 0.0, 16.0, 1.0)?;
    let strength = ranged("strength", dto.strength, 0.0, 1.0, 1.0)?;
    let invert = dto.invert.unwrap_or(false);
    let resolution = match dto.resolution {
        None => 512,
        Some(r) if (16..=2048).contains(&r) => r,
        Some(r) => return Err(format!("{ctx} resolution must be an integer in 16..=2048, got {r}")),
    };
    let size = finite2("size", dto.size, [8.0, 8.0])?;
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return Err(format!("{ctx} size must be > 0 metres on both axes, got {size:?}"));
    }
    let center = match dto.center {
        None => [0.0, 0.0, 0.0],
        Some(c) if c.iter().all(|v| v.0.is_finite()) => [c[0].0, c[1].0, c[2].0],
        Some(_) => return Err(format!("{ctx} center must be finite")),
    };

    let layout = match dto.layout.as_deref() {
        None => Layout::Repeat,
        Some(_) if kind != CookieLightKind::Point => {
            return Err(format!(
                "{ctx} layout only applies to a point light's cookie (it maps the source onto the six cube faces); remove layout"
            ));
        }
        Some("repeat") => Layout::Repeat,
        Some("cross") => Layout::Cross,
        Some("equirect") => Layout::Equirect,
        Some(s) => {
            return Err(format!("{ctx} unknown layout {s:?}; valid: {VALID_COOKIE_LAYOUTS}"));
        }
    };
    if layout != Layout::Repeat {
        for (k, set) in [
            ("scale", dto.scale.is_some()),
            ("offset", dto.offset.is_some()),
            ("rotation", dto.rotation.is_some()),
            ("wrap", dto.wrap.is_some()),
            ("flip_u", dto.flip_u.is_some()),
            ("flip_v", dto.flip_v.is_some()),
        ] {
            if set {
                return Err(format!(
                    "{ctx} {k} does not apply with layout = {:?} (the layout fixes where every face reads the source); remove {k}",
                    dto.layout.as_deref().unwrap_or_default()
                ));
            }
        }
    }
    let (flip_u, flip_v) = (dto.flip_u.unwrap_or(false), dto.flip_v.unwrap_or(false));
    // Cross faces must not bleed into the neighbouring cell or across
    // the image edge; equirect wraps in longitude (latitude is clamped
    // to the texel centres below).
    let wrap = match layout {
        Layout::Repeat | Layout::Equirect => wrap,
        Layout::Cross => Wrap::Clamp,
    };

    // Source -> a scalar sampler over [0, 1]^2 texel space.
    let (pixels, channel, space, source, image_path) = match (&dto.path, &dto.pattern) {
        (Some(_), Some(_)) => {
            return Err(format!(
                "{ctx} gives both `path` and [light.cookie.pattern]; a cookie reads one source — remove one"
            ));
        }
        (None, None) => {
            return Err(format!(
                "{ctx} needs a source: `path` (image file, relative to the scene file) or a [light.cookie.pattern] table"
            ));
        }
        (Some(path), None) => {
            if dto.output.is_some() {
                return Err(format!("{ctx} output only applies to a pattern source; remove output"));
            }
            let channel = match dto.channel.as_deref() {
                None => Channel::Luma,
                Some(s) => Channel::parse(s)
                    .ok_or_else(|| format!("{ctx} unknown channel {s:?}; valid: r, g, b, a, luma"))?,
            };
            let space = match dto.color_space.as_deref() {
                None | Some("linear") => ColorSpace::Linear,
                Some("srgb") => ColorSpace::Srgb,
                Some(s) => return Err(format!("{ctx} unknown color_space {s:?}; valid: srgb, linear")),
            };
            let resolved = match base_dir {
                Some(b) => b.join(path),
                None => PathBuf::from(path),
            };
            let pixels = crate::texture::decode_file(&resolved).map_err(|e| {
                format!("{ctx} path {path:?}: {e} (cookie paths resolve relative to the directory of the file that declares them)")
            })?;
            (pixels, channel, space, format!("file {path}"), Some(resolved))
        }
        (None, Some(p)) => {
            if dto.channel.is_some() || dto.color_space.is_some() {
                return Err(format!(
                    "{ctx} channel / color_space only apply to a file source (a pattern output has a fixed encoding); remove them"
                ));
            }
            let output = match dto.output.as_deref() {
                None => PatternOutput::Mask,
                Some(s) => PatternOutput::parse(s).ok_or_else(|| {
                    format!("{ctx} unknown output {s:?}; valid: {}", crate::pattern::VALID_OUTPUTS)
                })?,
            };
            // Error 2: `mask` / `height` / `roughness` outputs are
            // scalar by construction (only `color` carries RGB), so a
            // pattern source with `color = true` needs `output = "color"`.
            if dto.color == Some(true) && output != PatternOutput::Color {
                return Err(format!("{ctx} color = true needs output = \"color\", got {:?} (mask / height / roughness are scalar)", dto.output));
            }
            let spec = crate::pattern::resolve_pattern(p, &format!("{ctx}.pattern]"))?;
            let images = spec.bake();
            let (channel, space) = if output == PatternOutput::Color {
                (Channel::Luma, ColorSpace::Srgb)
            } else {
                (Channel::R, ColorSpace::Linear)
            };
            (images.get(output).clone(), channel, space, format!("pattern {} ({})", spec.kind.name(), output.name()), None)
        }
    };

    match layout {
        Layout::Cross if pixels.width as u64 * 3 != pixels.height as u64 * 4 => {
            return Err(format!(
                "{ctx} layout = \"cross\" needs a 4:3 horizontal-cross image (4 x 3 square faces), got {}x{}",
                pixels.width, pixels.height
            ));
        }
        Layout::Equirect if pixels.width as u64 != pixels.height as u64 * 2 => {
            return Err(format!(
                "{ctx} layout = \"equirect\" needs a 2:1 equirectangular image, got {}x{}",
                pixels.width, pixels.height
            ));
        }
        _ => {}
    }
    let value_at = |x: i64, y: i64| -> f32 {
        let (w, h) = (pixels.width as i64, pixels.height as i64);
        let xi = wrap.index(x, w);
        let yi = wrap.index(y, h);
        let i = (yi * pixels.width as usize + xi) * 4;
        let lin = |v: u16| -> f32 {
            let f = v as f32 / 65535.0;
            match space {
                ColorSpace::Srgb => crate::texture::srgb_to_linear(f),
                ColorSpace::Linear => f,
            }
        };
        let t = &pixels.data[i..i + 4];
        match channel {
            Channel::R => lin(t[0]),
            Channel::G => lin(t[1]),
            Channel::B => lin(t[2]),
            Channel::A => t[3] as f32 / 65535.0,
            Channel::Luma => 0.2126 * lin(t[0]) + 0.7152 * lin(t[1]) + 0.0722 * lin(t[2]),
        }
    };
    // Bilinear sample of the source at mask UV (u, v), texel centres at
    // (i + 0.5) / w.
    let sample = |u: f32, v: f32| -> f32 {
        let x = u * pixels.width as f32 - 0.5;
        let y = v * pixels.height as f32 - 0.5;
        let x0 = libm::floorf(x);
        let y0 = libm::floorf(y);
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        // Saturating: `as i64` saturates on huge coordinates and a
        // plain `+ 1` would then overflow (WP8 bound; identical below).
        let (x1, y1) = (x0.saturating_add(1), y0.saturating_add(1));
        let a = value_at(x0, y0) + (value_at(x1, y0) - value_at(x0, y0)) * fx;
        let b = value_at(x0, y1) + (value_at(x1, y1) - value_at(x0, y1)) * fx;
        a + (b - a) * fy
    };
    // RGB counterpart of `value_at`: linearised R, G, B, no A lane.
    // The scalar `value_at` above is untouched; this closure is used
    // only when `color = true` (there `channel` is absent by error 1,
    // so there is no channel to interpret on this path).
    let value_at_rgb = |x: i64, y: i64| -> [f32; 3] {
        let (w, h) = (pixels.width as i64, pixels.height as i64);
        let xi = wrap.index(x, w);
        let yi = wrap.index(y, h);
        let i = (yi * pixels.width as usize + xi) * 4;
        let lin = |v: u16| -> f32 {
            let f = v as f32 / 65535.0;
            match space {
                ColorSpace::Srgb => crate::texture::srgb_to_linear(f),
                ColorSpace::Linear => f,
            }
        };
        let t = &pixels.data[i..i + 4];
        [lin(t[0]), lin(t[1]), lin(t[2])]
    };
    // Bilinear sample of the source in RGB: the same interpolation as
    // `sample`, applied lane-wise.
    let sample_rgb = |u: f32, v: f32| -> [f32; 3] {
        let x = u * pixels.width as f32 - 0.5;
        let y = v * pixels.height as f32 - 0.5;
        let x0 = libm::floorf(x);
        let y0 = libm::floorf(y);
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (x1, y1) = (x0.saturating_add(1), y0.saturating_add(1));
        let a = value_at_rgb(x0, y0);
        let b = value_at_rgb(x1, y0);
        let c = value_at_rgb(x0, y1);
        let d = value_at_rgb(x1, y1);
        let mut out = [0.0f32; 3];
        for k in 0..3 {
            let top = a[k] + (b[k] - a[k]) * fx;
            let bot = c[k] + (d[k] - c[k]) * fx;
            out[k] = top + (bot - top) * fy;
        }
        out
    };
    let (s, c) = (
        libm::sinf(rotation.to_radians()),
        libm::cosf(rotation.to_radians()),
    );
    let n = resolution as usize;
    let src_h = pixels.height as f32;
    // Mask UV that face `f`'s texel (i, j) reads. `repeat` ignores `f`
    // (every face is the same) and is the pre-WP8 arithmetic exactly.
    let mask_uv = |f: usize, i: usize, j: usize| -> (f32, f32) {
        match layout {
            Layout::Repeat => {
                let i = if flip_u { n - 1 - i } else { i };
                let j = if flip_v { n - 1 - j } else { j };
                // Projection UV about the centre -> mask UV:
                // m = offset + rotate(rotation) * (scale * (uv - 0.5)) + 0.5.
                let du = ((i as f32 + 0.5) / n as f32 - 0.5) * scale[0];
                let dv = ((j as f32 + 0.5) / n as f32 - 0.5) * scale[1];
                (c * du - s * dv + 0.5 + offset[0], s * du + c * dv + 0.5 + offset[1])
            }
            Layout::Cross => {
                let (cx, cy) = cross_cell(f);
                (
                    (cx + (i as f32 + 0.5) / n as f32) / 4.0,
                    (cy + (j as f32 + 0.5) / n as f32) / 3.0,
                )
            }
            Layout::Equirect => {
                // Longitude 0 (u = 0.5) looks down the light's -Z,
                // u grows toward +X; the top row is +Y (latitude +90).
                let d = face_direction(f, (i as f32 + 0.5) / n as f32, (j as f32 + 0.5) / n as f32);
                let len = libm::sqrtf(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
                let lon = libm::atan2f(d[0], -d[2]);
                let lat = libm::asinf((d[1] / len).clamp(-1.0, 1.0));
                let u = 0.5 + lon / (2.0 * core::f32::consts::PI);
                let v = (0.5 - lat / core::f32::consts::PI).clamp(0.5 / src_h, 1.0 - 0.5 / src_h);
                (u, v)
            }
        }
    };
    // Distinct face bakes: one shared face for `repeat`, six otherwise.
    let distinct = if layout == Layout::Repeat { 1 } else { 6 };
    if dto.color == Some(true) {
        // RGB bake (new code, used only when `color = true`). The
        // scalar path below is untouched. Contrast / invert / strength
        // apply per channel in the same order as the scalar path, and
        // quantise applies per lane with the same step. The face
        // buffer is `Vec<[u16; 3]>`.
        let mut face_rgb = vec![[0u16; 3]; distinct * n * n];
        for f in 0..distinct {
        for j in 0..n {
            for i in 0..n {
                let (mu, mv) = mask_uv(f, i, j);
                let v = sample_rgb(mu, mv);
                let mut q = [0u16; 3];
                for k in 0..3 {
                    let mut vk = v[k];
                    vk = ((vk - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
                    if invert {
                        vk = 1.0 - vk;
                    }
                    vk = 1.0 - strength + strength * vk;
                    q[k] = (vk.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                }
                face_rgb[(f * n + j) * n + i] = q;
            }
        }
        }
        let faces = if kind == CookieLightKind::Point { 6 } else { 1 };
        let w = n * faces;
        let mut data = vec![0u16; w * n * 4];
        for f in 0..faces {
            for j in 0..n {
                for i in 0..n {
                    let fs = if distinct == 1 { 0 } else { f };
                    let v = face_rgb[(fs * n + j) * n + i];
                    let o = (j * w + f * n + i) * 4;
                    data[o] = v[0];
                    data[o + 1] = v[1];
                    data[o + 2] = v[2];
                    data[o + 3] = 65535;
                }
            }
        }
        return Ok(LightCookie {
            mask: Pixels {
                width: w as u32,
                height: n as u32,
                data,
            },
            source,
            size,
            tiled: dto.tiled.unwrap_or(true),
            center,
            occludes: dto.occludes.unwrap_or(false),
            color: dto.color.unwrap_or(false),
            image_path,
        });
    }
    let mut face = vec![0u16; distinct * n * n];
    for f in 0..distinct {
    for j in 0..n {
        for i in 0..n {
            let (mu, mv) = mask_uv(f, i, j);
            let mut v = sample(mu, mv);
            v = ((v - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
            if invert {
                v = 1.0 - v;
            }
            v = 1.0 - strength + strength * v;
            face[(f * n + j) * n + i] = (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        }
    }
    }
    let faces = if kind == CookieLightKind::Point { 6 } else { 1 };
    let w = n * faces;
    let mut data = vec![0u16; w * n * 4];
    for f in 0..faces {
        for j in 0..n {
            for i in 0..n {
                let fs = if distinct == 1 { 0 } else { f };
                let v = face[(fs * n + j) * n + i];
                let o = (j * w + f * n + i) * 4;
                data[o] = v;
                data[o + 1] = v;
                data[o + 2] = v;
                data[o + 3] = 65535;
            }
        }
    }
    Ok(LightCookie {
        mask: Pixels {
            width: w as u32,
            height: n as u32,
            data,
        },
        source,
        size,
        tiled: dto.tiled.unwrap_or(true),
        center,
        occludes: dto.occludes.unwrap_or(false),
        color: dto.color.unwrap_or(false),
        image_path,
    })
}

/// MCP `describe_scene` view of a light's cookie (null when unset).
/// `size` / `tiled` / `center` are directional-only, null otherwise.
#[allow(dead_code)] // used by the mcp binary only
pub fn describe(c: Option<&LightCookie>, directional: bool) -> serde_json::Value {
    match c {
        None => serde_json::Value::Null,
        Some(c) => serde_json::json!({
            "source": c.source,
            "resolution": c.mask.height,
            "size": directional.then_some(c.size),
            "tiled": directional.then_some(c.tiled),
            "center": directional.then_some(c.center),
            "occludes": c.occludes,
            "color": c.color,
        }),
    }
}

impl LightCookie {
    /// The GPU texture (R8-equivalent data in Rgba8Unorm; Bevy reads R).
    pub fn image(&self) -> Image {
        let n = (self.mask.width * self.mask.height) as usize;
        let mut data = vec![0u8; n * 4];
        if self.color {
            for i in 0..n {
                for k in 0..3 {
                    data[i * 4 + k] =
                        ((self.mask.data[i * 4 + k] as u32 * 255 + 32767) / 65535) as u8;
                }
                data[i * 4 + 3] = 255;
            }
        } else {
            for i in 0..n {
                let v = ((self.mask.data[i * 4] as u32 * 255 + 32767) / 65535) as u8;
                data[i * 4] = v;
                data[i * 4 + 1] = v;
                data[i * 4 + 2] = v;
                data[i * 4 + 3] = 255;
            }
        }
        let mut img = Image::new(
            Extent3d {
                width: self.mask.width,
                height: self.mask.height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::RENDER_WORLD,
        );
        img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::ClampToEdge,
            address_mode_v: ImageAddressMode::ClampToEdge,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            ..Default::default()
        });
        img
    }

    /// The shadow-pass textures for this mask: one image for a spot /
    /// directional light, six (one per cubemap face, in image column
    /// order +x -x +y -y -z +z) for a point light. Each is Rgba8Unorm,
    /// RGB = 255, A = 255 - mask (the BLOCKAGE: the shadow prepass
    /// discards alpha < cutoff, so alpha must be 1 - mask, not the
    /// mask). Same sampler as `image()` (Linear, ClampToEdge). The
    /// per-kind flips of §2.7 are applied here, so the quad's mesh uv
    /// samples the same mask value the cookie projection gives for
    /// that ray: spot — no flip; directional — 180-degree rotation
    /// (both axes); point faces — [flip-U, flip-U, flip-V, flip-V,
    /// flip-U, flip-V] in column order.
    pub fn occlusion_images(&self, kind: CookieLightKind) -> Vec<Image> {
        let n = self.mask.height as usize;
        let w = self.mask.width as usize;
        // Mask value of face `face` at texel (i, j), in 0..=255 with
        // the same rounding `image()` uses. The value is the cookie's
        // luma (Rec.709), so a colour cookie occludes by its
        // brightness; for a greyscale texel (R = G = B) the formula
        // returns the mask value exactly.
        let v8 = |face: usize, i: usize, j: usize| -> u8 {
            let o = (j * w + face * n + i) * 4;
            let r = self.mask.data[o];
            let g = self.mask.data[o + 1];
            let b = self.mask.data[o + 2];
            // All arithmetic in f32; products and additions evaluated left to right.
            // The `+ 0.5` then truncating `as u16` cast is round-to-nearest; the cast
            // saturates, so the white case (65535.0 + 0.5) stays 65535.
            let luma_u16: u16 =
                (0.2126f32 * r as f32 + 0.7152f32 * g as f32 + 0.0722f32 * b as f32 + 0.5f32)
                    as u16;
            ((luma_u16 as u32 * 255 + 32767) / 65535) as u8 // integer division, truncating
        };
        let build = |face: usize, flip_u: bool, flip_v: bool| -> Image {
            let mut data = vec![0u8; n * n * 4];
            for j in 0..n {
                for i in 0..n {
                    let si = if flip_u { n - 1 - i } else { i };
                    let sj = if flip_v { n - 1 - j } else { j };
                    let o = (j * n + i) * 4;
                    data[o] = 255;
                    data[o + 1] = 255;
                    data[o + 2] = 255;
                    data[o + 3] = 255 - v8(face, si, sj);
                }
            }
            let mut img = Image::new(
                Extent3d {
                    width: n as u32,
                    height: n as u32,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                data,
                TextureFormat::Rgba8Unorm,
                RenderAssetUsages::RENDER_WORLD,
            );
            img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::ClampToEdge,
                address_mode_v: ImageAddressMode::ClampToEdge,
                mag_filter: ImageFilterMode::Linear,
                min_filter: ImageFilterMode::Linear,
                ..Default::default()
            });
            img
        };
        match kind {
            CookieLightKind::Spot => vec![build(0, false, false)],
            CookieLightKind::Directional => vec![build(0, true, true)],
            CookieLightKind::Point => {
                // Flip per face, in image column order
                // +X -X +Y -Y -Z +Z (§2.7).
                let flips = [
                    (true, false),
                    (true, false),
                    (false, true),
                    (false, true),
                    (true, false),
                    (false, true),
                ];
                flips
                    .iter()
                    .enumerate()
                    .map(|(f, &(fu, fv))| build(f, fu, fv))
                    .collect()
            }
        }
    }
}

/// Directional occlusion placement: given the cookie (center/size),
/// the light travel direction (unit) and the fog box (center/size),
/// returns (required tile size, quad centre in world space). The
/// required size is twice the largest |light-local x| / |y| over the
/// eight fog-box corners (the projection onto the quad plane along
/// the light preserves light-local x/y); the quad centre is the
/// point on the light axis through `center` at the boundary depth
/// z_q = max over the corners of light-local z (the fog box's
/// light-side support depth), i.e. centre - z_q * travel. The quad
/// plane through that centre is in front of the whole fog box, and
/// the quad is centred on the axis, so there is no pattern shift
/// (§2.7 directional derivation).
pub fn directional_occlusion_placement(
    cookie: &LightCookie,
    travel: [f32; 3],
    fog_center: [f32; 3],
    fog_size: [f32; 3],
) -> ([f32; 2], [f32; 3]) {
    let rot = Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::from_array(travel));
    let inv = rot.inverse();
    let mut max_x = 0.0f32;
    let mut max_y = 0.0f32;
    let mut z_q = f32::NEG_INFINITY;
    for sx in [-1.0f32, 1.0] {
        for sy in [-1.0f32, 1.0] {
            for sz in [-1.0f32, 1.0] {
                let p = Vec3::new(
                    fog_center[0] + sx * fog_size[0] * 0.5,
                    fog_center[1] + sy * fog_size[1] * 0.5,
                    fog_center[2] + sz * fog_size[2] * 0.5,
                );
                let l = inv * (p - Vec3::from_array(cookie.center));
                max_x = max_x.max(l.x.abs());
                max_y = max_y.max(l.y.abs());
                z_q = z_q.max(l.z);
            }
        }
    }
    let centre = Vec3::from_array(cookie.center) - z_q * Vec3::from_array(travel);
    ([2.0 * max_x, 2.0 * max_y], centre.to_array())
}

/// Mask distance for a spot / point light: d = clamp(0.1 * range,
/// 0.25, 1.0) (§2.8). `range` is the resolved range (authored, else
/// 20.0 — never 0: convert already rejects range <= 0).
pub fn occlusion_distance(range: f32) -> f32 {
    (0.1 * range).clamp(0.25, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dto() -> CookieDto {
        CookieDto {
            path: None,
            pattern: None,
            output: None,
            channel: None,
            color_space: None,
            scale: None,
            offset: None,
            rotation: None,
            wrap: None,
            contrast: None,
            invert: None,
            strength: None,
            resolution: Some(32),
            size: None,
            tiled: None,
            center: None,
            layout: None,
            flip_u: None,
            flip_v: None,
            occludes: None,
            color: None,
        }
    }

    fn grid() -> PatternDto {
        toml::from_str("kind = \"grid\"\nresolution = 32\ngap_width = 0.2\n").unwrap()
    }

    fn color_grid() -> PatternDto {
        toml::from_str(
            "kind = \"grid\"\nresolution = 32\ngap_width = 0.2\ncell_color = [255, 0, 0]\ngap_color = [0, 0, 255]\n",
        )
        .unwrap()
    }

    /// A 1x1 `LightCookie` mask built directly (occlusion tests).
    fn cookie_1x1(rgb: [u16; 3]) -> LightCookie {
        LightCookie {
            mask: Pixels {
                width: 1,
                height: 1,
                data: vec![rgb[0], rgb[1], rgb[2], 65535],
            },
            source: "test".to_string(),
            size: [8.0, 8.0],
            tiled: true,
            center: [0.0, 0.0, 0.0],
            occludes: false,
            color: false,
            image_path: None,
        }
    }

    #[test]
    fn pattern_cookie_bakes_and_strength_opens_it() {
        let mut d = dto();
        d.pattern = Some(grid());
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert_eq!((c.mask.width, c.mask.height), (32, 32));
        let vals: Vec<u16> = c.mask.data.chunks_exact(4).map(|t| t[0]).collect();
        assert!(vals.iter().any(|&v| v == 0) && vals.iter().any(|&v| v == 65535));
        d.strength = Some(FlexF32(0.0));
        let open = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert!(open.mask.data.chunks_exact(4).all(|t| t[0] == 65535));
        d.strength = None;
        d.invert = Some(true);
        let inv = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert_eq!(inv.mask.data[0], 65535 - c.mask.data[0]);
        // Point lights get six identical faces.
        d.invert = None;
        let p = resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap();
        assert_eq!((p.mask.width, p.mask.height), (32 * 6, 32));
        // Deterministic.
        assert_eq!(c, resolve_cookie(&{ let mut e = dto(); e.pattern = Some(grid()); e }, CookieLightKind::Spot, None, "t").unwrap());
    }

    #[test]
    fn cookie_validation() {
        let e = |d: CookieDto, k: CookieLightKind| resolve_cookie(&d, k, None, "t").unwrap_err();
        assert!(e(dto(), CookieLightKind::Spot).contains("needs a source"));
        let mut d = dto();
        d.pattern = Some(grid());
        d.path = Some("x.png".into());
        assert!(e(d, CookieLightKind::Spot).contains("both"));
        let mut d = dto();
        d.pattern = Some(grid());
        d.size = Some([FlexF32(4.0), FlexF32(4.0)]);
        assert!(e(d, CookieLightKind::Spot).contains("only applies to a directional"));
        let mut d = dto();
        d.pattern = Some(grid());
        d.channel = Some("r".into());
        assert!(e(d, CookieLightKind::Directional).contains("file source"));
        let mut d = dto();
        d.path = Some("assets/textures/missing.png".into());
        assert!(e(d, CookieLightKind::Spot).contains("cannot read image"));
        let mut d = dto();
        d.pattern = Some(grid());
        d.contrast = Some(FlexF32(-1.0));
        assert!(e(d, CookieLightKind::Spot).contains("contrast"));
        let mut d = dto();
        d.pattern = Some(grid());
        d.output = Some("albedo".into());
        assert!(e(d, CookieLightKind::Spot).contains("unknown output"));
        let mut d = dto();
        d.path = Some("assets/textures/test-tiles.png".into());
        let ok = resolve_cookie(&d, CookieLightKind::Directional, None, "t").unwrap();
        assert_eq!(ok.size, [8.0, 8.0]);
        assert!(ok.tiled);
    }

    #[test]
    fn placement_moves_the_mask() {
        // Two stripes along x; rotating the placement by 90 degrees
        // turns them to vary along y instead.
        let mut d = dto();
        d.pattern = Some(toml::from_str("kind = \"stripes\"\ncells = [2, 1]\nresolution = 32\ngap_width = 0.3\n").unwrap());
        let base = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        d.rotation = Some(FlexF32(90.0));
        let rot = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert_ne!(base.mask, rot.mask);
        let col = |c: &LightCookie, x: usize, y: usize| c.mask.data[(y * 32 + x) * 4];
        // Unrotated stripes vary along x and are constant along y.
        assert_eq!(col(&base, 3, 0), col(&base, 3, 31));
        // Rotated stripes are constant along x instead.
        assert_eq!(col(&rot, 0, 3), col(&rot, 31, 3));
    }

    fn scene(style: &str, lights: &str) -> String {
        format!(
            "name = \"t\"\nstyle = \"{style}\"\nduration_frames = 1\n{lights}\n[[entity]]\nname = \"g\"\nshape = \"plane\"\nsize = [4.0, 4.0]\nposition = [0.0, 0.0, 0.0]\ncolor = [200, 200, 200]\n"
        )
    }

    const SPOT: &str = "[[light]]\nkind = \"spot\"\nposition = [0.0, 3.0, 0.0]\ndirection = [0.0, -2.0, 0.0]\nintensity = 1000.0\n";

    #[test]
    fn spot_lights_parse_with_defaults_and_cookies() {
        use crate::scene_file::{parse_scene_text, LightKind};
        let p = parse_scene_text(&scene("pbr", SPOT), "inline").unwrap();
        let l = &p.lights[0];
        assert_eq!(l.kind, LightKind::Spot);
        assert_eq!(l.direction, Some([0.0, -1.0, 0.0]));
        assert_eq!((l.inner_angle, l.outer_angle, l.range), (Some(0.0), Some(45.0), None));
        assert!(l.cookie.is_none());
        let s = format!("{SPOT}inner_angle = 10\nouter_angle = 30\nrange = 8\n[light.cookie]\nresolution = 32\n[light.cookie.pattern]\nkind = \"grid\"\nresolution = 32\n");
        let p = parse_scene_text(&scene("pbr", &s), "inline").unwrap();
        let l = &p.lights[0];
        assert_eq!((l.inner_angle, l.outer_angle, l.range), (Some(10.0), Some(30.0), Some(8.0)));
        assert_eq!(l.cookie.as_ref().unwrap().mask.width, 32);
        // Point and directional cookies parse too.
        let pt = "[[light]]\nkind = \"point\"\nposition = [0.0, 3.0, 0.0]\nintensity = 1000.0\nrange = 5\n[light.cookie]\nresolution = 16\npath = \"assets/textures/test-stripes.png\"\n";
        let p = parse_scene_text(&scene("pbr", pt), "inline").unwrap();
        assert_eq!(p.lights[0].cookie.as_ref().unwrap().mask.width, 16 * 6);
        let dl = "[[light]]\nkind = \"directional\"\ndirection = [0.0, -1.0, 0.0]\nintensity = 1000.0\n[light.cookie]\nresolution = 16\nsize = [2, 3]\ntiled = false\ncenter = [1, 0, 0]\n[light.cookie.pattern]\nkind = \"hex\"\n";
        let p = parse_scene_text(&scene("pbr", dl), "inline").unwrap();
        let c = p.lights[0].cookie.as_ref().unwrap();
        assert_eq!((c.size, c.tiled, c.center), ([2.0, 3.0], false, [1.0, 0.0, 0.0]));
    }

    #[test]
    fn spot_and_cookie_validation() {
        use crate::scene_file::parse_scene_text;
        let err = |style: &str, l: &str| parse_scene_text(&scene(style, l), "inline").unwrap_err();
        let cookie = "[light.cookie]\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n";
        let pt = "[[light]]\nkind = \"point\"\nposition = [0.0, 3.0, 0.0]\nintensity = 1000.0\n";
        // WP9: spot lights and cookies are legal in every style. Toon /
        // flat switch onto the general light loop; wire (unlit faces)
        // accepts them like point / directional lights and never loops.
        for style in ["toon", "flat", "wire"] {
            for l in [SPOT.to_string(), format!("{pt}{cookie}"), format!("{SPOT}{cookie}")] {
                let p = parse_scene_text(&scene(style, &l), "inline")
                    .unwrap_or_else(|e| panic!("{style}: {e}"));
                assert_eq!(p.style_params.light_loop, style != "wire", "{style}: {l}");
            }
        }
        // A contradicting explicit `lights = "key"` names the knob, the
        // light and the fix.
        let e = err("toon", &format!("{SPOT}[style-params]\nlights = \"key\"\n"));
        assert!(e.contains("lights = \"key\"") && e.contains("is a spot light") && e.contains("lights = \"scene\""), "{e}");
        let e = err("flat", &format!("{pt}{cookie}[style-params]\nlights = \"key\"\n"));
        assert!(e.contains("has a [light.cookie]"), "{e}");
        assert!(err("pbr", &format!("{pt}inner_angle = 5\n")).contains("only valid on a spot light"));
        let dl = "[[light]]\nkind = \"directional\"\ndirection = [0.0, -1.0, 0.0]\nintensity = 1000.0\n";
        assert!(err("pbr", &format!("{dl}range = 3\n")).contains("`range` is only valid"));
        assert!(err("pbr", &format!("{SPOT}outer_angle = 90\n")).contains("outer_angle"));
        assert!(err("pbr", &format!("{SPOT}outer_angle = 20\ninner_angle = 25\n")).contains("inner_angle"));
        assert!(err("pbr", &format!("{SPOT}range = 0\n")).contains("range"));
        assert!(err("pbr", &format!("{SPOT}shadows = true\n")).contains("spot lights always cast shadows"));
        assert!(err("pbr", &format!("{SPOT}cascades = 2\n")).contains("only valid on a directional"));
        assert!(err("pbr", "[[light]]\nkind = \"spot\"\nposition = [0.0, 3.0, 0.0]\nintensity = 1.0\n").contains("`direction` is required"));
        assert!(err("pbr", "[[light]]\nkind = \"spot\"\ndirection = [0.0, -1.0, 0.0]\nintensity = 1.0\n").contains("`position` is required"));
        assert!(err("pbr", &format!("{SPOT}direction = [0.0, 0.0, 0.0]\n").replace("direction = [0.0, -2.0, 0.0]\n", "")).contains("not a usable direction"));
        assert!(err("pbr", &format!("{SPOT}[light.cookie]\nsize = [1, 1]\n[light.cookie.pattern]\nkind = \"grid\"\n")).contains("only applies to a directional"));
        assert!(err("pbr", &format!("{SPOT}[light.cookie]\nglow = 1\n")).contains("unknown field"));
    }

    /// WP8: Rust copy of Bevy's `cubemap_uv` face selection and face
    /// UV (`pbr_lighting.wesl`), to check `face_direction` inverts it.
    fn bevy_cubemap_face_uv(d: [f32; 3]) -> (usize, f32, f32) {
        let (ax, ay, az) = (d[0].abs(), d[1].abs(), d[2].abs());
        let m = ax.max(ay.max(az));
        let f = if m != ax {
            if m != ay { if d[2] < 0.0 { 4 } else { 5 } } else if d[1] < 0.0 { 3 } else { 2 }
        } else if d[0] < 0.0 { 1 } else { 0 };
        let (uv, div) = match f {
            0 => ((d[2], -d[1]), d[0]),
            1 => ((-d[2], -d[1]), -d[0]),
            2 => ((d[0], -d[2]), d[1]),
            3 => ((d[0], d[2]), -d[1]),
            4 => ((d[0], -d[1]), -d[2]),
            _ => ((d[0], d[1]), d[2]),
        };
        (f, uv.0 / div * 0.5 + 0.5, uv.1 / div * 0.5 + 0.5)
    }

    #[test]
    fn face_direction_inverts_bevy_cubemap_uv() {
        for f in 0..6 {
            for (u, v) in [(0.5f32, 0.5f32), (0.1, 0.3), (0.8, 0.9), (0.25, 0.75)] {
                let (g, bu, bv) = bevy_cubemap_face_uv(face_direction(f, u, v));
                assert_eq!(g, f);
                assert!((bu - u).abs() < 1e-5 && (bv - v).abs() < 1e-5, "face {f} ({u},{v}) -> ({bu},{bv})");
            }
        }
        // Bevy's shader table (not the enum's doc comment): -Z is cell (3, 1).
        assert_eq!(cross_cell(4), (3.0, 1.0));
        assert_eq!(cross_cell(5), (1.0, 1.0));
        assert_eq!(cross_cell(0), (2.0, 1.0));
    }

    fn layout_png(dir: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("director-wp8-cookie-{dir}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut img = image::GrayImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, image::Luma([f(x, y)]));
            }
        }
        let p = d.join("src.png");
        img.save(&p).unwrap();
        p
    }

    #[test]
    fn layout_and_flip_validation() {
        let mut d = dto();
        d.pattern = Some(grid());
        d.layout = Some("cross".into());
        assert!(resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap_err().contains("only applies to a point light"));
        // A pattern bake is square: neither 4:3 nor 2:1.
        assert!(resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap_err().contains("4:3"));
        d.layout = Some("equirect".into());
        assert!(resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap_err().contains("2:1"));
        d.layout = Some("sphere".into());
        assert!(resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap_err().contains("repeat, cross, equirect"));
        for (k, set) in [
            ("scale", (|d: &mut CookieDto| d.scale = Some([FlexF32(2.0), FlexF32(2.0)])) as fn(&mut CookieDto)),
            ("rotation", |d| d.rotation = Some(FlexF32(10.0))),
            ("wrap", |d| d.wrap = Some("clamp".into())),
            ("flip_u", |d| d.flip_u = Some(true)),
        ] {
            let mut d = dto();
            d.pattern = Some(grid());
            d.layout = Some("cross".into());
            set(&mut d);
            assert!(resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap_err().contains(&format!("{k} does not apply")), "{k}");
        }
        // repeat = the old bake, explicitly or by default.
        let mut a = dto();
        a.pattern = Some(grid());
        let mut b = a.clone();
        b.layout = Some("repeat".into());
        assert_eq!(
            resolve_cookie(&a, CookieLightKind::Point, None, "t").unwrap().mask,
            resolve_cookie(&b, CookieLightKind::Point, None, "t").unwrap().mask
        );
    }

    #[test]
    fn flip_u_and_flip_v_mirror_the_bake() {
        let mut a = dto();
        a.pattern = Some(grid());
        a.rotation = Some(FlexF32(20.0));
        let base = resolve_cookie(&a, CookieLightKind::Directional, None, "t").unwrap().mask;
        let n = base.height as usize;
        for (fu, fv) in [(true, false), (false, true)] {
            let mut d = a.clone();
            d.flip_u = Some(fu);
            d.flip_v = Some(fv);
            let m = resolve_cookie(&d, CookieLightKind::Directional, None, "t").unwrap().mask;
            for j in 0..n {
                for i in 0..n {
                    let (si, sj) = (if fu { n - 1 - i } else { i }, if fv { n - 1 - j } else { j });
                    assert_eq!(m.data[(j * n + i) * 4], base.data[(sj * n + si) * 4]);
                }
            }
        }
    }

    #[test]
    fn cross_and_equirect_bake_the_right_faces() {
        // Cross: only the -Z cell (3, 1) is white -> only face 4 is lit.
        let p = layout_png("cross", 64, 48, |x, y| if (48..64).contains(&x) && (16..32).contains(&y) { 255 } else { 0 });
        let mut d = dto();
        d.path = Some(p.to_string_lossy().into_owned());
        d.layout = Some("cross".into());
        d.resolution = Some(16);
        let m = resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap().mask;
        let n = 16usize;
        let at = |f: usize, i: usize, j: usize| m.data[(j * 6 * n + f * n + i) * 4];
        for f in 0..6 {
            assert_eq!(at(f, 8, 8) > 60000, f == 4, "face {f}");
        }
        // Equirect: only the top quarter (latitude > 45) is white -> the
        // +Y face centre is lit, the -Y and side face centres are not.
        let p = layout_png("equi", 64, 32, |_, y| if y < 8 { 255 } else { 0 });
        d.path = Some(p.to_string_lossy().into_owned());
        d.layout = Some("equirect".into());
        let m = resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap().mask;
        let at = |f: usize, i: usize, j: usize| m.data[(j * 6 * n + f * n + i) * 4];
        assert!(at(2, 8, 8) > 60000);
        for f in [0, 1, 3, 4, 5] {
            assert!(at(f, 8, 8) < 5000, "face {f}");
        }
    }

    fn checker(cells: [u32; 2]) -> PatternDto {
        toml::from_str(&format!(
            "kind = \"checker\"\ncells = [{}, {}]\nresolution = 32\n",
            cells[0], cells[1]
        ))
        .unwrap()
    }

    #[test]
    fn occlusion_image_spot_is_mask_inverted() {
        let mut d = dto();
        d.pattern = Some(grid());
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        let imgs = c.occlusion_images(CookieLightKind::Spot);
        assert_eq!(imgs.len(), 1);
        let img = &imgs[0];
        assert_eq!((img.width(), img.height()), (32, 32));
        // Same sampler as image(): Linear, ClampToEdge.
        assert!(matches!(
            img.sampler,
            ImageSampler::Descriptor(ImageSamplerDescriptor {
                mag_filter: ImageFilterMode::Linear,
                address_mode_u: ImageAddressMode::ClampToEdge,
                address_mode_v: ImageAddressMode::ClampToEdge,
                ..
            })
        ));
        let data = img.data.as_ref().unwrap();
        let v8 = |i: usize, j: usize| -> u8 {
            ((c.mask.data[(j * 32 + i) * 4] as u32 * 255 + 32767) / 65535) as u8
        };
        let mut saw_open = false;
        let mut saw_blocked = false;
        for j in 0..32 {
            for i in 0..32 {
                let o = (j * 32 + i) * 4;
                assert_eq!((data[o], data[o + 1], data[o + 2]), (255, 255, 255));
                assert_eq!(data[o + 3], 255 - v8(i, j));
                if v8(i, j) == 0 {
                    saw_blocked = true;
                }
                if v8(i, j) == 255 {
                    saw_open = true;
                }
            }
        }
        assert!(saw_open && saw_blocked);
    }

    #[test]
    fn occlusion_image_directional_is_rotated_180() {
        // (a) Checker [2,1]: U-asymmetric, V-constant. The 180-degree
        // flip is U∘V; a 2x2 checker would be centrally symmetric, so
        // a 180-degree rotation would be the identity on it and could
        // not prove the flip.
        let mut d = dto();
        d.pattern = Some(checker([2, 1]));
        let c = resolve_cookie(&d, CookieLightKind::Directional, None, "t").unwrap();
        let imgs = c.occlusion_images(CookieLightKind::Directional);
        assert_eq!(imgs.len(), 1);
        let data = imgs[0].data.as_ref().unwrap();
        let v8 = |i: usize, j: usize| -> u8 {
            ((c.mask.data[(j * 32 + i) * 4] as u32 * 255 + 32767) / 65535) as u8
        };
        let mut differs_from_unflipped = false;
        for j in 0..32 {
            for i in 0..32 {
                let a = data[(j * 32 + i) * 4 + 3];
                assert_eq!(a, 255 - v8(31 - i, 31 - j));
                if a != 255 - v8(i, j) {
                    differs_from_unflipped = true;
                }
            }
        }
        assert!(differs_from_unflipped);
        // (b) Checker [1,2]: V-asymmetric, U-constant. [2,1] alone
        // cannot prove the V half (a V-flip is the identity on it, so
        // a U-only implementation passes sub-case (a)); this sub-case
        // catches it: a U-only bake returns the unflipped inversion.
        let mut d = dto();
        d.pattern = Some(checker([1, 2]));
        let c = resolve_cookie(&d, CookieLightKind::Directional, None, "t").unwrap();
        let imgs = c.occlusion_images(CookieLightKind::Directional);
        assert_eq!(imgs.len(), 1);
        let data = imgs[0].data.as_ref().unwrap();
        let v8 = |i: usize, j: usize| -> u8 {
            ((c.mask.data[(j * 32 + i) * 4] as u32 * 255 + 32767) / 65535) as u8
        };
        let mut differs_from_unflipped = false;
        for j in 0..32 {
            for i in 0..32 {
                let a = data[(j * 32 + i) * 4 + 3];
                assert_eq!(a, 255 - v8(i, 31 - j));
                if a != 255 - v8(i, j) {
                    differs_from_unflipped = true;
                }
            }
        }
        assert!(differs_from_unflipped);
    }

    #[test]
    fn occlusion_images_point_flip_table() {
        // No single checker distinguishes a U-flip from a V-flip (a
        // checker's flips are always either the identity or the
        // complement), so the two sub-cases mirror test 2's structure:
        // (a) proves the U faces, (b) proves the V faces.
        // (a) Checker [2,1]: U-asymmetric, V-constant.
        let mut d = dto();
        d.pattern = Some(checker([2, 1]));
        let c = resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap();
        let imgs = c.occlusion_images(CookieLightKind::Point);
        assert_eq!(imgs.len(), 6);
        // Face f starts at x offset f*32 in the 6-wide mask.
        let v8 = |face: usize, i: usize, j: usize| -> u8 {
            ((c.mask.data[(j * 192 + face * 32 + i) * 4] as u32 * 255 + 32767) / 65535) as u8
        };
        // U faces: 0 (+X), 1 (-X), 4 (-Z); V faces: 2 (+Y), 3 (-Y), 5 (+Z).
        for (f, img) in imgs.iter().enumerate() {
            assert_eq!((img.width(), img.height()), (32, 32));
            let data = img.data.as_ref().unwrap();
            let is_u = matches!(f, 0 | 1 | 4);
            for j in 0..32 {
                for i in 0..32 {
                    let a = data[(j * 32 + i) * 4 + 3];
                    let expect = if is_u {
                        255 - v8(f, 31 - i, j)
                    } else {
                        255 - v8(f, i, j)
                    };
                    assert_eq!(a, expect, "face {f} texel ({i},{j})");
                }
            }
        }
        // (b) Checker [1,2]: V-asymmetric, U-constant.
        let mut d = dto();
        d.pattern = Some(checker([1, 2]));
        let c = resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap();
        let imgs = c.occlusion_images(CookieLightKind::Point);
        assert_eq!(imgs.len(), 6);
        let v8 = |face: usize, i: usize, j: usize| -> u8 {
            ((c.mask.data[(j * 192 + face * 32 + i) * 4] as u32 * 255 + 32767) / 65535) as u8
        };
        for (f, img) in imgs.iter().enumerate() {
            assert_eq!((img.width(), img.height()), (32, 32));
            let data = img.data.as_ref().unwrap();
            let is_u = matches!(f, 0 | 1 | 4);
            for j in 0..32 {
                for i in 0..32 {
                    let a = data[(j * 32 + i) * 4 + 3];
                    let expect = if is_u {
                        255 - v8(f, i, j)
                    } else {
                        255 - v8(f, i, 31 - j)
                    };
                    assert_eq!(a, expect, "face {f} texel ({i},{j})");
                }
            }
        }
    }

    #[test]
    fn occlusion_distance_rule() {
        assert_eq!(occlusion_distance(20.0), 1.0);
        assert_eq!(occlusion_distance(5.0), 0.5);
        assert_eq!(occlusion_distance(2.0), 0.25);
        assert_eq!(occlusion_distance(0.2), 0.25);
        assert_eq!(occlusion_distance(100.0), 1.0);
    }

    #[test]
    fn directional_occlusion_placement_numbers() {
        let mut d = dto();
        d.pattern = Some(grid());
        d.size = Some([FlexF32(18.0), FlexF32(18.0)]);
        let c = resolve_cookie(&d, CookieLightKind::Directional, None, "t").unwrap();
        let (required, centre) = directional_occlusion_placement(
            &c,
            [0.4, -0.8, -0.45],
            [0.0, 3.0, 0.0],
            [10.0, 6.0, 10.0],
        );
        assert!((required[0] - 15.54).abs() < 0.05, "required {required:?}");
        assert!((required[1] - 16.91).abs() < 0.05, "required {required:?}");
        assert!((centre[0] + 3.61).abs() < 0.05, "centre {centre:?}");
        assert!((centre[1] - 7.22).abs() < 0.05, "centre {centre:?}");
        assert!((centre[2] - 4.06).abs() < 0.05, "centre {centre:?}");
        let (required, centre) = directional_occlusion_placement(
            &c,
            [0.0, -1.0, 0.0],
            [0.0, 3.0, 0.0],
            [10.0, 6.0, 10.0],
        );
        assert!((required[0] - 10.0).abs() < 0.01, "required {required:?}");
        assert!((required[1] - 10.0).abs() < 0.01, "required {required:?}");
        assert!((centre[0] - 0.0).abs() < 0.01, "centre {centre:?}");
        assert!((centre[1] - 6.0).abs() < 0.01, "centre {centre:?}");
        assert!((centre[2] - 0.0).abs() < 0.01, "centre {centre:?}");
    }

    #[test]
    fn occludes_validation() {
        use crate::scene_file::parse_scene_text;
        let err = |l: &str| parse_scene_text(&scene("pbr", l), "inline").unwrap_err();
        let ok = |l: &str| parse_scene_text(&scene("pbr", l), "inline").unwrap();
        let cookie_occl = "[light.cookie]\noccludes = true\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n";
        let vol = "[volumetrics]\n";
        // Spot + occludes, no volumetric.
        assert!(err(&format!("{SPOT}{cookie_occl}")).contains("requires `volumetric = true`"));
        // Point + occludes, no volumetric.
        let pt = "[[light]]\nkind = \"point\"\nposition = [0.0, 3.0, 0.0]\nintensity = 1000.0\n";
        assert!(err(&format!("{pt}{cookie_occl}")).contains("requires `volumetric = true`"));
        // Directional + occludes + volumetric, no shadows: the
        // pre-existing rule fires first.
        let dl = "[[light]]\nkind = \"directional\"\ndirection = [0.4, -0.8, -0.45]\nintensity = 1000.0\nvolumetric = true\n";
        assert!(err(&format!("{dl}{cookie_occl}")).contains("requires `shadows = true`"));
        // Directional + occludes + volumetric + shadows + tiled = true.
        let dl_tiled = "[[light]]\nkind = \"directional\"\ndirection = [0.4, -0.8, -0.45]\nintensity = 1000.0\nvolumetric = true\nshadows = true\n[light.cookie]\noccludes = true\ntiled = true\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n";
        assert!(err(dl_tiled).contains("tiled = true"));
        // Directional + tiled = false + a tile too small for the fog box.
        let dl_small = "[[light]]\nkind = \"directional\"\ndirection = [0.4, -0.8, -0.45]\nintensity = 1000.0\nvolumetric = true\nshadows = true\n[light.cookie]\noccludes = true\ntiled = false\nsize = [2, 2]\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n";
        let e = err(&format!(
            "[volumetrics]\ncenter = [0.0, 3.0, 0.0]\nsize = [10.0, 6.0, 10.0]\n{dl_small}"
        ));
        assert!(e.contains("does not cover") && e.contains("15.54"), "{e}");
        // Spot + occludes + volumetric + range <= 0.25.
        assert!(err(&format!(
            "{SPOT}volumetric = true\nrange = 0.2\n{cookie_occl}"
        ))
        .contains("range"));
        // Positive: spot + occludes + volumetric + an enabled
        // [volumetrics] table parses and cookie.occludes is true.
        let p = ok(&format!("{vol}{SPOT}volumetric = true\n{cookie_occl}"));
        assert!(p.lights[0].cookie.as_ref().unwrap().occludes);
        // Positive: directional + occludes + volumetric + shadows +
        // tiled = false + an 18x18 tile covering the fog box.
        let dl_ok = "[[light]]\nkind = \"directional\"\ndirection = [0.4, -0.8, -0.45]\nintensity = 1000.0\nvolumetric = true\nshadows = true\n[light.cookie]\noccludes = true\ntiled = false\nsize = [18, 18]\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n";
        let p = ok(&format!(
            "[volumetrics]\ncenter = [0.0, 3.0, 0.0]\nsize = [10.0, 6.0, 10.0]\n{dl_ok}"
        ));
        assert!(p.lights[0].cookie.as_ref().unwrap().occludes);
        // V5: budget 0 drops the occluding point light's shadow map.
        let ptv = "[[light]]\nkind = \"point\"\nposition = [0.0, 3.0, 0.0]\nintensity = 1000.0\nvolumetric = true\n[light.cookie]\noccludes = true\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n";
        assert!(err(&format!(
            "[lighting]\nmax_shadowed_point_lights = 0\n{vol}{ptv}"
        ))
        .contains("shadow budget"));
        // V5: budget 1 keeps the first-declared occluding light.
        let plain = "[[light]]\nkind = \"point\"\nposition = [4.0, 3.0, 0.0]\nintensity = 1000.0\n";
        let p = ok(&format!(
            "[lighting]\nmax_shadowed_point_lights = 1\n{vol}{ptv}{plain}"
        ));
        assert!(p.lights[0].cookie.as_ref().unwrap().occludes);
        // Default off: a cookie without the key parses with
        // occludes == false.
        let p = ok(&format!(
            "{SPOT}[light.cookie]\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n"
        ));
        assert!(!p.lights[0].cookie.as_ref().unwrap().occludes);
    }

    #[test]
    fn describe_includes_occludes() {
        let mut d = dto();
        d.pattern = Some(grid());
        d.occludes = Some(true);
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert_eq!(
            describe(Some(&c), false)["occludes"],
            serde_json::json!(true)
        );
        assert!(describe(None, false).is_null());
    }

    #[test]
    fn occludes_follows_the_cookie_rules_in_every_style() {
        // WP9: cookies are legal in toon / flat / wire, so `occludes`
        // is checked by its own rule there too (it needs a volumetric
        // light), not refused by style.
        use crate::scene_file::parse_scene_text;
        let pt = "[[light]]\nkind = \"point\"\nposition = [0.0, 3.0, 0.0]\nintensity = 1000.0\n";
        let s = format!("{pt}[light.cookie]\noccludes = true\nresolution = 16\n[light.cookie.pattern]\nkind = \"grid\"\n");
        for style in ["pbr", "toon", "flat", "wire"] {
            let e = parse_scene_text(&scene(style, &s), "inline").unwrap_err();
            assert!(e.contains("requires `volumetric = true`"), "{style}: {e}");
        }
    }

    #[test]
    fn color_bake_keeps_rgb_channels() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("color".into());
        d.color = Some(true);
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert_eq!((c.mask.width, c.mask.height), (32, 32));
        let triples: Vec<[u16; 3]> = c
            .mask
            .data
            .chunks_exact(4)
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        assert!(triples.iter().any(|t| *t == [65535, 0, 0]));
        assert!(triples.iter().any(|t| *t == [0, 0, 65535]));
        assert!(triples.iter().all(|t| !(t[0] == t[1] && t[1] == t[2])));
        assert!(c.mask.data.chunks_exact(4).all(|t| t[3] == 65535));
    }

    #[test]
    fn color_off_bake_stays_r_equal_g_equal_b() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("color".into());
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert!(c
            .mask
            .data
            .chunks_exact(4)
            .all(|t| t[0] == t[1] && t[1] == t[2]));
        let vals: Vec<u16> = c.mask.data.chunks_exact(4).map(|t| t[0]).collect();
        assert!(vals.iter().any(|&v| v == 13933));
        assert!(vals.iter().any(|&v| v == 4732));
    }

    #[test]
    fn channel_plus_color_is_hard_error() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("color".into());
        d.channel = Some("r".into());
        d.color = Some(true);
        assert_eq!(
            resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap_err(),
            "t channel conflicts with color = true (channel selects one channel, color bakes RGB); remove channel"
        );
        // Error 1 wins over the directional-only check: `size` on a spot light.
        d.size = Some([FlexF32(4.0), FlexF32(4.0)]);
        assert_eq!(
            resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap_err(),
            "t channel conflicts with color = true (channel selects one channel, color bakes RGB); remove channel"
        );
    }

    #[test]
    fn color_pattern_requires_output_color() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("mask".into());
        d.color = Some(true);
        assert_eq!(
            resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap_err(),
            "t color = true needs output = \"color\", got Some(\"mask\") (mask / height / roughness are scalar)"
        );
        d.output = None;
        assert_eq!(
            resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap_err(),
            "t color = true needs output = \"color\", got None (mask / height / roughness are scalar)"
        );
    }

    #[test]
    fn color_file_reads_rgb() {
        let mut d = dto();
        d.path = Some("assets/textures/test-tiles.png".into());
        d.color = Some(true);
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        let mut triples: Vec<[u16; 3]> = c
            .mask
            .data
            .chunks_exact(4)
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        triples.sort();
        triples.dedup();
        assert_eq!(
            triples,
            vec![
                [17990, 38550, 56540],
                [23130, 48830, 28270],
                [56540, 20560, 15420],
                [61680, 51400, 17990],
            ]
        );
    }

    #[test]
    fn occlusion_uses_luma_of_rgb_bake() {
        let alpha = |rgb: [u16; 3]| -> u8 {
            let imgs = cookie_1x1(rgb).occlusion_images(CookieLightKind::Spot);
            assert_eq!(imgs.len(), 1);
            imgs[0].data.as_ref().unwrap()[3]
        };
        assert_eq!(alpha([65535, 0, 0]), 201);
        assert_eq!(alpha([0, 65535, 0]), 73);
        assert_eq!(alpha([0, 0, 65535]), 237);
        assert_eq!(alpha([65535, 65535, 65535]), 0);
        assert_eq!(alpha([0, 0, 0]), 255);
    }

    #[test]
    fn occlusion_threshold_unchanged_at_half() {
        let alpha = |v: u16| -> u8 {
            let imgs = cookie_1x1([v, v, v]).occlusion_images(CookieLightKind::Spot);
            imgs[0].data.as_ref().unwrap()[3]
        };
        assert_eq!(alpha(32768), 127);
        assert_eq!(alpha(32767), 128);
    }

    #[test]
    fn describe_reports_color_flag() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("color".into());
        d.color = Some(true);
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert_eq!(describe(Some(&c), false)["color"], serde_json::json!(true));
        let mut d = dto();
        d.pattern = Some(grid());
        let plain = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert_eq!(
            describe(Some(&plain), false)["color"],
            serde_json::json!(false)
        );
    }

    #[test]
    fn color_strength_applies_per_channel() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("color".into());
        d.color = Some(true);
        d.strength = Some(FlexF32(0.5));
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        let triples: Vec<[u16; 3]> = c
            .mask
            .data
            .chunks_exact(4)
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        assert!(triples.iter().any(|t| *t == [65535, 32768, 32768]));
        d.strength = Some(FlexF32(0.0));
        let open = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        assert!(open
            .mask
            .data
            .chunks_exact(4)
            .all(|t| t[0] == 65535 && t[1] == 65535 && t[2] == 65535));
    }

    #[test]
    fn color_contrast_invert_per_channel() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("color".into());
        d.color = Some(true);
        d.invert = Some(true);
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        let triples: Vec<[u16; 3]> = c
            .mask
            .data
            .chunks_exact(4)
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        assert!(triples.iter().any(|t| *t == [0, 65535, 65535]));
        // Contrast 2.0 on the file fixture: tile A (70, 150, 220).
        let mut d = dto();
        d.path = Some("assets/textures/test-tiles.png".into());
        d.color = Some(true);
        d.contrast = Some(FlexF32(2.0));
        let c = resolve_cookie(&d, CookieLightKind::Spot, None, "t").unwrap();
        let triples: Vec<[u16; 3]> = c
            .mask
            .data
            .chunks_exact(4)
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        assert!(triples.iter().any(|t| *t == [3213, 44333, 65535]));
    }

    #[test]
    fn color_point_cookie_bakes_rgb_on_all_faces() {
        let mut d = dto();
        d.pattern = Some(color_grid());
        d.output = Some("color".into());
        d.color = Some(true);
        let c = resolve_cookie(&d, CookieLightKind::Point, None, "t").unwrap();
        assert_eq!((c.mask.width, c.mask.height), (192, 32));
        let data = &c.mask.data;
        for f in 0..6 {
            let face: Vec<[u16; 3]> = (0..32)
                .flat_map(|j| {
                    (0..32).map(move |i| {
                        let o = (j * 192 + f * 32 + i) * 4;
                        [data[o], data[o + 1], data[o + 2]]
                    })
                })
                .collect();
            assert!(
                face.iter().any(|t| *t == [65535, 0, 0]),
                "face {f} has no red texel"
            );
            assert!(
                face.iter().any(|t| *t == [0, 0, 65535]),
                "face {f} has no blue texel"
            );
        }
    }

    /// Fog and colour cookies come from the vendored bevy_pbr fork. The
    /// vendored tree must stay exactly "bevy_pbr <BASE> + the fork patch"
    /// (vendor/bevy_pbr-fork/), so an edit that bypasses the patch file
    /// fails here instead of surviving silently into the next Bevy upgrade.
    /// Offline: reverse-applies the patch and checks the upstream manifest.
    #[test]
    fn vendored_bevy_pbr_is_registry_plus_fork_patch() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let out = std::process::Command::new("bash")
            .arg(root.join("scripts/refresh-bevy-pbr-fork.sh"))
            .args(["check", "--offline"])
            .output()
            .expect("run scripts/refresh-bevy-pbr-fork.sh (needs bash, patch, sha256sum)");
        assert!(
            out.status.success(),
            "vendor/bevy_pbr drifted from registry + vendor/bevy_pbr-fork/bevy_pbr.patch:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
