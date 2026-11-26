use super::*;

// ---------------------------------------------------------------------------
// `fps` (top-level scene property)
// ---------------------------------------------------------------------------

/// The scene's frame rate as an exact rational `num / den` frames per
/// second (the form ffmpeg's `-framerate` takes). `fps = 24` is
/// `24 / 1`; NTSC rates are `[24000, 1001]`, `[30000, 1001]`,
/// `[60000, 1001]`. Always stored reduced (gcd 1).
///
/// The frame index stays the engine's only clock (timeline keyframes
/// are frame numbers); `fps` only converts frames to seconds for the
/// knobs that are written in seconds (emitter `rate` / `lifetime` /
/// physics of simulated particles, loop-10 particle motion, fog
/// noise `scroll`, glTF clip time) and tells `director finish` how
/// fast to play the frames. The default 24 / 1 keeps every one of
/// those computations bit-identical to the pre-`fps` engine: see
/// [`Fps::frame_dt_f32`] and [`Fps::secs_f32`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fps {
    pub num: u32,
    pub den: u32,
}

impl Default for Fps {
    fn default() -> Self {
        Fps { num: 24, den: 1 }
    }
}

impl Fps {
    /// Seconds per frame in f32, computed as `den / num`. For 24 / 1
    /// this is `1.0 / 24.0`, the exact value of the old
    /// `FRAME_DT = 1.0 / 24.0` constants (IEEE division is correctly
    /// rounded, so the runtime quotient equals the folded constant).
    pub fn frame_dt_f32(self) -> f32 {
        self.den as f32 / self.num as f32
    }

    /// Seconds at frame `frame` in f32: `(frame * den) / num`. For
    /// 24 / 1 this is `frame / 24.0` bit for bit (`frame * 1.0` is
    /// exact), the old `tick as f32 / 24.0` glTF clock.
    pub fn secs_f32(self, frame: f32) -> f32 {
        frame * self.den as f32 / self.num as f32
    }

    /// Seconds at frame `frame` in f64: `(frame * den) / num` (the
    /// old fog-noise `frame as f64 / 24.0` for 24 / 1).
    pub fn secs_f64(self, frame: f64) -> f64 {
        frame * self.den as f64 / self.num as f64
    }

    /// Frames per second as f64 (display / duration math only).
    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// `"24"` or `"30000/1001"`: ffmpeg's `-framerate` spelling.
    pub fn ffmpeg(self) -> String {
        if self.den == 1 {
            self.num.to_string()
        } else {
            format!("{}/{}", self.num, self.den)
        }
    }

    /// Build and validate `num / den`: both >= 1, the rate in
    /// [`MIN_FPS`, `MAX_FPS`] frames per second, reduced by the gcd.
    pub fn new(num: u32, den: u32) -> Result<Fps, String> {
        if num == 0 || den == 0 {
            return Err(format!(
                "fps = [{num}, {den}]: numerator and denominator must both be >= 1"
            ));
        }
        let rate = num as f64 / den as f64;
        if !(MIN_FPS..=MAX_FPS).contains(&rate) {
            return Err(format!(
                "fps {} ({rate:.3} frames per second) is out of range: must be between {MIN_FPS} and {MAX_FPS}",
                if den == 1 { num.to_string() } else { format!("[{num}, {den}]") }
            ));
        }
        let g = gcd(num, den);
        Ok(Fps { num: num / g, den: den / g })
    }

    /// Parse an override given on the command line / over MCP: `"24"`
    /// or `"30000/1001"`.
    pub fn parse_arg(s: &str) -> Result<Fps, String> {
        let s = s.trim();
        let (n, d) = match s.split_once('/') {
            Some((n, d)) => (n.trim(), d.trim()),
            None => (s, "1"),
        };
        let parse = |v: &str| {
            v.parse::<u32>().map_err(|_| {
                format!(
                    "fps {s:?} is not an integer or NUM/DEN pair (e.g. 24 or 30000/1001); decimal rates like 29.97 are not exact — use 30000/1001"
                )
            })
        };
        Fps::new(parse(n)?, parse(d)?)
    }
}

impl std::fmt::Display for Fps {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{} ({:.3})", self.num, self.den, self.as_f64())
        }
    }
}

/// The scene's frame rate as a resource, inserted by
/// `setup_scene_file`. Systems read it as `Option<Res<SceneFps>>`:
/// absent (demo / timeline renders) = the default 24 / 1.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct SceneFps(pub Fps);

/// The frame rate a system should use (default 24 / 1 without the
/// resource).
pub fn fps_of(res: Option<&SceneFps>) -> Fps {
    res.map(|r| r.0).unwrap_or_default()
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// Lowest accepted frame rate (frames per second).
pub const MIN_FPS: f64 = 1.0;
/// Highest accepted frame rate (frames per second).
pub const MAX_FPS: f64 = 1000.0;

/// TOML `fps`: an integer (`fps = 30`) or an exact `[num, den]` pair
/// (`fps = [30000, 1001]` for 29.97). A decimal (`fps = 29.97`) is a
/// hard error naming the pair to write instead: 29.97 is not exactly
/// any NTSC rate, and a rounded rate drifts against audio.
#[derive(Clone, Copy, Debug)]
pub struct FpsDto(pub u32, pub u32);

struct FpsVisitor;

impl<'de> Visitor<'de> for FpsVisitor {
    type Value = FpsDto;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an integer frame rate (fps = 24) or an exact [numerator, denominator] pair (fps = [30000, 1001])")
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<FpsDto, E> {
        u32::try_from(v)
            .map(|n| FpsDto(n, 1))
            .map_err(|_| E::custom(format!("fps must be >= 1, got {v}")))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<FpsDto, E> {
        u32::try_from(v)
            .map(|n| FpsDto(n, 1))
            .map_err(|_| E::custom(format!("fps {v} is out of range")))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<FpsDto, E> {
        let hint = match format!("{v}").as_str() {
            "23.976" | "23.98" => " (fps = [24000, 1001])",
            "29.97" => " (fps = [30000, 1001])",
            "59.94" => " (fps = [60000, 1001])",
            "47.952" => " (fps = [48000, 1001])",
            "119.88" => " (fps = [120000, 1001])",
            _ => "",
        };
        Err(E::custom(format!(
            "fps = {v} is not an exact rate: write an integer (fps = 30) or a [numerator, denominator] pair{hint}"
        )))
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<FpsDto, A::Error> {
        let num: u32 = seq
            .next_element()?
            .ok_or_else(|| de::Error::custom("fps = [numerator, denominator] needs two integers"))?;
        let den: u32 = seq
            .next_element()?
            .ok_or_else(|| de::Error::custom("fps = [numerator, denominator] needs two integers"))?;
        if seq.next_element::<u32>()?.is_some() {
            return Err(de::Error::custom(
                "fps = [numerator, denominator] takes exactly two integers",
            ));
        }
        Ok(FpsDto(num, den))
    }
}

impl<'de> Deserialize<'de> for FpsDto {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<FpsDto, D::Error> {
        d.deserialize_any(FpsVisitor)
    }
}

/// Hand-written to match the hand-written `Deserialize` above.
#[cfg(not(target_arch = "wasm32"))]
impl schemars::JsonSchema for FpsDto {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "FpsDto".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "oneOf": [
                { "type": "integer", "minimum": 1 },
                {
                    "type": "array",
                    "items": { "type": "integer", "minimum": 1 },
                    "minItems": 2,
                    "maxItems": 2
                }
            ]
        })
    }
}

pub(super) fn resolve_fps(dto: Option<FpsDto>, source: &str) -> Result<Fps, String> {
    match dto {
        None => Ok(Fps::default()),
        Some(FpsDto(n, d)) => Fps::new(n, d).map_err(|e| format!("{source}: {e}")),
    }
}

// ---------------------------------------------------------------------------
// `[output]` table
// ---------------------------------------------------------------------------

pub const VALID_FRAME_FORMATS: &str = "png8, png16, exr, png";
pub const VALID_BIT_DEPTHS: &str = "8, 16";
pub const VALID_VIDEO_CODECS: &str = "h264, h265, vp9, prores";
pub const VALID_X26X_PRESETS: &str =
    "ultrafast, superfast, veryfast, faster, fast, medium, slow, slower, veryslow";
pub const VALID_PRORES_PROFILES: &str = "proxy, lt, standard, hq, 4444, 4444xq";
pub const VALID_CONTAINERS: &str = "mp4, mov, mkv, webm";
pub const VALID_PIX_FMTS: &str =
    "yuv420p, yuv422p, yuv444p, yuv420p10le, yuv422p10le, yuv444p10le, yuva420p, yuva444p10le";
pub const VALID_AUDIO_EXTENSIONS: &str = "wav, flac, ogg, opus, mp3, m4a, aac";

/// The optional `[output]` table: what the frames are and how
/// `director finish` encodes them. Every key is optional; the table
/// absent (or empty) is exactly the pre-`[output]` engine: opaque
/// 8-bit sRGB PNG frames, H.264 yuv420p MP4.
#[derive(Deserialize, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct OutputDto {
    /// Clear the background to alpha 0 instead of the sky / style
    /// colour, so frames carry real coverage alpha for compositing.
    /// PNG frames hold straight (non-premultiplied) alpha. Default
    /// false. Hard errors: with `[sky]` (the dome is opaque geometry
    /// covering the background) and with post passes that do not
    /// preserve alpha (see docs/agent-guide.md, Output).
    #[serde(default)]
    pub(super) transparent_background: Option<bool>,
    /// Frame file format: "png8" (default; 8-bit sRGB RGBA PNG, the
    /// original frames), "png16" (16-bit sRGB RGBA PNG: the same
    /// pipeline read back from a 16-bit linear target, sRGB-encoded on the
    /// CPU; round(v / 257) is the png8 value or one code away), "exr"
    /// (half-float RGBA OpenEXR, scene-linear: the HDR frame before
    /// tonemapping, unclamped, premultiplied alpha). "png" is the
    /// older spelling: png8, or png16 with bit_depth = 16. exr is a
    /// hard error with passes that run after tonemapping ([post]
    /// film_grain / halftone, [aa] fxaa / smaa / sharpening_strength,
    /// a post.color shader patch), with [color-grading] (graded inside
    /// the tonemapping pass, which exr switches off) and with
    /// `director finish`.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_FRAME_FORMATS))))]
    pub(super) format: Option<String>,
    /// Older spelling of the PNG depth: 8 or 16, only with format
    /// absent or "png" (16 = "png16"); with "png8" / "png16" it must
    /// agree, and with "exr" it is a hard error.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = [8, 16])))]
    pub(super) bit_depth: Option<u32>,
    /// Encode settings `director finish` / MCP `finish_video` use for
    /// this render (recorded in manifest.json). Per-call flags and
    /// arguments override them.
    #[serde(default)]
    pub(super) video: Option<VideoDto>,
    /// Build the per-instance draw data on the CPU in a fixed order
    /// (Bevy's `NoIndirectDrawing` on every 3D camera, the planar
    /// reflectors' cameras included) instead of on the GPU. Default
    /// false. The GPU path places instances with atomic adds, so on a
    /// driver that runs one dispatch on several threads (lavapipe) the
    /// order of instances inside one multi-draw can change from run to
    /// run, and where they overlap at equal depth or with blending a
    /// few pixels change by one code value (docs/determinism.md §3b).
    /// With the key the same input gives the same bytes on every run.
    /// It changes the bytes of the scene (CPU-built instance order) and
    /// costs speed on scenes with many instances.
    #[serde(default)]
    pub(super) stable_instance_order: Option<bool>,
}

/// `[output.video]`: the ffmpeg encode `director finish` runs.
#[derive(Deserialize, Default, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct VideoDto {
    /// Video codec: "h264" (libx264, default), "h265" (libx265),
    /// "vp9" (libvpx-vp9), "prores" (prores_ks). The local ffmpeg
    /// must have the encoder (checked by finish).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_VIDEO_CODECS))))]
    pub(super) codec: Option<String>,
    /// Constant rate factor (quality; lower = better, bigger).
    /// h264 / h265: 0..=51 (encoder default 23 / 28 when absent).
    /// vp9: 0..=63 (default 31). Not valid for prores (use profile).
    #[serde(default)]
    pub(super) crf: Option<u32>,
    /// x264 / x265 speed preset (h264 / h265 only), e.g. "medium"
    /// (the encoder default when absent).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_X26X_PRESETS))))]
    pub(super) preset: Option<String>,
    /// Pixel format of the encoded video; the allowed set depends on
    /// the codec. Default yuv420p (h264 / h265 / vp9), yuv422p10le
    /// (prores); yuva420p (vp9) / yuva444p10le (prores) for a
    /// transparent render.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PIX_FMTS))))]
    pub(super) pix_fmt: Option<String>,
    /// ProRes profile (prores only): proxy, lt, standard, hq
    /// (default for 4:2:2), 4444 (default for 4:4:4 / alpha), 4444xq.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PRORES_PROFILES))))]
    pub(super) profile: Option<String>,
    /// Container. Default: derived from the output file's extension;
    /// when set, the extension must match it.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_CONTAINERS))))]
    pub(super) container: Option<String>,
    /// Audio file to mux (relative to the scene file; wav, flac, ogg,
    /// opus, mp3, m4a, aac). Hashed into the manifest. Trimmed to the
    /// video duration when longer, padded with silence when shorter.
    /// Mutually exclusive with `--audio-bed`.
    #[serde(default)]
    pub(super) audio: Option<String>,
    /// Audio bitrate in kbit/s (32..=512), default 192. Only with
    /// `audio`.
    #[serde(default)]
    pub(super) audio_bitrate: Option<u32>,
}

/// The resolved `[output]` table. `Default` = no table: opaque 8-bit
/// PNG, no encode settings (finish uses its legacy H.264 command).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputSettings {
    pub transparent_background: bool,
    /// Frame file format (`format`; default png8).
    pub format: crate::frame_format::FrameFormat,
    pub video: Option<VideoSettings>,
    /// `stable_instance_order` (default false).
    pub stable_instance_order: bool,
}

impl OutputSettings {
    /// The manifest record (always written by a current renderer).
    pub fn record(&self) -> crate::manifest::OutputRecord {
        use crate::frame_format::FrameFormat;
        let f = self.format;
        crate::manifest::OutputRecord {
            transparent_background: self.transparent_background,
            format: f.record_format().to_string(),
            bit_depth: f.bit_depth(),
            alpha: match (self.transparent_background, f) {
                (false, _) => "opaque",
                (true, FrameFormat::Exr) => "premultiplied",
                (true, _) => "straight",
            }
            .to_string(),
            transfer: match f {
                FrameFormat::Png8 => None,
                FrameFormat::Png16 => Some("srgb".to_string()),
                FrameFormat::Exr => Some("linear".to_string()),
            },
            stage: match f {
                FrameFormat::Png8 => None,
                FrameFormat::Png16 => Some("display (after tonemapping)".to_string()),
                FrameFormat::Exr => Some("scene-linear (before tonemapping)".to_string()),
            },
            video: self.video.clone(),
        }
    }
}

/// A supplied audio file: canonical path + SHA-256 of its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
pub struct AudioInput {
    pub path: String,
    pub sha256: String,
}

/// `[output.video]`, resolved: every field still optional (absent =
/// the encoder's / finish's default), statically validated.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
pub struct VideoSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crf: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pix_fmt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_bitrate: Option<u32>,
}

impl VideoSettings {
    /// True when nothing is set: finish then runs its legacy command.
    pub fn is_default(&self) -> bool {
        *self == VideoSettings::default()
    }

    /// Per-call overrides win field by field. An override that names a
    /// different codec drops the scene's codec-specific fields (crf,
    /// preset, pix_fmt, profile, container): they were chosen for the
    /// scene's codec and would mostly be invalid for the new one. The
    /// audio fields carry over.
    pub fn overridden_by(&self, o: &VideoSettings) -> VideoSettings {
        let same_codec = o.codec.is_none() || o.codec == self.codec;
        let base = if same_codec {
            self.clone()
        } else {
            VideoSettings {
                audio: self.audio.clone(),
                audio_bitrate: self.audio_bitrate,
                ..VideoSettings::default()
            }
        };
        VideoSettings {
            codec: o.codec.clone().or_else(|| base.codec.clone()),
            crf: o.crf.or(base.crf),
            preset: o.preset.clone().or_else(|| base.preset.clone()),
            pix_fmt: o.pix_fmt.clone().or_else(|| base.pix_fmt.clone()),
            profile: o.profile.clone().or_else(|| base.profile.clone()),
            container: o.container.clone().or_else(|| base.container.clone()),
            audio: o.audio.clone().or_else(|| self.audio.clone()),
            audio_bitrate: o.audio_bitrate.or(self.audio_bitrate),
        }
    }
}

/// One codec's allowlists (see [`codec_spec`]).
pub struct CodecSpec {
    /// The ffmpeg encoder (`ffmpeg -encoders` name).
    pub encoder: &'static str,
    pub pix_fmts: &'static [&'static str],
    /// Pixel formats that carry alpha (subset of `pix_fmts`).
    pub alpha_pix_fmts: &'static [&'static str],
    pub default_pix_fmt: &'static str,
    pub default_alpha_pix_fmt: Option<&'static str>,
    pub containers: &'static [&'static str],
    /// Inclusive crf range; `None` = crf not supported.
    pub crf: Option<(u32, u32)>,
    /// crf used when none is given (`None` = do not pass one; the
    /// encoder's own default applies).
    pub default_crf: Option<u32>,
    pub presets: bool,
    pub profiles: bool,
}

const X26X_PIX: &[&str] = &["yuv420p", "yuv422p", "yuv444p"];
const X265_PIX: &[&str] = &[
    "yuv420p", "yuv422p", "yuv444p", "yuv420p10le", "yuv422p10le", "yuv444p10le",
];

/// The codec table. Only codecs whose encoder this engine has been
/// checked against are listed; finish additionally checks the local
/// ffmpeg actually has the encoder.
pub fn codec_spec(name: &str) -> Option<CodecSpec> {
    Some(match name {
        "h264" => CodecSpec {
            encoder: "libx264",
            pix_fmts: X26X_PIX,
            alpha_pix_fmts: &[],
            default_pix_fmt: "yuv420p",
            default_alpha_pix_fmt: None,
            containers: &["mp4", "mov", "mkv"],
            crf: Some((0, 51)),
            default_crf: None,
            presets: true,
            profiles: false,
        },
        "h265" => CodecSpec {
            encoder: "libx265",
            pix_fmts: X265_PIX,
            alpha_pix_fmts: &[],
            default_pix_fmt: "yuv420p",
            default_alpha_pix_fmt: None,
            containers: &["mp4", "mov", "mkv"],
            crf: Some((0, 51)),
            default_crf: None,
            presets: true,
            profiles: false,
        },
        "vp9" => CodecSpec {
            encoder: "libvpx-vp9",
            pix_fmts: &["yuv420p", "yuva420p", "yuv444p"],
            alpha_pix_fmts: &["yuva420p"],
            default_pix_fmt: "yuv420p",
            default_alpha_pix_fmt: Some("yuva420p"),
            containers: &["webm", "mkv"],
            crf: Some((0, 63)),
            default_crf: Some(31),
            presets: false,
            profiles: false,
        },
        "prores" => CodecSpec {
            encoder: "prores_ks",
            pix_fmts: &["yuv422p10le", "yuv444p10le", "yuva444p10le"],
            alpha_pix_fmts: &["yuva444p10le"],
            default_pix_fmt: "yuv422p10le",
            default_alpha_pix_fmt: Some("yuva444p10le"),
            containers: &["mov"],
            crf: None,
            default_crf: None,
            presets: false,
            profiles: true,
        },
        _ => return None,
    })
}

/// `v` is one of the comma-separated values of `list` (the `VALID_*`
/// constants; `schema_enum` is native-only).
fn in_list(list: &str, v: &str) -> bool {
    list.split(',').any(|x| x.trim() == v)
}

/// prores_ks `-profile:v` number for a profile name.
fn prores_profile_number(name: &str) -> Option<u32> {
    Some(match name {
        "proxy" => 0,
        "lt" => 1,
        "standard" => 2,
        "hq" => 3,
        "4444" => 4,
        "4444xq" => 5,
        _ => return None,
    })
}

/// Static validation of encode settings (no ffmpeg, no files): codec,
/// crf range, preset / profile applicability, pix_fmt and container
/// allowlists per codec, profile vs chroma, audio bitrate range. Used
/// by the scene loader and again by finish on the merged settings.
pub fn validate_video(v: &VideoSettings) -> Result<(), String> {
    let codec = v.codec.as_deref().unwrap_or("h264");
    let spec = codec_spec(codec).ok_or_else(|| {
        format!("[output.video] unknown codec {codec:?}; valid codecs: {VALID_VIDEO_CODECS}")
    })?;
    if let Some(crf) = v.crf {
        match spec.crf {
            None => {
                return Err(format!(
                    "[output.video] crf does not apply to codec {codec:?} (prores quality is set by profile: {VALID_PRORES_PROFILES})"
                ))
            }
            Some((lo, hi)) if crf < lo || crf > hi => {
                return Err(format!(
                    "[output.video] crf {crf} is out of range for codec {codec:?}: must be {lo}..={hi}"
                ))
            }
            _ => {}
        }
    }
    if let Some(p) = &v.preset {
        if !spec.presets {
            return Err(format!(
                "[output.video] preset applies to codecs \"h264\" / \"h265\" only, not {codec:?}"
            ));
        }
        if !in_list(VALID_X26X_PRESETS, p) {
            return Err(format!(
                "[output.video] unknown preset {p:?}; valid presets: {VALID_X26X_PRESETS}"
            ));
        }
    }
    if let Some(pf) = &v.pix_fmt {
        if !spec.pix_fmts.contains(&pf.as_str()) {
            return Err(format!(
                "[output.video] pix_fmt {pf:?} is not valid for codec {codec:?}; valid: {}",
                spec.pix_fmts.join(", ")
            ));
        }
    }
    if let Some(c) = &v.container {
        if !spec.containers.contains(&c.as_str()) {
            return Err(format!(
                "[output.video] container {c:?} cannot hold codec {codec:?}; valid: {}",
                spec.containers.join(", ")
            ));
        }
    }
    if let Some(p) = &v.profile {
        if !spec.profiles {
            return Err(format!(
                "[output.video] profile applies to codec \"prores\" only, not {codec:?}"
            ));
        }
        if prores_profile_number(p).is_none() {
            return Err(format!(
                "[output.video] unknown prores profile {p:?}; valid profiles: {VALID_PRORES_PROFILES}"
            ));
        }
        let is_4444 = p.starts_with("4444");
        if let Some(pf) = &v.pix_fmt {
            let pf_444 = pf.contains("444");
            if is_4444 != pf_444 {
                return Err(format!(
                    "[output.video] prores profile {p:?} needs a {} pix_fmt, got {pf:?}",
                    if is_4444 { "4:4:4 (yuv444p10le / yuva444p10le)" } else { "4:2:2 (yuv422p10le)" }
                ));
            }
        }
    }
    if let Some(b) = v.audio_bitrate {
        if v.audio.is_none() {
            return Err(
                "[output.video] audio_bitrate is set without audio — set audio or remove audio_bitrate"
                    .to_string(),
            );
        }
        if !(32..=512).contains(&b) {
            return Err(format!(
                "[output.video] audio_bitrate {b} is out of range: must be 32..=512 (kbit/s)"
            ));
        }
    }
    Ok(())
}

/// The concrete ffmpeg video encode for one finish call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodePlan {
    pub codec: String,
    pub encoder: String,
    pub pix_fmt: String,
    pub container: String,
    /// Encoder arguments after `-c:v <encoder>` (pix_fmt, crf, preset,
    /// profile, tags), in order.
    pub video_args: Vec<String>,
    /// Output arguments (`-movflags +faststart` for mp4 / mov).
    pub mux_args: Vec<String>,
    /// Audio encoder + bitrate for a supplied audio file.
    pub audio_codec: &'static str,
    pub audio_bitrate_kbps: u32,
    /// True when the chosen pix_fmt carries alpha.
    pub alpha: bool,
}

/// Turn validated settings into an ffmpeg plan for output `out_ext`
/// (the output file's extension, lowercase, without the dot).
/// `transparent` is the render's `transparent_background`: a
/// non-alpha pix_fmt for a transparent render is a hard error naming
/// the alpha-capable choices.
///
/// `legacy` (no settings at all, opaque render): the exact pre-
/// `[output]` command — `-c:v libx264 -pix_fmt yuv420p` and
/// `-movflags +faststart` — for any extension, so every existing
/// `director finish` call produces the same file as before.
pub fn plan_encode(v: &VideoSettings, transparent: bool, out_ext: &str) -> Result<EncodePlan, String> {
    validate_video(v)?;
    let codec = v.codec.as_deref().unwrap_or("h264");
    let spec = codec_spec(codec).expect("validated codec");
    let legacy = v.is_default() && !transparent;
    let container = match (&v.container, legacy) {
        (Some(c), _) => {
            if out_ext != c {
                return Err(format!(
                    "[output.video] container {c:?} contradicts the output file extension .{out_ext} — name the output *.{c} or change container"
                ));
            }
            c.clone()
        }
        (None, true) => out_ext.to_string(),
        (None, false) => {
            if !spec.containers.contains(&out_ext) {
                return Err(format!(
                    "output extension .{out_ext} is not a container for codec {codec:?}; use one of: {}",
                    spec.containers.iter().map(|c| format!(".{c}")).collect::<Vec<_>>().join(", ")
                ));
            }
            out_ext.to_string()
        }
    };
    let pix_fmt = match &v.pix_fmt {
        Some(p) => p.clone(),
        None if transparent => match spec.default_alpha_pix_fmt {
            Some(p) => p.to_string(),
            None => spec.default_pix_fmt.to_string(),
        },
        None => spec.default_pix_fmt.to_string(),
    };
    let alpha = spec.alpha_pix_fmts.contains(&pix_fmt.as_str());
    if transparent && !alpha {
        return Err(format!(
            "this render has a transparent background, but codec {codec:?} with pix_fmt {pix_fmt:?} cannot carry alpha (the alpha would be dropped silently). Use an alpha-capable encode: codec = \"prores\" + pix_fmt = \"yuva444p10le\" (.mov), or codec = \"vp9\" + pix_fmt = \"yuva420p\" (.webm)"
        ));
    }
    let mut video_args = vec!["-pix_fmt".to_string(), pix_fmt.clone()];
    if let Some(crf) = v.crf.or(spec.default_crf) {
        video_args.push("-crf".to_string());
        video_args.push(crf.to_string());
        if codec == "vp9" {
            // libvpx-vp9 constant-quality mode needs a zero bitrate.
            video_args.push("-b:v".to_string());
            video_args.push("0".to_string());
        }
    }
    if let Some(p) = &v.preset {
        video_args.push("-preset".to_string());
        video_args.push(p.clone());
    }
    if codec == "prores" {
        let profile = v.profile.clone().unwrap_or_else(|| {
            if pix_fmt.contains("444") { "4444".to_string() } else { "hq".to_string() }
        });
        let n = prores_profile_number(&profile).expect("validated profile");
        video_args.push("-profile:v".to_string());
        video_args.push(n.to_string());
        if alpha {
            video_args.push("-alpha_bits".to_string());
            video_args.push("16".to_string());
        }
        video_args.push("-vendor".to_string());
        video_args.push("apl0".to_string());
    }
    if codec == "h265" {
        // x265 prints its banner and stats on stderr at the default
        // level; keep finish's output as quiet as the other codecs.
        video_args.push("-x265-params".to_string());
        video_args.push("log-level=error".to_string());
    }
    if codec == "h265" && (container == "mp4" || container == "mov") {
        // QuickTime / Apple players need the hvc1 tag for HEVC.
        video_args.push("-tag:v".to_string());
        video_args.push("hvc1".to_string());
    }
    let mux_args = if legacy || container == "mp4" || container == "mov" {
        vec!["-movflags".to_string(), "+faststart".to_string()]
    } else {
        Vec::new()
    };
    let audio_codec = if container == "webm" { "libopus" } else { "aac" };
    Ok(EncodePlan {
        codec: codec.to_string(),
        encoder: spec.encoder.to_string(),
        pix_fmt,
        container,
        video_args,
        mux_args,
        audio_codec,
        audio_bitrate_kbps: v.audio_bitrate.unwrap_or(192),
        alpha,
    })
}

/// Resolve an audio path for the manifest: relative to the scene
/// file's directory (`base_dir`; CWD for an inline scene), canonical,
/// hashed. Native only — the web build has no file output, so the
/// path is kept as written and the table is inert there.
fn resolve_audio_input(path: &str, base_dir: Option<&Path>, source: &str) -> Result<AudioInput, String> {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !in_list(VALID_AUDIO_EXTENSIONS, &ext) {
        return Err(format!(
            "{source}: [output.video] audio {path:?}: unsupported extension; valid: {VALID_AUDIO_EXTENSIONS}"
        ));
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = base_dir;
        Ok(AudioInput { path: path.to_string(), sha256: String::new() })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let joined = match base_dir {
            Some(b) => b.join(path),
            None => PathBuf::from(path),
        };
        let canonical = std::fs::canonicalize(&joined).map_err(|e| {
            format!(
                "{source}: [output.video] audio {path:?}: cannot read {}: {e} (audio paths resolve relative to the scene file's directory)",
                joined.display()
            )
        })?;
        let sha256 = crate::manifest::hash_file(&canonical)
            .map_err(|e| format!("{source}: [output.video] audio {path:?}: {e}"))?;
        Ok(AudioInput { path: canonical.to_string_lossy().into_owned(), sha256 })
    }
}

/// Resolve `[output]`. Cross-table rules (transparent background vs
/// sky / post passes) are checked here too, since they need the rest
/// of the resolved scene; see `check_transparent_compat`.
pub(super) fn resolve_output(
    dto: Option<OutputDto>,
    source: &str,
    base_dir: Option<&Path>,
) -> Result<OutputSettings, String> {
    let Some(dto) = dto else {
        return Ok(OutputSettings::default());
    };
    let format = resolve_frame_format(dto.format.as_deref(), dto.bit_depth)
        .map_err(|e| format!("{source}: [output] {e}"))?;
    let video = match dto.video {
        None => None,
        Some(v) => {
            let audio = match &v.audio {
                Some(p) => Some(resolve_audio_input(p, base_dir, source)?),
                None => None,
            };
            let settings = VideoSettings {
                codec: v.codec,
                crf: v.crf,
                preset: v.preset,
                pix_fmt: v.pix_fmt,
                profile: v.profile,
                container: v.container,
                audio,
                audio_bitrate: v.audio_bitrate,
            };
            validate_video(&settings).map_err(|e| format!("{source}: {e}"))?;
            let transparent = dto.transparent_background.unwrap_or(false);
            // A transparent render with an explicit non-alpha encode
            // is contradictory: fail at parse time, not at finish.
            if transparent && (settings.codec.is_some() || settings.pix_fmt.is_some()) {
                let ext = settings
                    .container
                    .clone()
                    .or_else(|| {
                        codec_spec(settings.codec.as_deref().unwrap_or("h264"))
                            .map(|s| s.containers[0].to_string())
                    })
                    .unwrap_or_default();
                plan_encode(&settings, true, &ext).map_err(|e| format!("{source}: [output] {e}"))?;
            }
            Some(settings)
        }
    };
    Ok(OutputSettings {
        transparent_background: dto.transparent_background.unwrap_or(false),
        format,
        video,
        stable_instance_order: dto.stable_instance_order.unwrap_or(false),
    })
}

/// `format` + the older `bit_depth` key -> the frame format. "png" is
/// the older spelling (8-bit unless bit_depth = 16); "png8" / "png16"
/// with a disagreeing bit_depth, and "exr" with any bit_depth, are
/// contradictions (hard errors).
fn resolve_frame_format(
    format: Option<&str>,
    bit_depth: Option<u32>,
) -> Result<crate::frame_format::FrameFormat, String> {
    use crate::frame_format::FrameFormat;
    if let Some(b) = bit_depth {
        if b != 8 && b != 16 {
            return Err(format!("bit_depth {b} is not valid; valid: {VALID_BIT_DEPTHS}"));
        }
    }
    match format {
        None | Some("png") => Ok(match bit_depth {
            Some(16) => FrameFormat::Png16,
            _ => FrameFormat::Png8,
        }),
        Some("exr") => match bit_depth {
            None => Ok(FrameFormat::Exr),
            Some(b) => Err(format!(
                "format = \"exr\" with bit_depth = {b}: EXR frames are half float; bit_depth only applies to \"png\" — remove bit_depth"
            )),
        },
        Some(name) => match FrameFormat::from_name(name) {
            Some(f) => match bit_depth {
                Some(b) if b != f.bit_depth() => Err(format!(
                    "format = {name:?} contradicts bit_depth = {b} — remove bit_depth (the format names the depth)"
                )),
                _ => Ok(f),
            },
            None => Err(format!("unknown format {name:?}; valid formats: {VALID_FRAME_FORMATS}")),
        },
    }
}

/// Everything `check_format_compat` looks at.
pub struct FormatCtx {
    pub film_grain: bool,
    pub halftone: bool,
    pub fxaa: bool,
    pub smaa: bool,
    pub post_patch: bool,
    /// WP-B1 `[color-grading]`: Bevy grades inside the tonemapping
    /// pass, which an EXR render switches off (`Tonemapping::None`).
    pub color_grading: bool,
    /// WP-B1 `[aa] sharpening_strength`: CAS runs after tonemapping.
    pub sharpening: bool,
}

/// `format = "exr"` cross-table rules. An EXR frame is the HDR main
/// texture before tonemapping; the passes below run AFTER the
/// tonemapper, on display-referred values, so they have no defined
/// result on scene-linear data: hard errors rather than a silently
/// different effect. png8 / png16 accept every pass.
pub fn check_format_compat(
    source: &str,
    format: crate::frame_format::FrameFormat,
    c: &FormatCtx,
) -> Result<(), String> {
    if format != crate::frame_format::FrameFormat::Exr {
        return Ok(());
    }
    let mut bad: Vec<&str> = Vec::new();
    if c.film_grain {
        bad.push("[post] film_grain");
    }
    if c.halftone {
        bad.push("[post] halftone");
    }
    if c.fxaa {
        bad.push("[aa] fxaa (keep the default MSAA, which resolves before tonemapping)");
    }
    if c.smaa {
        bad.push("[aa] smaa (use msaa instead)");
    }
    if c.post_patch {
        bad.push("[shader-patch] hook \"post.color\"");
    }
    if c.sharpening {
        bad.push("[aa] sharpening_strength (contrast adaptive sharpening runs after tonemapping)");
    }
    if c.color_grading {
        bad.push("[color-grading] (Bevy applies the grading inside the tonemapping pass, which an EXR render switches off — even its pre-tonemap parts would silently do nothing; grade the EXR downstream)");
    }
    if bad.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{source}: [output] format = \"exr\" (scene-linear, before tonemapping) cannot be combined with passes that run after tonemapping on display values: {} — remove those, or use format = \"png16\"",
        bad.join("; ")
    ))
}

/// Everything `check_transparent_compat` looks at, borrowed from the
/// resolved scene.
pub(super) struct TransparentCtx<'a> {
    /// WP-B3 `[skybox]` present.
    pub has_skybox: bool,
    /// WP-B3 `[atmosphere]` present.
    pub has_atmosphere: bool,
    pub has_sky: bool,
    pub post: &'a PostSettings,
    pub dof_enabled: bool,
    pub fxaa: bool,
    pub volumetrics: bool,
    pub water: bool,
    pub post_patch: bool,
    /// WP-B1: `[aa] sharpening_strength` is on.
    pub sharpening: bool,
    /// WP-B1: the `[color-grading]` key (static or animated) that maps
    /// black to non-black — a section `lift` != 0 or `contrast` != 1
    /// (Bevy: `0.5 + (c - 0.5) * contrast`, then `c * gain + lift`).
    pub grading_lifts_black: Option<String>,
    /// Names of entities whose material has specular transmission.
    pub transmissive: Vec<String>,
    /// Names of simulated emitters with `blend = "additive"`.
    pub additive_emitters: Vec<String>,
    /// WP-B4: (entity name, alpha_mode) of materials whose blend can
    /// put colour where there is no coverage or change colour without
    /// alpha: "add", "premultiplied", "multiply".
    pub non_coverage_alpha_modes: Vec<(String, &'static str)>,
}

/// `transparent_background` cross-table rules. Each rule is a
/// measured result (frame 12 of the mechanism's example scene,
/// rendered with and without a transparent clear, lavapipe):
///
/// * Alpha overwritten with 1 on every pixel: `[post] vignette`,
///   `[post] chromatic_aberration`, `[dof]` (Bevy's effect-stack and
///   DoF passes write opaque alpha).
/// * Light written where there is no coverage (RGB > 0 under alpha
///   0, which straight-alpha PNG cannot hold; un-premultiplying also
///   amplifies it at partial-alpha edges): `[post] bloom`,
///   `[post] film_grain`, `[volumetrics]`, `[shader-patch]` hook
///   `post.color`, emitters with `blend = "additive"`.
/// * Colour-only anti-aliasing: `[aa] fxaa` blends RGB across edges
///   but leaves alpha binary (dark fringes after compositing; MSAA,
///   the default, resolves alpha too).
/// * Background refraction: `[water]` and materials with specular
///   `transmission` refract the screen behind them — with a
///   transparent clear there is nothing to refract, yet the surface
///   stays opaque.
/// * `[sky]`: the dome is opaque geometry covering the background.
///
/// Everything else measured keeps alpha (covered pixels byte-equal
/// to the opaque render): pbr / toon / flat / wire, tonemapping,
/// halftone, SSAO, SSR, GI, reflection probes, decals, outlines,
/// distance fog, motion blur, alpha / opaque particles, MSAA off.
/// `[post] auto_exposure` keeps alpha but meters the transparent
/// (black) background too, so its exposure differs from the opaque
/// render's.
pub(super) fn check_transparent_compat(source: &str, c: &TransparentCtx) -> Result<(), String> {
    let mut bad: Vec<String> = Vec::new();
    if c.has_sky {
        bad.push("[sky] (the dome is opaque geometry covering the whole background; the [environment] preset still lights the scene without it)".into());
    }
    if c.has_skybox {
        bad.push("[skybox] (the cubemap paints every background pixel)".into());
    }
    if c.has_atmosphere {
        bad.push("[atmosphere] (the scattering sky paints every background pixel)".into());
    }
    if c.post.vignette.is_some() {
        bad.push("[post] vignette (the pass writes alpha 1 on every pixel)".into());
    }
    if c.post.chromatic_aberration.is_some() {
        bad.push("[post] chromatic_aberration (the pass writes alpha 1 on every pixel)".into());
    }
    if c.dof_enabled {
        bad.push("[dof] (the pass writes alpha 1 on every pixel)".into());
    }
    if c.post.bloom.is_some() {
        bad.push("[post] bloom (glow spreads onto pixels with no coverage; straight-alpha PNG cannot hold light under alpha 0)".into());
    }
    if c.post.film_grain.is_some() {
        bad.push("[post] film_grain (grain lands on pixels with no coverage, and un-premultiplying amplifies it at edges)".into());
    }
    if c.volumetrics {
        bad.push("[volumetrics] (in-scattered light fills pixels with no coverage)".into());
    }
    if c.post_patch {
        bad.push("[shader-patch] hook \"post.color\" (rewrites the colour of background pixels)".into());
    }
    if c.fxaa {
        bad.push("[aa] fxaa (anti-aliases colour but not alpha; keep the default MSAA)".into());
    }
    if c.post.lens_distortion.is_some() {
        bad.push("[post] lens_distortion (an effect-stack pass like vignette: it writes alpha 1 on every pixel, and it moves pixels without moving their coverage)".into());
    }
    if c.sharpening {
        bad.push("[aa] sharpening_strength (sharpens colour across coverage edges against the empty background but leaves alpha unchanged, the fxaa case)".into());
    }
    if let Some(k) = &c.grading_lifts_black {
        bad.push(format!("[color-grading] {k} (maps black to non-black, which puts colour on pixels with no coverage)"));
    }
    if c.water {
        bad.push("[water] (screen-space transmission refracts the background, which is empty)".into());
    }
    for name in &c.transmissive {
        bad.push(format!("entity {name:?} material transmission (screen-space transmission refracts the background, which is empty)"));
    }
    for name in &c.additive_emitters {
        bad.push(format!("emitter {name:?} blend = \"additive\" (adds light with no coverage; use blend = \"alpha\")"));
    }
    for (name, mode) in &c.non_coverage_alpha_modes {
        bad.push(format!("entity {name:?} [entity.material] alpha_mode = {mode:?} (adds or multiplies colour without matching coverage alpha; use alpha_mode = \"blend\")"));
    }
    if bad.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{source}: [output] transparent_background = true cannot be combined with: {} — remove those, or set transparent_background = false",
        bad.join("; ")
    ))
}

/// The `format` cross-table rules for a resolved scene (see
/// [`check_format_compat`]).
pub fn check_scene_format(scene: &ParsedScene, source: &str) -> Result<(), String> {
    check_format_compat(
        source,
        scene.output.format,
        &FormatCtx {
            film_grain: scene.post.film_grain.is_some(),
            halftone: scene.post.halftone.is_some(),
            fxaa: scene.aa.fxaa.is_some(),
            smaa: scene.aa.smaa.is_some(),
            post_patch: scene.shader_patch.as_ref().is_some_and(|p| !p.hook.is_material_hook()),
            color_grading: scene.post.color_grading.is_some(),
            sharpening: scene.aa.cas.is_some(),
        },
    )
}

/// A per-call frame format override (CLI `--format`, MCP `format`):
/// replaces `[output] format` and re-checks the cross-table rules, so
/// an override can never produce a combination the scene key refuses.
pub fn set_frame_format(
    scene: &mut ParsedScene,
    format: crate::frame_format::FrameFormat,
    source: &str,
) -> Result<(), String> {
    scene.output.format = format;
    check_scene_format(scene, source)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "name = \"t\"\nstyle = \"pbr\"\nduration_frames = 4\n";

    fn parse(extra: &str) -> Result<ParsedScene, String> {
        parse_scene_text(&format!("{BASE}{extra}\n[[entity]]\nname = \"c\"\nshape = \"cube\"\nsize = [1.0, 1.0, 1.0]\nposition = [0.0, 0.0, 0.0]\ncolor = [200, 100, 50]\n"), "inline scene")
    }

    fn err(extra: &str) -> String {
        parse(extra).expect_err("scene must be rejected")
    }

    #[test]
    fn fps_default_is_24_and_bit_identical_dt() {
        let s = parse("").unwrap();
        assert_eq!(s.fps, Fps { num: 24, den: 1 });
        assert_eq!(s.fps.frame_dt_f32().to_bits(), (1.0f32 / 24.0).to_bits());
        for f in [0u32, 1, 7, 23, 24, 1000, 99_999] {
            assert_eq!(s.fps.secs_f32(f as f32).to_bits(), (f as f32 / 24.0).to_bits());
            assert_eq!(s.fps.secs_f64(f as f64).to_bits(), (f as f64 / 24.0).to_bits());
        }
        assert_eq!(s.output, OutputSettings::default());
    }

    #[test]
    fn fps_integer_and_pair_parse_and_reduce() {
        assert_eq!(parse("fps = 30").unwrap().fps, Fps { num: 30, den: 1 });
        assert_eq!(parse("fps = [30000, 1001]").unwrap().fps, Fps { num: 30000, den: 1001 });
        assert_eq!(parse("fps = [48, 2]").unwrap().fps, Fps { num: 24, den: 1 });
        assert_eq!(Fps::parse_arg("30000/1001").unwrap(), Fps { num: 30000, den: 1001 });
        assert_eq!(Fps::parse_arg("25").unwrap().ffmpeg(), "25");
        assert_eq!(Fps { num: 24000, den: 1001 }.ffmpeg(), "24000/1001");
    }

    #[test]
    fn fps_bad_values_error() {
        assert!(err("fps = 29.97").contains("fps = [30000, 1001]"), "{}", err("fps = 29.97"));
        assert!(err("fps = 0").contains("fps"));
        assert!(err("fps = [1, 0]").contains("denominator"));
        assert!(err("fps = 5000").contains("out of range"));
        assert!(err("fps = [1, 2, 3]").contains("exactly two"));
        assert!(Fps::parse_arg("29.97").unwrap_err().contains("30000/1001"));
    }

    #[test]
    fn output_unknown_keys_error() {
        assert!(err("[output]\ntransparent_backgroud = true").contains("transparent_backgroud"));
        assert!(err("[output.video]\ncodek = \"h264\"").contains("codek"));
    }

    #[test]
    fn output_format_and_bit_depth_rules() {
        use crate::frame_format::FrameFormat;
        let fmt = |extra: &str| parse(extra).unwrap().output.format;
        assert_eq!(fmt(""), FrameFormat::Png8);
        assert_eq!(fmt("[output]\nformat = \"png\"\nbit_depth = 8"), FrameFormat::Png8);
        assert_eq!(fmt("[output]\nformat = \"png8\""), FrameFormat::Png8);
        assert_eq!(fmt("[output]\nformat = \"png16\""), FrameFormat::Png16);
        assert_eq!(fmt("[output]\nbit_depth = 16"), FrameFormat::Png16);
        assert_eq!(fmt("[output]\nformat = \"png\"\nbit_depth = 16"), FrameFormat::Png16);
        assert_eq!(fmt("[output]\nformat = \"png16\"\nbit_depth = 16"), FrameFormat::Png16);
        assert_eq!(fmt("[output]\nformat = \"exr\""), FrameFormat::Exr);
        assert!(err("[output]\nformat = \"png8\"\nbit_depth = 16").contains("contradicts"));
        assert!(err("[output]\nformat = \"png16\"\nbit_depth = 8").contains("contradicts"));
        assert!(err("[output]\nformat = \"exr\"\nbit_depth = 16").contains("remove bit_depth"));
        assert!(err("[output]\nformat = \"tiff\"").contains("valid formats"));
        assert!(err("[output]\nbit_depth = 12").contains("valid"));
        // Default output records exactly what it always did.
        let rec = parse("").unwrap().output.record();
        assert_eq!((rec.format.as_str(), rec.bit_depth, rec.transfer.clone(), rec.stage.clone()), ("png", 8, None, None));
        let rec = parse("[output]\nformat = \"exr\"\ntransparent_background = true").unwrap().output.record();
        assert_eq!((rec.format.as_str(), rec.bit_depth, rec.alpha.as_str()), ("exr", 16, "premultiplied"));
    }

    #[test]
    fn exr_refuses_post_tonemap_passes() {
        for extra in [
            "[post]\nfilm_grain_strength = 0.1",
            "[aa]\nfxaa = true",
        ] {
            let e = err(&format!("[output]\nformat = \"exr\"\n{extra}"));
            assert!(e.contains("after tonemapping"), "{extra}: {e}");
            assert!(parse(&format!("[output]\nformat = \"png16\"\n{extra}")).is_ok(), "{extra}");
        }
        // The override path applies the same rule.
        let mut p = parse("[aa]\nfxaa = true").unwrap();
        assert!(set_frame_format(&mut p, crate::frame_format::FrameFormat::Exr, "x").unwrap_err().contains("fxaa"));
        let mut p = parse("").unwrap();
        assert!(set_frame_format(&mut p, crate::frame_format::FrameFormat::Exr, "x").is_ok());
    }

    #[test]
    fn video_static_validation() {
        assert!(parse("[output.video]\ncodec = \"h265\"\ncrf = 20\npreset = \"slow\"\npix_fmt = \"yuv420p10le\"").is_ok());
        assert!(err("[output.video]\ncodec = \"av1\"").contains("valid codecs"));
        assert!(err("[output.video]\ncrf = 52").contains("0..=51"));
        assert!(err("[output.video]\ncodec = \"vp9\"\ncrf = 64").contains("0..=63"));
        assert!(err("[output.video]\ncodec = \"prores\"\ncrf = 10").contains("profile"));
        assert!(err("[output.video]\ncodec = \"vp9\"\npreset = \"fast\"").contains("h264"));
        assert!(err("[output.video]\npreset = \"warp\"").contains("valid presets"));
        assert!(err("[output.video]\npix_fmt = \"yuva420p\"").contains("not valid for codec \"h264\""));
        assert!(err("[output.video]\ncontainer = \"webm\"").contains("cannot hold"));
        assert!(err("[output.video]\nprofile = \"hq\"").contains("\"prores\" only"));
        assert!(err("[output.video]\ncodec = \"prores\"\nprofile = \"4444\"\npix_fmt = \"yuv422p10le\"").contains("4:4:4"));
        assert!(err("[output.video]\naudio_bitrate = 128").contains("without audio"));
    }

    #[test]
    fn stable_instance_order_key() {
        assert!(!parse("").unwrap().output.stable_instance_order);
        assert!(!parse("[output]\nstable_instance_order = false").unwrap().output.stable_instance_order);
        assert!(parse("[output]\nstable_instance_order = true").unwrap().output.stable_instance_order);
        assert!(err("[output]\nstable_instance_order = 1").contains("stable_instance_order"));
        assert!(err("[output]\nstable_instance_ordr = true").contains("stable_instance_ordr"));
    }

    #[test]
    fn transparent_rules() {
        assert!(parse("[output]\ntransparent_background = true").is_ok());
        // Contradictory explicit encode: h264 cannot hold alpha.
        let e = err("[output]\ntransparent_background = true\n[output.video]\ncodec = \"h264\"");
        assert!(e.contains("prores") && e.contains("yuva420p"), "{e}");
        assert!(parse("[output]\ntransparent_background = true\n[output.video]\ncodec = \"prores\"").is_ok());
        assert!(err("[output]\ntransparent_background = true\n[post]\nbloom = true").contains("[post] bloom"));
        assert!(err("[output]\ntransparent_background = true\n[dof]\nfocal_distance = 5.0").contains("[dof]"));
        assert!(err("[output]\ntransparent_background = true\n[aa]\nfxaa = true").contains("fxaa"));
    }

    #[test]
    fn plan_encode_legacy_is_the_old_command() {
        let p = plan_encode(&VideoSettings::default(), false, "mp4").unwrap();
        assert_eq!(p.encoder, "libx264");
        assert_eq!(p.video_args, vec!["-pix_fmt", "yuv420p"]);
        assert_eq!(p.mux_args, vec!["-movflags", "+faststart"]);
        // Legacy accepts any extension (the old command did).
        assert!(plan_encode(&VideoSettings::default(), false, "avi").is_ok());
    }

    #[test]
    fn plan_encode_alpha_and_containers() {
        let v = |codec: &str| VideoSettings { codec: Some(codec.into()), ..Default::default() };
        let e = plan_encode(&VideoSettings::default(), true, "mp4").unwrap_err();
        assert!(e.contains("cannot carry alpha"), "{e}");
        let p = plan_encode(&v("prores"), true, "mov").unwrap();
        assert_eq!(p.pix_fmt, "yuva444p10le");
        assert!(p.alpha);
        assert!(p.video_args.windows(2).any(|w| w == ["-profile:v", "4"]));
        let p = plan_encode(&v("vp9"), true, "webm").unwrap();
        assert_eq!((p.pix_fmt.as_str(), p.audio_codec), ("yuva420p", "libopus"));
        assert!(p.video_args.windows(2).any(|w| w == ["-crf", "31"]));
        assert!(plan_encode(&v("vp9"), false, "mp4").unwrap_err().contains(".webm"));
        let c = VideoSettings { container: Some("mkv".into()), ..v("h264") };
        assert!(plan_encode(&c, false, "mp4").unwrap_err().contains("contradicts"));
        let p = plan_encode(&v("prores"), false, "mov").unwrap();
        assert_eq!(p.pix_fmt, "yuv422p10le");
        assert!(p.video_args.windows(2).any(|w| w == ["-profile:v", "3"]));
    }

    #[test]
    fn overrides_win_field_by_field() {
        let base = VideoSettings { codec: Some("h265".into()), crf: Some(20), ..Default::default() };
        let o = VideoSettings { crf: Some(30), ..Default::default() };
        let m = base.overridden_by(&o);
        assert_eq!((m.codec.as_deref(), m.crf), (Some("h265"), Some(30)));
        // A different codec drops the scene's codec-specific fields.
        let base = VideoSettings {
            codec: Some("prores".into()),
            pix_fmt: Some("yuva444p10le".into()),
            audio_bitrate: Some(128),
            ..Default::default()
        };
        let m = base.overridden_by(&VideoSettings { codec: Some("h264".into()), ..Default::default() });
        assert_eq!((m.codec.as_deref(), m.pix_fmt.as_deref(), m.audio_bitrate), (Some("h264"), None, Some(128)));
    }

    #[test]
    fn audio_path_resolves_and_hashes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let s = parse_scene_text(
            &format!("{BASE}[output.video]\naudio = \"assets/audio/chime.wav\"\n"),
            "inline scene",
        );
        // Inline scenes resolve relative to the CWD (the crate root
        // under `cargo test`).
        let s = s.unwrap();
        let a = s.output.video.unwrap().audio.unwrap();
        assert!(a.path.ends_with("assets/audio/chime.wav"));
        assert_eq!(a.sha256, crate::manifest::hash_file(&root.join("assets/audio/chime.wav")).unwrap());
        assert!(err("[output.video]\naudio = \"assets/audio/missing.wav\"").contains("cannot read"));
        assert!(err("[output.video]\naudio = \"song.xyz\"").contains("unsupported extension"));
    }
}
