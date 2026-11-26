//! WP-C1 / WP-C2: `[[probe]]`, Bevy 0.20.1 light probes.
//!
//! A probe is a Bevy `LightProbe` box (`bevy_light-0.20.1/src/probe.rs`:
//! a unit cube scaled, rotated and translated by the entity transform)
//! carrying one kind of indirect light:
//!
//! * `kind = "reflection"`: a cubemap filtered by Bevy's
//!   `GeneratedEnvironmentMapLight` (`vendor/bevy_pbr/src/light_probe/
//!   generate.rs`) into the diffuse and specular maps of an
//!   `EnvironmentMapLight`. Bevy applies it parallax-corrected
//!   (`ParallaxCorrection`) to fragments inside the box.
//! * `kind = "irradiance"`: Bevy's `IrradianceVolume`, a 3D texture of
//!   ambient cubes (`vendor/bevy_pbr/src/light_probe/irradiance_volume.rs`).
//!
//! The content comes from a file (`source = "file"`, the default) or is
//! rendered by the engine before the frames (`source = "bake"`, see
//! `crate::bake`). Everything here is resolved at parse time; a file is
//! decoded here, a bake is filled in later by `crate::bake::ensure_bakes`.

use super::*;
use std::sync::Arc;

pub(super) const VALID_PROBE_KINDS: &str = "reflection, irradiance";
pub(super) const VALID_PROBE_SOURCES: &str = "file, bake";
pub(super) const VALID_PROBE_PARALLAX: &str = "box, none";

/// Bevy's `MAX_VIEW_LIGHT_PROBES` (`light_probe/mod.rs:52`): the most
/// reflection probes and the most irradiance volumes one view uses.
/// Bevy keeps the nearest ones to the camera and drops the rest
/// silently, so the engine refuses more.
pub const MAX_PROBES_PER_KIND: usize = 8;

/// Largest irradiance volume resolution per axis read from a file.
pub const MAX_VOLUME_AXIS: u32 = 32;
/// Largest number of voxels a baked irradiance volume may have: each
/// voxel is six captures (see `crate::bake`). WP-H4: raised from 512
/// (16^3); the captures of a large volume are rendered in several runs
/// of at most `crate::bake::BAKE_CHUNK_VIEWS` views.
pub const MAX_BAKE_VOXELS: u32 = 4096;
/// WP-H4 scene budget: capture views per bake pass (every baked probe:
/// six per voxel, six per reflection probe), summed over the scene.
/// 24576 = one 4096-voxel volume; about 10 minutes per pass at
/// bake_size 16 on lavapipe.
pub const MAX_BAKE_VIEWS: u64 = 24576;
/// WP-H4 scene budget: captured texels per bake pass (views x
/// bake_size^2), which the bake holds in memory as half floats until it
/// reduces them. 50331648 = the largest pre-WP-H4 bake (512 voxels x 6
/// views at bake_size 128, about 300 MB).
pub const MAX_BAKE_TEXELS: u64 = 512 * 6 * 128 * 128;

/// One `[[probe]]` table. Unknown keys are a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct LightProbeDto {
    /// Probe name, for param tracks (`probe.<name>.intensity`) and the
    /// manifest. Default `probe<i>` (its index among the probes).
    #[serde(default)]
    pub(super) name: Option<String>,
    /// `"reflection"` (Bevy `EnvironmentMapLight` on a `LightProbe`) or
    /// `"irradiance"` (Bevy `IrradianceVolume`). Required.
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PROBE_KINDS))))]
    pub(super) kind: String,
    /// `"file"` (default): the content is `path`. `"bake"`: the engine
    /// renders it from the scene before the frames.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PROBE_SOURCES))))]
    pub(super) source: Option<String>,
    /// Box centre, world [x, y, z]. Required.
    pub(super) position: [FlexF32; 3],
    /// Box full extents, world [x, y, z], each > 0. Required.
    pub(super) size: [FlexF32; 3],
    /// Box rotation, Euler XYZ degrees. Default [0, 0, 0].
    #[serde(default)]
    pub(super) rotation: Option<[FlexF32; 3]>,
    /// Bevy `LightProbe::falloff` per axis, each in [0, 1]: the
    /// fraction of the box (from its faces inwards) over which the
    /// probe's weight fades to 0. Default [0, 0, 0] (Bevy's: a hard
    /// edge).
    #[serde(default)]
    pub(super) falloff: Option<[FlexF32; 3]>,
    /// Bevy's `intensity`, finite and >= 0. source = "file": cd/m^2 per
    /// unit of texel value, default 1000. source = "bake": a factor on
    /// the captured light, default 1 (the light as the scene renders
    /// it).
    #[serde(default)]
    pub(super) intensity: Option<FlexF32>,
    /// source = "file": the image, relative to the scene file. A
    /// reflection probe takes the `[skybox]` layouts; an irradiance
    /// volume takes the slice layout described in docs/mechanisms.md.
    #[serde(default)]
    pub(super) path: Option<String>,
    /// Reflection file only: `"equirect"` (default) or `"stack"`, as
    /// `[skybox] layout`.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SKYBOX_LAYOUTS))))]
    pub(super) layout: Option<String>,
    /// File only: `"srgb"` or `"linear"`. Default linear for .hdr /
    /// .exr, srgb otherwise.
    #[serde(default)]
    pub(super) color_space: Option<String>,
    /// Reflection equirect file only: the cubemap face edge, a power
    /// of two in 16..=2048, as `[skybox] face_size`.
    #[serde(default)]
    pub(super) face_size: Option<u32>,
    /// Reflection only: `"box"` (default, Bevy
    /// `ParallaxCorrection::Auto` or `Custom` with `parallax_size`) or
    /// `"none"` (`ParallaxCorrection::None`: the reflected scene is
    /// treated as infinitely far away).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PROBE_PARALLAX))))]
    pub(super) parallax: Option<String>,
    /// Reflection only, with parallax = "box": the full extents in
    /// world units of the box the reflections are projected onto
    /// (Bevy `ParallaxCorrection::Custom`). Default = `size`.
    #[serde(default)]
    pub(super) parallax_size: Option<[FlexF32; 3]>,
    /// Irradiance only (required there): voxels per axis [x, y, z],
    /// each >= 1.
    #[serde(default)]
    pub(super) resolution: Option<[u32; 3]>,
    /// source = "bake": cubemap face edge of each capture, a power of
    /// two. Reflection: 16..=512, default 128. Irradiance: 8..=128,
    /// default 16.
    #[serde(default)]
    pub(super) bake_size: Option<u32>,
    /// source = "bake": the scene frame that is captured, default 0.
    /// The same for every baked probe of the scene.
    #[serde(default)]
    pub(super) bake_frame: Option<u32>,
    /// source = "bake": 1 (default) captures the scene without baked
    /// probes; n > 1 captures it again lit by the result of bounce
    /// n - 1. 1..=4, the same for every baked probe of the scene.
    #[serde(default)]
    pub(super) bounces: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeKind {
    Reflection,
    Irradiance,
}

impl ProbeKind {
    pub fn name(self) -> &'static str {
        match self {
            ProbeKind::Reflection => "reflection",
            ProbeKind::Irradiance => "irradiance",
        }
    }
}

/// What a probe holds, in Bevy's texture layout.
#[derive(Clone, Debug)]
pub enum ProbeContent {
    /// Six Rgba16Float faces (+X, -X, +Y, -Y, +Z, -Z layer order, world
    /// -Z in the +Z layer), filtered by `GeneratedEnvironmentMapLight`.
    Cubemap(Arc<SkyCubemap>),
    /// The `IrradianceVolume` 3D texture, Rgba16Float, extent
    /// (Rx, 2 Ry, 3 Rz), texels x-fastest, then y, then z.
    Volume { resolution: [u32; 3], data: Arc<Vec<u8>> },
}

impl ProbeContent {
    /// The raw texel bytes (hashed into the manifest for a bake).
    pub fn bytes(&self) -> &[u8] {
        match self {
            ProbeContent::Cubemap(c) => &c.data,
            ProbeContent::Volume { data, .. } => data,
        }
    }
}

/// `source = "bake"` parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeBake {
    pub size: u32,
    pub frame: u32,
    pub bounces: u32,
}

/// One resolved `[[probe]]`.
#[derive(Clone, Debug)]
pub struct SceneProbe {
    pub name: String,
    pub kind: ProbeKind,
    pub position: [f32; 3],
    pub size: [f32; 3],
    pub rotation_deg: [f32; 3],
    pub falloff: [f32; 3],
    /// The authored intensity (see the DTO for its unit per source).
    pub intensity: f32,
    /// Reflection probes: `Some(half extents in probe space)` =
    /// parallax correction against that box; `None` = no correction.
    pub parallax: Option<[f32; 3]>,
    /// Irradiance volumes: voxels per axis (unused for reflection).
    pub resolution: [u32; 3],
    /// source = "file": the resolved image path.
    pub file: Option<PathBuf>,
    /// source = "bake".
    pub bake: Option<ProbeBake>,
    /// The texels. Files: decoded at parse time. Bakes: `None` until
    /// `crate::bake::ensure_bakes` fills them in.
    pub content: Option<ProbeContent>,
    /// Factor applied to `intensity` to get Bevy's intensity: 1 for a
    /// file, 1 / capture exposure for a bake (the captures are stored
    /// as the exposed linear frame values).
    pub content_scale: f32,
}

impl SceneProbe {
    /// Bevy's intensity for an authored intensity `v`.
    pub fn bevy_intensity(&self, v: f32) -> f32 {
        v * self.content_scale
    }

    /// The probe entity's transform (unit cube -> the authored box).
    pub fn transform(&self) -> Transform {
        Transform::from_translation(Vec3::from_array(self.position))
            .with_rotation(euler_deg_quat(self.rotation_deg))
            .with_scale(Vec3::from_array(self.size))
    }

    pub fn parallax_component(&self) -> bevy::light::ParallaxCorrection {
        match self.parallax {
            None => bevy::light::ParallaxCorrection::None,
            Some(h) if h == [0.5; 3] => bevy::light::ParallaxCorrection::Auto,
            Some(h) => bevy::light::ParallaxCorrection::Custom(Vec3::from_array(h)),
        }
    }
}

/// `[[probe]] intensity`: finite and >= 0.
pub(super) fn probe_intensity_check(source: &str, name: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && v >= 0.0 {
        return Ok(v);
    }
    Err(format!("{source}: [[probe]] {name:?} intensity must be finite and >= 0, got {v}"))
}

fn vec3(v: [FlexF32; 3]) -> [f32; 3] {
    [v[0].0, v[1].0, v[2].0]
}

/// The `IrradianceVolume` texture for resolution (rx, ry, rz) from a
/// function giving the ambient-cube colour of voxel (x, y, z) for
/// direction `d` (0..6 = +X, -X, +Y, -Y, +Z, -Z). Bevy's sampler
/// (`irradiance_volume.wesl`) reads, for a world normal N, the texel
/// row block t in [0, Ry) when N's component is >= 0 and [Ry, 2 Ry)
/// when it is negative, and the slice block p = z + Rz * axis
/// (axis 0 = X, 1 = Y, 2 = Z). So voxel (x, y, z), direction d sits at
/// (s, t, p) = (x, y + Ry * neg(d), z + Rz * axis(d)).
pub fn volume_texels(res: [u32; 3], mut f: impl FnMut(u32, u32, u32, usize) -> [f32; 3]) -> Vec<u8> {
    let [rx, ry, rz] = res;
    let (w, h, d) = (rx, 2 * ry, 3 * rz);
    let mut out = vec![0u8; (w * h * d * 8) as usize];
    for z in 0..rz {
        for y in 0..ry {
            for x in 0..rx {
                for dir in 0..6usize {
                    let axis = (dir / 2) as u32;
                    let neg = (dir % 2) as u32;
                    let (s, t, p) = (x, y + ry * neg, z + rz * axis);
                    let c = f(x, y, z, dir);
                    let off = (((p * h + t) * w + s) * 8) as usize;
                    for (k, v) in c.iter().enumerate() {
                        out[off + 2 * k..off + 2 * k + 2]
                            .copy_from_slice(&half::f16::from_f32(v.max(0.0)).to_le_bytes());
                    }
                    out[off + 6..off + 8].copy_from_slice(&half::f16::from_f32(1.0).to_le_bytes());
                }
            }
        }
    }
    out
}

/// Decode an irradiance volume image. Layout: the 3D texture's 3 Rz
/// slices (each Rx wide, 2 Ry tall) stacked vertically, slice p = 0 on
/// top; inside a slice, image row r is texture row t = r. So the image
/// is Rx x (6 Ry Rz) and texel (s, t, p) is image pixel (s, p * 2 Ry + t).
fn load_volume_image(resolved: &Path, path: &str, res: [u32; 3], linear: bool, ctx: &str) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(resolved).map_err(|e| {
        format!("{ctx} path {path:?}: cannot read image {}: {e} (probe paths resolve relative to the directory of the scene file)", resolved.display())
    })?;
    let img = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("{ctx} path {path:?}: {e}"))?
        .decode()
        .map_err(|e| format!("{ctx} path {path:?}: cannot decode image: {e}"))?
        .into_rgba32f();
    let [rx, ry, rz] = res;
    let (w, h) = (rx, 6 * ry * rz);
    if img.width() != w || img.height() != h {
        return Err(format!(
            "{ctx} an irradiance volume of resolution [{rx}, {ry}, {rz}] needs an image of {w} x {h} (width Rx, height 6 x Ry x Rz: the 3 Rz slices of the Rx x 2Ry x 3Rz texture stacked vertically), got {}x{}",
            img.width(),
            img.height()
        ));
    }
    let lin = |v: f32| if linear { v } else { crate::texture::srgb_to_linear(v.clamp(0.0, 1.0)) };
    let mut out = Vec::with_capacity((w * h * 8) as usize);
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel(x, y).0;
            for v in [lin(p[0]), lin(p[1]), lin(p[2])] {
                out.extend_from_slice(&half::f16::from_f32(v.max(0.0)).to_le_bytes());
            }
            out.extend_from_slice(&half::f16::from_f32(1.0).to_le_bytes());
        }
    }
    Ok(out)
}

/// Inputs from the rest of the scene that the probe rules read.
pub(super) struct ProbeContext<'a> {
    pub source: &'a str,
    pub style: &'a str,
    pub base_dir: Option<&'a Path>,
    pub duration: u32,
    /// `[reflections.probe]` present (it counts toward Bevy's limit).
    pub legacy_reflection_probe: bool,
    /// Tables a bake cannot capture as a pure function of one frame.
    pub history_tables: Vec<&'static str>,
}

/// Resolve every `[[probe]]`.
pub(super) fn resolve_probes(dtos: &[LightProbeDto], cx: &ProbeContext<'_>) -> Result<Vec<SceneProbe>, String> {
    let source = cx.source;
    if dtos.is_empty() {
        return Ok(Vec::new());
    }
    if cx.style != "pbr" {
        return Err(format!(
            "{source}: [[probe]] only applies to style \"pbr\"; this scene uses style {:?} — Bevy's light probes feed the PBR shader's environment-map and irradiance-volume paths, which the {} shader never samples, so a probe would be silently ignored. Remove the [[probe]] tables or switch the scene to pbr",
            cx.style, cx.style
        ));
    }
    let mut out: Vec<SceneProbe> = Vec::new();
    for (i, d) in dtos.iter().enumerate() {
        let name = d.name.clone().unwrap_or_else(|| format!("probe{i}"));
        let ctx = format!("{source}: [[probe]] {name:?}");
        if name.is_empty() || name.contains('.') {
            return Err(format!("{ctx}: name must be non-empty and contain no '.' (it is part of the param address probe.<name>.intensity)"));
        }
        if out.iter().any(|p| p.name == name) {
            return Err(format!("{ctx}: two probes have this name; probe names must be unique"));
        }
        let kind = match d.kind.as_str() {
            "reflection" => ProbeKind::Reflection,
            "irradiance" => ProbeKind::Irradiance,
            other => return Err(format!("{ctx}: unknown kind {other:?}; valid kinds: {VALID_PROBE_KINDS}")),
        };
        let bake = match d.source.as_deref() {
            None | Some("file") => false,
            Some("bake") => true,
            Some(other) => return Err(format!("{ctx}: unknown source {other:?}; valid sources: {VALID_PROBE_SOURCES}")),
        };
        let position = vec3(d.position);
        if !position.iter().all(|v| v.is_finite()) {
            return Err(format!("{ctx}: position must be finite, got {position:?}"));
        }
        let size = vec3(d.size);
        if !size.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err(format!("{ctx}: size must be finite and > 0 on every axis (the box full extents in world units), got {size:?}"));
        }
        let rotation_deg = d.rotation.map(vec3).unwrap_or([0.0; 3]);
        if !rotation_deg.iter().all(|v| v.is_finite()) {
            return Err(format!("{ctx}: rotation must be finite Euler degrees [x, y, z], got {rotation_deg:?}"));
        }
        let falloff = d.falloff.map(vec3).unwrap_or([0.0; 3]);
        if !falloff.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) {
            return Err(format!("{ctx}: falloff must be in [0, 1] on every axis (Bevy LightProbe::falloff: the fraction of the box over which the probe fades out at its faces), got {falloff:?}"));
        }
        let intensity = match d.intensity {
            None => if bake { 1.0 } else { 1000.0 },
            Some(v) => probe_intensity_check(source, &name, v.0)?,
        };
        // Kind-specific keys.
        let mut parallax = None;
        let mut resolution = [1u32; 3];
        match kind {
            ProbeKind::Reflection => {
                if d.resolution.is_some() {
                    return Err(format!("{ctx}: resolution only applies to kind = \"irradiance\" (a reflection probe is one cubemap); remove it"));
                }
                let on = match d.parallax.as_deref() {
                    None | Some("box") => true,
                    Some("none") => false,
                    Some(other) => return Err(format!("{ctx}: unknown parallax {other:?}; valid: {VALID_PROBE_PARALLAX}")),
                };
                if !on && d.parallax_size.is_some() {
                    return Err(format!("{ctx}: parallax_size needs parallax = \"box\" (with \"none\" the reflections are not projected onto any box); remove one"));
                }
                if on {
                    let ps = d.parallax_size.map(vec3).unwrap_or(size);
                    if !ps.iter().all(|v| v.is_finite() && *v > 0.0) {
                        return Err(format!("{ctx}: parallax_size must be finite and > 0 on every axis (world full extents), got {ps:?}"));
                    }
                    parallax = Some([ps[0] / size[0] * 0.5, ps[1] / size[1] * 0.5, ps[2] / size[2] * 0.5]);
                }
            }
            ProbeKind::Irradiance => {
                if d.parallax.is_some() || d.parallax_size.is_some() {
                    return Err(format!("{ctx}: parallax / parallax_size only apply to kind = \"reflection\" (an irradiance volume holds diffuse light per voxel, it is not projected); remove them"));
                }
                if d.layout.is_some() || d.face_size.is_some() {
                    return Err(format!("{ctx}: layout / face_size only apply to a reflection probe image (an irradiance volume image uses the slice layout); remove them"));
                }
                let Some(r) = d.resolution else {
                    return Err(format!("{ctx}: kind = \"irradiance\" needs resolution = [x, y, z] (voxels per axis)"));
                };
                let max = if bake { u32::MAX } else { MAX_VOLUME_AXIS };
                if r.iter().any(|v| *v == 0 || *v > max) {
                    return Err(format!("{ctx}: resolution must be 1..={MAX_VOLUME_AXIS} voxels on every axis, got {r:?}"));
                }
                if bake && r[0] as u64 * r[1] as u64 * r[2] as u64 > MAX_BAKE_VOXELS as u64 {
                    return Err(format!(
                        "{ctx}: a baked irradiance volume has at most {MAX_BAKE_VOXELS} voxels (each voxel is six captures rendered before the frames), got {r:?} = {} — lower the resolution",
                        r[0] as u64 * r[1] as u64 * r[2] as u64
                    ));
                }
                resolution = r;
            }
        }
        // Source-specific keys.
        let mut probe = SceneProbe {
            name: name.clone(),
            kind,
            position,
            size,
            rotation_deg,
            falloff,
            intensity,
            parallax,
            resolution,
            file: None,
            bake: None,
            content: None,
            content_scale: 1.0,
        };
        if bake {
            if d.path.is_some() || d.layout.is_some() || d.color_space.is_some() || d.face_size.is_some() {
                return Err(format!("{ctx}: path / layout / color_space / face_size only apply to source = \"file\"; a baked probe renders its own content — remove them"));
            }
            if let Some(t) = cx.history_tables.first() {
                return Err(format!(
                    "{ctx}: source = \"bake\" cannot be used with {t}: a bake captures one frame as a pure function of the scene, and {t} makes a frame depend on the frames before it"
                ));
            }
            let (lo, hi, def) = match kind {
                ProbeKind::Reflection => (16, 512, 128),
                ProbeKind::Irradiance => (8, 128, 16),
            };
            let size_px = d.bake_size.unwrap_or(def);
            if !(lo..=hi).contains(&size_px) || !size_px.is_power_of_two() {
                return Err(format!("{ctx}: bake_size must be a power of two in {lo}..={hi} for kind = \"{}\", got {size_px}", kind.name()));
            }
            let frame = d.bake_frame.unwrap_or(0);
            if frame >= cx.duration {
                return Err(format!("{ctx}: bake_frame {frame} is outside duration_frames {} (frames 0..{})", cx.duration, cx.duration - 1));
            }
            let bounces = d.bounces.unwrap_or(1);
            if !(1..=4).contains(&bounces) {
                return Err(format!("{ctx}: bounces must be 1..=4, got {bounces}"));
            }
            probe.bake = Some(ProbeBake { size: size_px, frame, bounces });
        } else {
            if d.bake_size.is_some() || d.bake_frame.is_some() || d.bounces.is_some() {
                return Err(format!("{ctx}: bake_size / bake_frame / bounces need source = \"bake\"; remove them or set source = \"bake\""));
            }
            let Some(path) = &d.path else {
                return Err(format!("{ctx}: source = \"file\" (the default) needs path = \"<image>\"; or set source = \"bake\" to render the content from the scene"));
            };
            let lower = path.to_ascii_lowercase();
            let float_file = lower.ends_with(".hdr") || lower.ends_with(".exr");
            let linear = match d.color_space.as_deref() {
                None => float_file,
                Some("linear") => true,
                Some("srgb") => false,
                Some(other) => return Err(format!("{ctx}: unknown color_space {other:?}; valid: srgb, linear")),
            };
            let resolved = match cx.base_dir {
                Some(b) => b.join(path),
                None => PathBuf::from(path),
            };
            probe.content = Some(match kind {
                ProbeKind::Reflection => {
                    let stack = match d.layout.as_deref() {
                        None | Some("equirect") => false,
                        Some("stack") => true,
                        Some(other) => return Err(format!("{ctx}: unknown layout {other:?}; valid layouts: {VALID_SKYBOX_LAYOUTS}")),
                    };
                    let cube = build_sky_cubemap(&resolved, path, stack, linear, d.face_size, &ctx)?;
                    if !cube.face_size.is_power_of_two() {
                        return Err(format!(
                            "{ctx}: a reflection probe needs a power-of-two face edge (Bevy's GeneratedEnvironmentMapLight filters a power-of-two cubemap), but the stacked image's faces are {}x{} — resize the image",
                            cube.face_size, cube.face_size
                        ));
                    }
                    ProbeContent::Cubemap(Arc::new(cube))
                }
                ProbeKind::Irradiance => ProbeContent::Volume {
                    resolution,
                    data: Arc::new(load_volume_image(&resolved, path, resolution, linear, &ctx)?),
                },
            });
            probe.file = Some(resolved);
        }
        out.push(probe);
    }
    // Bevy's per-view limit (nearest 8 of each kind, the rest dropped).
    let reflections = out.iter().filter(|p| p.kind == ProbeKind::Reflection).count()
        + usize::from(cx.legacy_reflection_probe);
    if reflections > MAX_PROBES_PER_KIND {
        return Err(format!(
            "{source}: {reflections} reflection probes ([[probe]] kind = \"reflection\"{}); Bevy uses at most {MAX_PROBES_PER_KIND} per view (MAX_VIEW_LIGHT_PROBES, the nearest to the camera) and silently drops the rest — remove some",
            if cx.legacy_reflection_probe { " plus [reflections.probe]" } else { "" }
        ));
    }
    let volumes = out.iter().filter(|p| p.kind == ProbeKind::Irradiance).count();
    if volumes > MAX_PROBES_PER_KIND {
        return Err(format!(
            "{source}: {volumes} irradiance volumes; Bevy uses at most {MAX_PROBES_PER_KIND} per view (MAX_VIEW_LIGHT_PROBES, the nearest to the camera) and silently drops the rest — remove some"
        ));
    }
    // WP-H4: the scene's bake budget (time and memory per pass).
    let (mut views, mut texels) = (0u64, 0u64);
    for p in &out {
        if let Some(b) = p.bake {
            let v = match p.kind {
                ProbeKind::Reflection => 6,
                ProbeKind::Irradiance => 6 * p.resolution.iter().map(|r| *r as u64).product::<u64>(),
            };
            views += v;
            texels += v * b.size as u64 * b.size as u64;
        }
    }
    if views > MAX_BAKE_VIEWS {
        return Err(format!(
            "{source}: the baked probes need {views} capture views per bake pass (six per voxel and per reflection probe), over the scene budget of {MAX_BAKE_VIEWS} (one 4096-voxel volume, about 10 minutes per pass on a software renderer) — lower the volume resolutions or bake fewer probes"
        ));
    }
    if texels > MAX_BAKE_TEXELS {
        return Err(format!(
            "{source}: the baked probes capture {texels} texels per bake pass (views x bake_size^2), over the scene budget of {MAX_BAKE_TEXELS} (held in memory until reduced, about 300 MB) — lower bake_size or the volume resolutions"
        ));
    }
    // One bake per scene: all baked probes share the frame and bounces.
    let mut baked = out.iter().filter_map(|p| p.bake.map(|b| (p, b)));
    if let Some((first, b0)) = baked.next() {
        for (p, b) in baked {
            if b.frame != b0.frame || b.bounces != b0.bounces {
                return Err(format!(
                    "{source}: [[probe]] {:?} has bake_frame {} / bounces {}, but [[probe]] {:?} has bake_frame {} / bounces {}: the baked probes of a scene are captured together (each bounce sees the others), so they must share bake_frame and bounces",
                    p.name, b.frame, b.bounces, first.name, b0.frame, b0.bounces
                ));
            }
        }
    }
    Ok(out)
}

/// Warnings (not errors) about `[[probe]]` that scene authors should
/// see. Bevy switches its irradiance-volume shader path on for the whole
/// view as soon as any volume is visible, and that path marks every
/// fragment as having found its diffuse indirect light
/// (`pbr_functions.wesl`, `found_diffuse_indirect`): fragments outside
/// every volume then get no diffuse light from the view environment
/// map or from reflection probes. Measured with
/// `probe-volume-partial.toml`: a matte sphere outside the volume keeps
/// 19 % of its luminance.
pub fn probe_warnings(scene: &ParsedScene) -> Vec<String> {
    let mut out = Vec::new();
    if !scene.probes.iter().any(|p| p.kind == ProbeKind::Irradiance) {
        return out;
    }
    let mut sources: Vec<&str> = Vec::new();
    if scene.skybox.as_ref().is_some_and(|s| s.environment_intensity.is_some()) {
        sources.push("[skybox] environment_light");
    }
    if scene.atmosphere.as_ref().is_some_and(|a| a.environment.is_some()) {
        sources.push("[atmosphere] environment_light");
    }
    if scene.gi.is_some() {
        sources.push("[gi]");
    }
    if scene.reflections.probe.is_some() {
        sources.push("[reflections.probe]");
    }
    if scene.probes.iter().any(|p| p.kind == ProbeKind::Reflection) {
        sources.push("[[probe]] kind = \"reflection\"");
    }
    if !sources.is_empty() {
        out.push(format!(
            "irradiance volume in a scene with {}: while any irradiance volume is in view, Bevy gives NO diffuse light from environment maps or reflection probes to any fragment of that view, also far outside the volume (only their specular remains; [environment] ambient is unaffected). Cover everything the camera sees with volumes, or drop the volume",
            sources.join(", ")
        ));
    }
    out
}

/// Spawn the probes (`setup_scene_file`). Every probe has content by
/// now: files from parse time, bakes from `crate::bake::ensure_bakes`.
pub fn probes_spawn(commands: &mut Commands, images: &mut Assets<Image>, probes: &[SceneProbe]) {
    use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    for p in probes {
        let content = p
            .content
            .as_ref()
            .unwrap_or_else(|| panic!("probe {:?} has no content (a baked probe must be baked before the render starts)", p.name));
        let intensity = p.bevy_intensity(p.intensity);
        let marker = ProbeMarker { name: p.name.clone(), scale: p.content_scale };
        let light_probe = bevy::light::LightProbe { falloff: Vec3::from_array(p.falloff) };
        match content {
            ProbeContent::Cubemap(cube) => {
                let image = images.add(cube.image());
                commands.spawn((
                    light_probe,
                    bevy::light::GeneratedEnvironmentMapLight {
                        environment_map: image,
                        intensity,
                        ..Default::default()
                    },
                    p.parallax_component(),
                    p.transform(),
                    marker,
                ));
            }
            ProbeContent::Volume { resolution, data } => {
                let [rx, ry, rz] = *resolution;
                let mut image = Image::new(
                    Extent3d { width: rx, height: 2 * ry, depth_or_array_layers: 3 * rz },
                    TextureDimension::D3,
                    data.as_ref().clone(),
                    TextureFormat::Rgba16Float,
                    bevy::asset::RenderAssetUsages::RENDER_WORLD,
                );
                // Bevy binds the first volume's sampler for all of them;
                // trilinear between voxels, clamped at the box faces.
                image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                    address_mode_u: ImageAddressMode::ClampToEdge,
                    address_mode_v: ImageAddressMode::ClampToEdge,
                    address_mode_w: ImageAddressMode::ClampToEdge,
                    mag_filter: ImageFilterMode::Linear,
                    min_filter: ImageFilterMode::Linear,
                    mipmap_filter: ImageFilterMode::Linear,
                    ..Default::default()
                });
                commands.spawn((
                    light_probe,
                    bevy::light::IrradianceVolume {
                        voxels: images.add(image),
                        intensity,
                        ..Default::default()
                    },
                    p.transform(),
                    marker,
                ));
            }
        }
    }
}

/// Marks a `[[probe]]` entity for its param tracks.
#[derive(Component, Clone, Debug)]
pub struct ProbeMarker {
    pub name: String,
    /// `SceneProbe::content_scale`.
    pub scale: f32,
}
