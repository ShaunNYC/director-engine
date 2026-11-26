//! Frame file formats (`[output] format`): `png8`, `png16`, `exr`.
//!
//! * `png8` (default): the engine's original frames. The camera renders
//!   into an `Rgba8UnormSrgb` target; the GPU encodes linear shader
//!   output to sRGB and quantizes to 8 bits; the file is RGBA8 PNG.
//!   Nothing in this module touches that path.
//! * `png16`: the same camera, the same passes, the same tonemapper and
//!   dither; only the target changes to `Rgba16Unorm` (linear, 16 bits
//!   per channel), so the linear display values reach the CPU at 16-bit
//!   precision instead of being sRGB-quantized to 8 bits. A unorm
//!   target clamps every stored sample to [0, 1] exactly like
//!   `Rgba8UnormSrgb` does, so MSAA resolve and blending see the same
//!   clamped values as on the png8 path (a float target would resolve
//!   unclamped HDR edge samples and differ from png8 by up to 110
//!   codes there). The CPU applies the exact sRGB OETF (IEC 61966-2-1,
//!   the transfer `Rgba8UnormSrgb` uses) in f64 and quantizes to 16
//!   bits: `v16 = round(srgb(lin) * 65535)`. So `round(v16 / 257)` is
//!   the png8 value or one code away (see `docs/mechanisms.md`, Output).
//! * `exr`: scene-referred linear light. The target is `Rgba16Float`
//!   and the camera's tonemapping and deband dither are switched off
//!   (`Tonemapping::None`), so the file holds the HDR main texture
//!   after every pass that runs before tonemapping (lighting, bloom,
//!   effect stack, auto-exposure, DOF, volumetrics), unclamped. Half
//!   float RGBA, ZIP compression (16-line blocks), increasing line
//!   order, written single-threaded, no time or software attributes:
//!   the bytes are a pure function of the pixels.
//!
//! Raw hashes (the manifest's `frames[].raw_hash`, `--hash`, MCP
//! `hashes`) are SHA-256 of the decoded samples: png8 RGBA8 bytes (as
//! before); png16 RGBA u16 big-endian (the PNG sample order); exr RGBA
//! half floats, little-endian bit patterns, interleaved R, G, B, A.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Accepted `[output] format` values (and `--format` / MCP `format`).
pub const VALID_FORMATS: &str = "png8, png16, exr";

/// The frame file format of a render.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameFormat {
    #[default]
    Png8,
    Png16,
    Exr,
}

impl FrameFormat {
    pub fn name(self) -> &'static str {
        match self {
            FrameFormat::Png8 => "png8",
            FrameFormat::Png16 => "png16",
            FrameFormat::Exr => "exr",
        }
    }

    pub fn from_name(name: &str) -> Option<FrameFormat> {
        match name {
            "png8" => Some(FrameFormat::Png8),
            "png16" => Some(FrameFormat::Png16),
            "exr" => Some(FrameFormat::Exr),
            _ => None,
        }
    }

    /// Parse a CLI / MCP override, with the valid list on error.
    pub fn parse_arg(name: &str) -> Result<FrameFormat, String> {
        FrameFormat::from_name(name.trim()).ok_or_else(|| {
            format!("unknown frame format {name:?}; valid formats: {VALID_FORMATS}")
        })
    }

    /// File extension of the colour frames.
    pub fn ext(self) -> &'static str {
        match self {
            FrameFormat::Png8 | FrameFormat::Png16 => "png",
            FrameFormat::Exr => "exr",
        }
    }

    /// Colour frame file name.
    pub fn colour_file(self, frame: u32) -> String {
        format!("frame_{frame:06}.{}", self.ext())
    }

    /// Manifest `render.output.format`.
    pub fn record_format(self) -> &'static str {
        self.ext()
    }

    /// Manifest `render.output.bit_depth` (bits per channel in the file).
    pub fn bit_depth(self) -> u32 {
        match self {
            FrameFormat::Png8 => 8,
            FrameFormat::Png16 | FrameFormat::Exr => 16,
        }
    }

    /// The format that the manifest record names (inverse of
    /// `record_format` + `bit_depth`).
    pub fn from_record(format: &str, bit_depth: u32) -> Option<FrameFormat> {
        match (format, bit_depth) {
            ("png", 8) => Some(FrameFormat::Png8),
            ("png", 16) => Some(FrameFormat::Png16),
            ("exr", _) => Some(FrameFormat::Exr),
            _ => None,
        }
    }
}

/// Frame number of a colour frame file name (`frame_000042.png` or
/// `frame_000042.exr` -> 42). Pass files (`frame_000042.depth.png`)
/// are not colour frames and return `None`.
pub fn colour_frame_number(file: &str) -> Option<u32> {
    let rest = file.strip_prefix("frame_")?;
    let num = rest.strip_suffix(".png").or_else(|| rest.strip_suffix(".exr"))?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    num.parse().ok()
}

/// The colour frame file of `frame` in `dir`: the PNG when it exists,
/// else the EXR when it exists, else the PNG path (for messages).
pub fn find_colour_frame(dir: &Path, frame: u32) -> PathBuf {
    let png = dir.join(FrameFormat::Png8.colour_file(frame));
    if png.is_file() {
        return png;
    }
    let exr = dir.join(FrameFormat::Exr.colour_file(frame));
    if exr.is_file() {
        return exr;
    }
    png
}

/// True when `path` names an EXR file (by extension).
pub fn is_exr(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("exr"))
}

pub fn sha_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

// ---------------------------------------------------------------------------
// Transfer functions
// ---------------------------------------------------------------------------

/// The sRGB OETF (IEC 61966-2-1) in f64, input clamped to [0, 1].
pub fn linear_to_srgb_f64(c: f64) -> f64 {
    let c = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * libm::pow(c, 1.0 / 2.4) - 0.055
    }
}

/// Linear [0, 1] -> sRGB-encoded 16-bit sample.
pub fn linear_to_srgb16(c: f64) -> u16 {
    (linear_to_srgb_f64(c) * 65535.0).round() as u16
}

/// Linear [0, 1] -> sRGB-encoded 8-bit sample (EXR preview).
pub fn linear_to_srgb8(c: f64) -> u8 {
    (linear_to_srgb_f64(c) * 255.0).round() as u8
}

/// The half floats of a de-padded `Rgba16Float` readback.
pub fn f16_samples(raw: &[u8]) -> Vec<half::f16> {
    raw.chunks_exact(2)
        .map(|b| half::f16::from_bits(u16::from_le_bytes([b[0], b[1]])))
        .collect()
}

/// The f32 values of a de-padded `Rgba32Float` readback.
pub fn f32_samples(raw: &[u8]) -> Vec<f32> {
    raw.chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

/// png16 frame from a premultiplied linear `Rgba16Unorm` readback
/// (little-endian u16 samples, value / 65535 = linear light).
/// Colour: `round(srgb(c) * 65535)`. Alpha: stored as read (linear, as
/// in png8). With `straight_alpha` (transparent background) colour is
/// un-premultiplied first: for 0 < a < 1 each channel is divided by a
/// (clamped to 1); a = 0 becomes (0, 0, 0, 0); a = 1 is untouched, the
/// png8 rule at 16 bits.
pub fn png16_from_unorm16(
    w: u32,
    h: u32,
    raw: &[u8],
    straight_alpha: bool,
) -> image::ImageBuffer<image::Rgba<u16>, Vec<u16>> {
    let mut out: Vec<u16> = Vec::with_capacity(raw.len() / 2);
    for px in raw.chunks_exact(8) {
        let s = |i: usize| u16::from_le_bytes([px[2 * i], px[2 * i + 1]]);
        let a16 = s(3);
        if straight_alpha && a16 == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        let div = if straight_alpha && a16 < 65535 { a16 as f64 / 65535.0 } else { 1.0 };
        for i in 0..3 {
            out.push(linear_to_srgb16(s(i) as f64 / 65535.0 / div));
        }
        out.push(a16);
    }
    image::ImageBuffer::from_raw(w, h, out).expect("png16 buffer has the expected size")
}

/// Raw hash of a 16-bit RGBA image: SHA-256 of the samples as
/// big-endian u16 (the PNG sample order).
pub fn rgba16_raw_hash(img: &image::ImageBuffer<image::Rgba<u16>, Vec<u16>>) -> String {
    u16_be_hash(img.as_raw())
}

pub fn u16_be_hash(samples: &[u16]) -> String {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for v in samples {
        bytes.extend_from_slice(&v.to_be_bytes());
    }
    sha_hex(&bytes)
}

fn f16_le_hash(samples: &[half::f16]) -> String {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for v in samples {
        bytes.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    sha_hex(&bytes)
}

fn f32_le_hash(samples: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(samples.len() * 4);
    for v in samples {
        bytes.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    sha_hex(&bytes)
}

// ---------------------------------------------------------------------------
// EXR
// ---------------------------------------------------------------------------

/// One channel of an EXR file this engine writes.
pub enum ExrChannel {
    F16(Vec<half::f16>),
    F32(Vec<f32>),
}

/// The pinned encoding: ZIP (16-line blocks), scanlines, increasing
/// line order. Lossless, and with increasing line order the block
/// order in the file is fixed.
fn exr_encoding() -> exr::prelude::Encoding {
    exr::prelude::Encoding {
        compression: exr::prelude::Compression::ZIP16,
        blocks: exr::prelude::Blocks::ScanLines,
        line_order: exr::prelude::LineOrder::Increasing,
    }
}

/// Encode an EXR with the given named channels (row-major, top row
/// first, one sample per pixel each). Single-threaded; no attributes
/// beyond the required ones (no time, owner, software or comments).
pub fn encode_exr(w: u32, h: u32, channels: Vec<(&str, ExrChannel)>) -> Result<Vec<u8>, String> {
    use exr::prelude::*;
    let size = (w as usize, h as usize);
    let list: SmallVec<[AnyChannel<FlatSamples>; 4]> = channels
        .into_iter()
        .map(|(name, data)| {
            let samples = match data {
                ExrChannel::F16(v) => FlatSamples::F16(v),
                ExrChannel::F32(v) => FlatSamples::F32(v),
            };
            AnyChannel::new(name, samples)
        })
        .collect();
    let layer = Layer::new(size, LayerAttributes::default(), exr_encoding(), AnyChannels::sort(list));
    let image = Image::from_layer(layer);
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write()
        .non_parallel()
        .to_buffered(&mut out)
        .map_err(|e| format!("cannot encode EXR: {e}"))?;
    Ok(out.into_inner())
}

/// EXR colour frame from a premultiplied linear `Rgba16Float`
/// readback: R, G, B, A half floats, exactly the GPU's values. Returns
/// (file bytes, raw hash).
pub fn exr_colour_from_f16(w: u32, h: u32, raw: &[u8]) -> Result<(Vec<u8>, String), String> {
    let s = f16_samples(raw);
    let n = (w * h) as usize;
    let mut planes: [Vec<half::f16>; 4] = std::array::from_fn(|_| Vec::with_capacity(n));
    for px in s.chunks_exact(4) {
        for c in 0..4 {
            planes[c].push(px[c]);
        }
    }
    let [r, g, b, a] = planes;
    let bytes = encode_exr(
        w,
        h,
        vec![
            ("R", ExrChannel::F16(r)),
            ("G", ExrChannel::F16(g)),
            ("B", ExrChannel::F16(b)),
            ("A", ExrChannel::F16(a)),
        ],
    )?;
    Ok((bytes, f16_le_hash(&s)))
}

/// A decoded EXR: size and channels by name.
pub struct ExrImage {
    pub width: u32,
    pub height: u32,
    pub channels: Vec<(String, exr::prelude::FlatSamples)>,
}

impl ExrImage {
    pub fn channel(&self, name: &str) -> Option<&exr::prelude::FlatSamples> {
        self.channels.iter().find(|(n, _)| n == name).map(|(_, s)| s)
    }

    /// The channel as f32 (exact for f16 and for u32 below 2^24).
    pub fn channel_f32(&self, name: &str) -> Result<Vec<f32>, String> {
        let s = self.channel(name).ok_or_else(|| format!("EXR has no channel {name:?}"))?;
        Ok(s.values_as_f32().collect())
    }

    /// The channel as half floats; an error unless it is stored as half.
    pub fn channel_f16(&self, name: &str) -> Result<Vec<half::f16>, String> {
        match self.channel(name) {
            Some(exr::prelude::FlatSamples::F16(v)) => Ok(v.clone()),
            Some(_) => Err(format!("EXR channel {name:?} is not half float")),
            None => Err(format!("EXR has no channel {name:?}")),
        }
    }
}

/// Read the first layer of an EXR file.
pub fn read_exr(path: &Path) -> Result<ExrImage, String> {
    use exr::prelude::*;
    let image = read_first_flat_layer_from_file(path)
        .map_err(|e| format!("{}: cannot decode EXR: {e}", path.display()))?;
    let layer = image.layer_data;
    let size = layer.size;
    Ok(ExrImage {
        width: size.0 as u32,
        height: size.1 as u32,
        channels: layer
            .channel_data
            .list
            .into_iter()
            .map(|c| (c.name.to_string(), c.sample_data))
            .collect(),
    })
}

/// Raw hash of an EXR colour frame (R, G, B, A half, interleaved).
pub fn exr_colour_raw_hash(img: &ExrImage) -> Result<String, String> {
    let ch: Vec<Vec<half::f16>> = ["R", "G", "B", "A"]
        .iter()
        .map(|c| img.channel_f16(c))
        .collect::<Result<_, _>>()?;
    let n = ch[0].len();
    let mut inter = Vec::with_capacity(n * 4);
    for i in 0..n {
        for c in &ch {
            inter.push(c[i]);
        }
    }
    Ok(f16_le_hash(&inter))
}

/// Raw hash of f32 channels, interleaved in the given order.
pub fn f32_channels_raw_hash(channels: &[&[f32]]) -> String {
    let n = channels.first().map(|c| c.len()).unwrap_or(0);
    let mut inter = Vec::with_capacity(n * channels.len());
    for i in 0..n {
        for c in channels {
            inter.push(c[i]);
        }
    }
    f32_le_hash(&inter)
}

/// Raw hash of a colour frame file on disk, by its type: RGBA8 bytes
/// for an 8-bit PNG, big-endian u16 RGBA for a 16-bit PNG, R/G/B/A
/// half for an EXR (see the module docs).
pub fn colour_file_raw_hash(path: &Path) -> Result<String, String> {
    if is_exr(path) {
        return exr_colour_raw_hash(&read_exr(path)?);
    }
    let img = image::open(path).map_err(|e| format!("cannot decode: {e}"))?;
    Ok(match img {
        image::DynamicImage::ImageRgba16(_)
        | image::DynamicImage::ImageRgb16(_)
        | image::DynamicImage::ImageLuma16(_)
        | image::DynamicImage::ImageLumaA16(_) => rgba16_raw_hash(&img.to_rgba16()),
        other => sha_hex(other.to_rgba8().as_raw()),
    })
}

/// A colour frame as RGBA8 for looking at it (MCP images, contact
/// sheets, probe statistics, diff). png8: as stored. png16: each
/// sample `round(v / 257)`. EXR: a preview, not the data — colour is
/// un-premultiplied, clamped to [0, 1] and sRGB-encoded (no
/// tonemapping), alpha `round(a * 255)`.
pub fn load_colour_rgba8(path: &Path) -> Result<image::RgbaImage, String> {
    if is_exr(path) {
        let img = read_exr(path)?;
        let ch: Vec<Vec<f32>> = ["R", "G", "B", "A"]
            .iter()
            .map(|c| img.channel_f32(c))
            .collect::<Result<_, _>>()?;
        let mut out = image::RgbaImage::new(img.width, img.height);
        for (i, px) in out.pixels_mut().enumerate() {
            let a = (ch[3][i] as f64).clamp(0.0, 1.0);
            let div = if a > 0.0 && a < 1.0 { a } else { 1.0 };
            *px = image::Rgba([
                linear_to_srgb8(ch[0][i] as f64 / div),
                linear_to_srgb8(ch[1][i] as f64 / div),
                linear_to_srgb8(ch[2][i] as f64 / div),
                (a * 255.0).round() as u8,
            ]);
        }
        return Ok(out);
    }
    let img = image::open(path).map_err(|e| format!("{}: cannot read image: {e}", path.display()))?;
    Ok(match img {
        image::DynamicImage::ImageRgba16(b) => {
            let (w, h) = b.dimensions();
            let data: Vec<u8> = b.as_raw().iter().map(|&v| ((v as u32 + 128) / 257) as u8).collect();
            image::RgbaImage::from_raw(w, h, data).expect("same size")
        }
        other => other.to_rgba8(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_unknown_errors() {
        for f in [FrameFormat::Png8, FrameFormat::Png16, FrameFormat::Exr] {
            assert_eq!(FrameFormat::from_name(f.name()), Some(f));
            assert_eq!(FrameFormat::from_record(f.record_format(), f.bit_depth()), Some(f));
        }
        assert!(FrameFormat::parse_arg("tiff").unwrap_err().contains(VALID_FORMATS));
        assert_eq!(FrameFormat::default(), FrameFormat::Png8);
    }

    #[test]
    fn colour_frame_numbers() {
        assert_eq!(colour_frame_number("frame_000042.png"), Some(42));
        assert_eq!(colour_frame_number("frame_000042.exr"), Some(42));
        assert_eq!(colour_frame_number("frame_000042.depth.png"), None);
        assert_eq!(colour_frame_number("frame_000042.depth.exr"), None);
        assert_eq!(colour_frame_number("other.png"), None);
    }

    #[test]
    fn srgb16_matches_srgb8_after_division() {
        // round(v16 / 257) == round(srgb * 255) for every 8-bit code's
        // exact linear value (the transfer relation the docs state).
        for code in 0..=255u32 {
            let lin = crate::texture::srgb_to_linear(code as f32 / 255.0) as f64;
            let v16 = linear_to_srgb16(lin) as u32;
            assert_eq!((v16 + 128) / 257, code, "code {code}");
        }
        assert_eq!(linear_to_srgb16(2.0), 65535);
        assert_eq!(linear_to_srgb16(-1.0), 0);
        assert_eq!(linear_to_srgb16(f64::NAN), 0);
    }

    fn f16_raw(px: &[[f32; 4]]) -> Vec<u8> {
        px.iter()
            .flat_map(|p| p.iter().flat_map(|&v| half::f16::from_f32(v).to_bits().to_le_bytes()))
            .collect()
    }

    #[test]
    fn png16_alpha_rules() {
        let px: [[u16; 4]; 3] = [[16384, 32768, 65535, 65535], [6554, 6554, 6554, 32768], [20000, 20000, 20000, 0]];
        let raw: Vec<u8> = px.iter().flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())).collect();
        let opaque = png16_from_unorm16(3, 1, &raw, false);
        let straight = png16_from_unorm16(3, 1, &raw, true);
        assert_eq!(opaque.as_raw()[..4], straight.as_raw()[..4]);
        assert_eq!(straight.as_raw()[3], 65535);
        assert_eq!(opaque.as_raw()[2], 65535);
        // a = 32768 / 65535: straight colour is premultiplied / a.
        assert_eq!(straight.as_raw()[4], linear_to_srgb16(6554.0 / 65535.0 / (32768.0 / 65535.0)));
        assert_eq!(straight.as_raw()[7], 32768);
        assert_eq!(&straight.as_raw()[8..], &[0, 0, 0, 0]);
        assert_eq!(opaque.as_raw()[8], linear_to_srgb16(20000.0 / 65535.0));
    }

    #[test]
    fn exr_encode_is_deterministic_and_round_trips() {
        let px: Vec<[f32; 4]> = (0..64).map(|i| [i as f32 * 0.25, 3.5, -0.0, 1.0]).collect();
        let raw = f16_raw(&px);
        let (a, ha) = exr_colour_from_f16(8, 8, &raw).unwrap();
        let (b, hb) = exr_colour_from_f16(8, 8, &raw).unwrap();
        assert_eq!(a, b);
        assert_eq!(ha, hb);
        let dir = std::env::temp_dir().join(format!("director-exr-rt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("frame_000000.exr");
        std::fs::write(&p, &a).unwrap();
        let img = read_exr(&p).unwrap();
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!(exr_colour_raw_hash(&img).unwrap(), ha);
        assert_eq!(colour_file_raw_hash(&p).unwrap(), ha);
        let r = img.channel_f32("R").unwrap();
        assert_eq!(r[63], 63.0 * 0.25);
        assert!(r.iter().any(|&v| v > 1.0));
        // The image crate (any EXR reader) decodes it too.
        let via_image = image::open(&p).unwrap().to_rgba32f();
        assert_eq!(via_image.get_pixel(7, 7)[0], 63.0 * 0.25);
        let preview = load_colour_rgba8(&p).unwrap();
        assert_eq!(preview.get_pixel(7, 7)[0], 255);
        std::fs::remove_dir_all(&dir).ok();
    }
}
