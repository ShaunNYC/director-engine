//! WP-B3 (lights and sky): the scene-level tables that expose Bevy
//! 0.20.1 features the engine did not use before.
//!
//! * `[shadows]`: the camera's `ShadowFilteringMethod` (`filter`) and
//!   Bevy's screen-space `ContactShadows` (`contact` + its three knobs).
//!   The per-light halves (`contact_shadows`, `soft_shadows`,
//!   `soft_shadow_size`) live on `[[light]]` (see `light.rs`).
//! * `[skybox]`: Bevy's `Skybox` from a user-supplied image file
//!   (equirectangular or six stacked faces), optionally also lighting
//!   the scene through Bevy's `GeneratedEnvironmentMapLight` (the GPU
//!   filter that turns one cubemap into the diffuse and specular maps).
//! * `[atmosphere]`: Bevy's physically based `Atmosphere` (Hillaire
//!   2020 scattering) driven by the scene's directional lights, with
//!   Bevy's `ScatteringMedium::earth` medium and `AtmosphereSettings`,
//!   optionally lighting the scene through
//!   `AtmosphereEnvironmentMapLight`.
//!
//! Every table is optional and absent by default: with none of them
//! (and none of the new `[[light]]` keys) nothing new is spawned or
//! inserted. Unknown keys, out-of-range values, knobs without their
//! switch and contradictory combinations are hard errors naming the
//! rule.

use super::*;

// ---------------------------------------------------------------------------
// [shadows]
// ---------------------------------------------------------------------------

pub(super) const VALID_SHADOW_FILTERS: &str = "hardware_2x2, gaussian";

/// The `[shadows]` table. Unknown keys are a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ShadowsDto {
    /// Bevy `ShadowFilteringMethod` on the camera: how every shadow map
    /// is sampled. `"hardware_2x2"` (one hardware 2x2 PCF tap) or
    /// `"gaussian"` (Bevy's default, a wider Gaussian kernel). Absent =
    /// no component (Bevy's default, Gaussian). `"temporal"` is refused:
    /// it is designed to be resolved by TAA, which this engine never
    /// enables, so it would leave a different noise pattern on every
    /// frame.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SHADOW_FILTERS))))]
    pub(super) filter: Option<String>,
    /// `true` = Bevy `ContactShadows` on the camera (a screen-space ray
    /// march toward each light that sets `contact_shadows = true`).
    /// pbr only. Requires at least one such light.
    #[serde(default)]
    pub(super) contact: Option<bool>,
    /// `ContactShadows::linear_steps`, 1..=128 (Bevy default 16).
    #[serde(default)]
    pub(super) contact_steps: Option<u32>,
    /// `ContactShadows::thickness`: assumed depth of a depth-buffer
    /// fragment in metres, finite and > 0 (Bevy default 0.1).
    #[serde(default)]
    pub(super) contact_thickness: Option<FlexF32>,
    /// `ContactShadows::length`: ray length toward the light in metres,
    /// finite and > 0 (Bevy default 0.3).
    #[serde(default)]
    pub(super) contact_length: Option<FlexF32>,
}

/// Bevy `ShadowFilteringMethod` subset the engine exposes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowFilter {
    Hardware2x2,
    Gaussian,
}

/// Resolved `ContactShadows` knobs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactShadowKnobs {
    pub steps: u32,
    pub thickness: f32,
    pub length: f32,
}

/// Resolved `[shadows]` table. `Default` = absent: nothing inserted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShadowSettings {
    pub filter: Option<ShadowFilter>,
    pub contact: Option<ContactShadowKnobs>,
}

impl ShadowSettings {
    /// The camera's `ShadowFilteringMethod`, when the table sets one.
    pub fn filter_component(&self) -> Option<bevy::light::ShadowFilteringMethod> {
        self.filter.map(|f| match f {
            ShadowFilter::Hardware2x2 => bevy::light::ShadowFilteringMethod::Hardware2x2,
            ShadowFilter::Gaussian => bevy::light::ShadowFilteringMethod::Gaussian,
        })
    }

    /// The camera's `ContactShadows`, when `contact = true`.
    pub fn contact_component(&self) -> Option<bevy::pbr::ContactShadows> {
        self.contact.map(|c| bevy::pbr::ContactShadows {
            linear_steps: c.steps,
            thickness: c.thickness,
            length: c.length,
        })
    }
}

/// `[shadows] contact_thickness` / `contact_length`: finite and > 0.
pub(super) fn contact_knob_check(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && v > 0.0 {
        return Ok(v);
    }
    Err(format!(
        "{source}: [shadows] {key} must be finite and > 0 metres, got {v}"
    ))
}

/// Resolve `[shadows]` against the lights (the per-light keys were
/// checked per kind in `convert`).
pub(super) fn resolve_shadows(
    dto: Option<&ShadowsDto>,
    style: &str,
    lights: &[SceneLight],
    source: &str,
) -> Result<ShadowSettings, String> {
    let any_contact_light = lights.iter().any(|l| l.contact_shadows);
    let Some(d) = dto else {
        if any_contact_light {
            return Err(format!(
                "{source}: a [[light]] sets `contact_shadows = true`, but there is no `[shadows] contact = true` (Bevy's contact shadows are a camera pass; the per-light flag alone does nothing) — add the table or remove the key"
            ));
        }
        return Ok(ShadowSettings::default());
    };
    if style == "wire" {
        return Err(format!(
            "{source}: [shadows] does not apply to style \"wire\" (the wire faces are unlit and receive no shadows); remove the table or switch the scene to pbr, toon or flat"
        ));
    }
    let filter = match d.filter.as_deref() {
        None => None,
        Some("hardware_2x2") => Some(ShadowFilter::Hardware2x2),
        Some("gaussian") => Some(ShadowFilter::Gaussian),
        Some("temporal") => {
            return Err(format!(
                "{source}: [shadows] filter = \"temporal\" is refused: Bevy's temporal shadow filter rotates its sample pattern every frame and relies on TAA to average it, and this engine never enables TAA (it needs the previous frame), so every frame would show a different noise pattern; valid filters: {VALID_SHADOW_FILTERS}"
            ));
        }
        Some(other) => {
            return Err(format!(
                "{source}: [shadows] unknown filter {other:?}; valid filters: {VALID_SHADOW_FILTERS}"
            ));
        }
    };
    let contact_on = d.contact.unwrap_or(false);
    let knob_set = d.contact_steps.is_some() || d.contact_thickness.is_some() || d.contact_length.is_some();
    if knob_set && !contact_on {
        return Err(format!(
            "{source}: [shadows] contact_steps / contact_thickness / contact_length need `contact = true` — without the switch they would be silently ignored"
        ));
    }
    let contact = if contact_on {
        if style != "pbr" {
            return Err(format!(
                "{source}: [shadows] contact = true only applies to style \"pbr\" (Bevy's contact-shadow ray march runs inside the PBR lighting loop; the {style} shader never calls it)"
            ));
        }
        if !any_contact_light {
            return Err(format!(
                "{source}: [shadows] contact = true, but no [[light]] sets `contact_shadows = true` (Bevy marches contact shadows only toward lights that opt in), so the pass would change nothing — flag a light or remove the switch"
            ));
        }
        let steps = d.contact_steps.unwrap_or(16);
        if !(1..=128).contains(&steps) {
            return Err(format!(
                "{source}: [shadows] contact_steps must be an integer in 1..=128 (ray-march steps per pixel), got {steps}"
            ));
        }
        let thickness = match d.contact_thickness {
            None => 0.1,
            Some(v) => contact_knob_check(source, "contact_thickness", v.0)?,
        };
        let length = match d.contact_length {
            None => 0.3,
            Some(v) => contact_knob_check(source, "contact_length", v.0)?,
        };
        Some(ContactShadowKnobs { steps, thickness, length })
    } else {
        if any_contact_light {
            return Err(format!(
                "{source}: a [[light]] sets `contact_shadows = true`, but [shadows] has no `contact = true` (Bevy's contact shadows are a camera pass; the per-light flag alone does nothing) — set the switch or remove the key"
            ));
        }
        None
    };
    if filter.is_none() && contact.is_none() {
        return Err(format!(
            "{source}: [shadows] sets nothing (no `filter`, no `contact = true`), so it would change nothing — remove the table"
        ));
    }
    Ok(ShadowSettings { filter, contact })
}

// ---------------------------------------------------------------------------
// [skybox]
// ---------------------------------------------------------------------------

pub(super) const VALID_SKYBOX_LAYOUTS: &str = "equirect, stack";

/// The `[skybox]` table. Unknown keys are a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct SkyboxDto {
    /// Image file, relative to the scene file (PNG, JPEG, Radiance HDR
    /// or OpenEXR). Required.
    pub(super) path: String,
    /// `"equirect"` (default): a 2:1 longitude x latitude panorama, its
    /// centre column looking down world -Z, +X to the right, the top
    /// row straight up. `"stack"`: six square faces stacked vertically
    /// (height = 6 x width) in cubemap layer order +X, -X, +Y, -Y, +Z,
    /// -Z, the layout Bevy's own skybox example images use.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SKYBOX_LAYOUTS))))]
    pub(super) layout: Option<String>,
    /// `"srgb"` or `"linear"`: how the file's values are read. Default:
    /// `"linear"` for .hdr / .exr files, `"srgb"` for everything else.
    #[serde(default)]
    pub(super) color_space: Option<String>,
    /// Equirect only: cubemap face edge in texels, a power of two in
    /// 16..=2048. Default: the largest power of two <= width / 4,
    /// at most 1024.
    #[serde(default)]
    pub(super) face_size: Option<u32>,
    /// Bevy `Skybox::brightness`, cd/m^2 per unit of image value,
    /// finite and >= 0. Default 1000 (about 1.0 on screen at Bevy's
    /// default exposure).
    #[serde(default)]
    pub(super) brightness: Option<FlexF32>,
    /// Euler XYZ degrees: `Skybox::rotation` (and the environment
    /// light's rotation, so the two stay aligned). Default [0, 0, 0].
    #[serde(default)]
    pub(super) rotation: Option<[FlexF32; 3]>,
    /// `true` = the same image also lights the scene: Bevy's
    /// `GeneratedEnvironmentMapLight` filters it on the GPU into the
    /// diffuse and specular environment maps. pbr only. Default false.
    #[serde(default)]
    pub(super) environment_light: Option<bool>,
    /// `GeneratedEnvironmentMapLight::intensity`, cd/m^2, finite and >=
    /// 0. Default = `brightness`. Needs `environment_light = true`.
    #[serde(default)]
    pub(super) environment_intensity: Option<FlexF32>,
}

/// The decoded cubemap: six square Rgba16Float faces in layer order.
#[derive(Clone)]
pub struct SkyCubemap {
    pub face_size: u32,
    /// `face_size * face_size * 6` texels, 8 bytes each (RGBA f16 LE).
    pub data: Vec<u8>,
}

impl std::fmt::Debug for SkyCubemap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SkyCubemap({}x{}x6)", self.face_size, self.face_size)
    }
}

impl SkyCubemap {
    /// The Bevy cubemap image (2D array of 6 layers, Cube view).
    pub fn image(&self) -> Image {
        use bevy::render::render_resource::{
            Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
        };
        Image {
            texture_view_descriptor: Some(TextureViewDescriptor {
                dimension: Some(TextureViewDimension::Cube),
                ..Default::default()
            }),
            ..Image::new(
                Extent3d {
                    width: self.face_size,
                    height: self.face_size,
                    depth_or_array_layers: 6,
                },
                TextureDimension::D2,
                self.data.clone(),
                TextureFormat::Rgba16Float,
                bevy::asset::RenderAssetUsages::RENDER_WORLD,
            )
        }
    }
}

/// Resolved `[skybox]`.
#[derive(Clone, Debug)]
pub struct SkyboxSettings {
    /// The resolved image path (recorded in the manifest's image list).
    pub resolved: PathBuf,
    pub cubemap: std::sync::Arc<SkyCubemap>,
    pub brightness: f32,
    /// Euler XYZ degrees.
    pub rotation_deg: [f32; 3],
    /// `Some(intensity)` = `environment_light = true`.
    pub environment_intensity: Option<f32>,
}

/// Euler XYZ degrees -> quaternion (the entity rotation convention).
pub fn euler_deg_quat(r: [f32; 3]) -> Quat {
    Quat::from_euler(EulerRot::XYZ, r[0].to_radians(), r[1].to_radians(), r[2].to_radians())
}

impl SkyboxSettings {
    pub fn skybox_component(&self, image: Handle<Image>) -> bevy::light::Skybox {
        bevy::light::Skybox {
            image: Some(image),
            brightness: self.brightness,
            rotation: euler_deg_quat(self.rotation_deg),
        }
    }

    pub fn environment_component(&self, image: Handle<Image>) -> Option<bevy::light::GeneratedEnvironmentMapLight> {
        self.environment_intensity.map(|intensity| bevy::light::GeneratedEnvironmentMapLight {
            environment_map: image,
            intensity,
            rotation: euler_deg_quat(self.rotation_deg),
            ..Default::default()
        })
    }
}

/// `[skybox] brightness` / `environment_intensity`: finite and >= 0.
pub(super) fn skybox_nonneg(source: &str, key: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && v >= 0.0 {
        return Ok(v);
    }
    Err(format!("{source}: [skybox] {key} must be finite and >= 0 (cd/m^2), got {v}"))
}

/// `[skybox] rotation`: finite degrees.
pub(super) fn skybox_rotation_check(source: &str, r: [f32; 3]) -> Result<[f32; 3], String> {
    if r.iter().all(|v| v.is_finite()) {
        return Ok(r);
    }
    Err(format!("{source}: [skybox] rotation must be finite Euler degrees [x, y, z], got {r:?}"))
}

/// Largest decoded skybox source, in texels (an 4096 x 2048 panorama).
const MAX_SKYBOX_TEXELS: u64 = 4096 * 2048;

/// Cube coordinate of texel centre (`s`, `t` in [-1, 1]) on cubemap
/// layer `face` (+X, -X, +Y, -Y, +Z, -Z), per the Vulkan / WebGPU
/// cube-sampling rule (sc, tc, ma table). Bevy samples cubemaps with
/// the world direction's z negated (`skybox.wesl`,
/// `environment_map.wesl`: "cubemaps are left-handed"), so the world
/// direction of this texel is `(c.x, c.y, -c.z)`.
pub(crate) fn cube_texel_world_dir(face: usize, s: f32, t: f32) -> [f32; 3] {
    let c = match face {
        0 => [1.0, -t, -s],
        1 => [-1.0, -t, s],
        2 => [s, 1.0, t],
        3 => [s, -1.0, -t],
        4 => [s, -t, 1.0],
        _ => [-s, -t, -1.0],
    };
    [c[0], c[1], -c[2]]
}

/// Decode the `[skybox]` image and build its cubemap (also used for
/// `[[probe]] kind = "reflection"` files).
pub(super) fn build_sky_cubemap(
    resolved: &Path,
    path: &str,
    stack: bool,
    linear: bool,
    face_size: Option<u32>,
    ctx: &str,
) -> Result<SkyCubemap, String> {
    let bytes = std::fs::read(resolved).map_err(|e| {
        format!("{ctx} path {path:?}: cannot read image {}: {e} (skybox paths resolve relative to the directory of the scene file)", resolved.display())
    })?;
    let reader = || {
        image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| format!("{ctx} path {path:?}: {e}"))
    };
    let (w, h) = reader()?
        .into_dimensions()
        .map_err(|e| format!("{ctx} path {path:?}: cannot decode image: {e}"))?;
    if w as u64 * h as u64 > MAX_SKYBOX_TEXELS {
        return Err(format!(
            "{ctx} path {path:?}: image is {w}x{h}; the largest accepted skybox image has {MAX_SKYBOX_TEXELS} texels (4096 x 2048)"
        ));
    }
    let n = if stack {
        if h != w * 6 {
            return Err(format!(
                "{ctx} layout = \"stack\" needs six square faces stacked vertically (height = 6 x width), got {w}x{h}"
            ));
        }
        if face_size.is_some() {
            return Err(format!(
                "{ctx} face_size only applies to layout = \"equirect\" (a stacked image's face edge is its width, {w}); remove it"
            ));
        }
        w
    } else {
        if w != h * 2 {
            return Err(format!(
                "{ctx} layout = \"equirect\" needs a 2:1 equirectangular image, got {w}x{h}"
            ));
        }
        match face_size {
            Some(f) => {
                if !(16..=2048).contains(&f) || !f.is_power_of_two() {
                    return Err(format!(
                        "{ctx} face_size must be a power of two in 16..=2048, got {f}"
                    ));
                }
                f
            }
            None => {
                let target = (w / 4).clamp(16, 1024);
                let mut f = 16u32;
                while f * 2 <= target {
                    f *= 2;
                }
                f
            }
        }
    };
    let img = reader()?
        .decode()
        .map_err(|e| format!("{ctx} path {path:?}: cannot decode image: {e}"))?
        .into_rgba32f();
    let lin = |v: f32| -> f32 {
        if linear {
            v
        } else {
            crate::texture::srgb_to_linear(v.clamp(0.0, 1.0))
        }
    };
    let texel = |x: u32, y: u32| -> [f32; 3] {
        let p = img.get_pixel(x, y).0;
        [lin(p[0]), lin(p[1]), lin(p[2])]
    };
    let mut data = Vec::with_capacity((n * n * 6 * 8) as usize);
    let mut push = |c: [f32; 3]| {
        for v in c {
            data.extend_from_slice(&half::f16::from_f32(v.max(0.0)).to_le_bytes());
        }
        data.extend_from_slice(&half::f16::from_f32(1.0).to_le_bytes());
    };
    if stack {
        for face in 0..6u32 {
            for y in 0..n {
                for x in 0..n {
                    push(texel(x, face * n + y));
                }
            }
        }
    } else {
        // Bilinear equirect lookup, wrapping in longitude and clamping
        // latitude to the texel centres (the cookie `equirect` rule).
        let (wf, hf) = (w as f32, h as f32);
        let sample = |u: f32, v: f32| -> [f32; 3] {
            let x = u * wf - 0.5;
            let y = (v * hf - 0.5).clamp(0.0, hf - 1.0);
            let x0 = libm::floorf(x);
            let y0 = libm::floorf(y);
            let (fx, fy) = (x - x0, y - y0);
            let xi = |k: i64| -> u32 { k.rem_euclid(w as i64) as u32 };
            let (x0i, y0i) = (x0 as i64, y0 as u32);
            let y1i = (y0i + 1).min(h - 1);
            let a = texel(xi(x0i), y0i);
            let b = texel(xi(x0i + 1), y0i);
            let c = texel(xi(x0i), y1i);
            let d = texel(xi(x0i + 1), y1i);
            let mut out = [0.0f32; 3];
            for k in 0..3 {
                let top = a[k] + (b[k] - a[k]) * fx;
                let bot = c[k] + (d[k] - c[k]) * fx;
                out[k] = top + (bot - top) * fy;
            }
            out
        };
        for face in 0..6usize {
            for j in 0..n {
                for i in 0..n {
                    let s = 2.0 * (i as f32 + 0.5) / n as f32 - 1.0;
                    let t = 2.0 * (j as f32 + 0.5) / n as f32 - 1.0;
                    let d = cube_texel_world_dir(face, s, t);
                    let len = libm::sqrtf(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
                    // Longitude 0 (u = 0.5) looks down world -Z, u grows
                    // toward +X; the top row is +Y.
                    let lon = libm::atan2f(d[0], -d[2]);
                    let lat = libm::asinf((d[1] / len).clamp(-1.0, 1.0));
                    let u = 0.5 + lon / (2.0 * core::f32::consts::PI);
                    let v = 0.5 - lat / core::f32::consts::PI;
                    push(sample(u, v));
                }
            }
        }
    }
    Ok(SkyCubemap { face_size: n, data })
}

/// Resolve `[skybox]`.
pub(super) fn resolve_skybox(
    dto: Option<&SkyboxDto>,
    style: &str,
    base_dir: Option<&Path>,
    source: &str,
) -> Result<Option<SkyboxSettings>, String> {
    let Some(d) = dto else {
        return Ok(None);
    };
    let ctx = format!("{source}: [skybox]");
    if style == "wire" {
        return Err(format!(
            "{ctx} does not apply to style \"wire\" (the wire pack renders everything as lines over a flat background); remove the table or switch the scene to pbr, toon or flat"
        ));
    }
    let stack = match d.layout.as_deref() {
        None | Some("equirect") => false,
        Some("stack") => true,
        Some(other) => {
            return Err(format!("{ctx} unknown layout {other:?}; valid layouts: {VALID_SKYBOX_LAYOUTS}"));
        }
    };
    let lower = d.path.to_ascii_lowercase();
    let float_file = lower.ends_with(".hdr") || lower.ends_with(".exr");
    let linear = match d.color_space.as_deref() {
        None => float_file,
        Some("linear") => true,
        Some("srgb") => false,
        Some(other) => return Err(format!("{ctx} unknown color_space {other:?}; valid: srgb, linear")),
    };
    let brightness = match d.brightness {
        None => 1000.0,
        Some(v) => skybox_nonneg(source, "brightness", v.0)?,
    };
    let rotation_deg = match d.rotation {
        None => [0.0; 3],
        Some(r) => skybox_rotation_check(source, [r[0].0, r[1].0, r[2].0])?,
    };
    let env_on = d.environment_light.unwrap_or(false);
    if d.environment_intensity.is_some() && !env_on {
        return Err(format!(
            "{ctx} environment_intensity needs `environment_light = true` — without the switch it would be silently ignored"
        ));
    }
    let environment_intensity = if env_on {
        if style != "pbr" {
            return Err(format!(
                "{ctx} environment_light = true only applies to style \"pbr\" (the {style} shader never samples environment maps); the skybox itself still works in {style} — remove environment_light"
            ));
        }
        Some(match d.environment_intensity {
            None => brightness,
            Some(v) => skybox_nonneg(source, "environment_intensity", v.0)?,
        })
    } else {
        None
    };
    let resolved = match base_dir {
        Some(b) => b.join(&d.path),
        None => PathBuf::from(&d.path),
    };
    let cubemap = build_sky_cubemap(&resolved, &d.path, stack, linear, d.face_size, &ctx)?;
    if env_on && !cubemap.face_size.is_power_of_two() {
        return Err(format!(
            "{ctx} environment_light = true needs a power-of-two face edge (Bevy's GeneratedEnvironmentMapLight filters a power-of-two cubemap), but the stacked image's faces are {}x{} — resize the image",
            cubemap.face_size, cubemap.face_size
        ));
    }
    Ok(Some(SkyboxSettings {
        resolved,
        cubemap: std::sync::Arc::new(cubemap),
        brightness,
        rotation_deg,
        environment_intensity,
    }))
}

// ---------------------------------------------------------------------------
// [atmosphere]
// ---------------------------------------------------------------------------

pub(super) const VALID_ATMOSPHERE_RENDERING: &str = "lut, raymarched";

/// The `[atmosphere]` table. Unknown keys are a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct AtmosphereDto {
    /// `Atmosphere::inner_radius`: the planet radius in metres, finite
    /// and > 0. Default 6 360 000 (Earth).
    #[serde(default)]
    pub(super) inner_radius: Option<FlexF32>,
    /// `Atmosphere::outer_radius`: where the atmosphere ends, metres
    /// from the planet centre, > inner_radius. Default 6 460 000.
    #[serde(default)]
    pub(super) outer_radius: Option<FlexF32>,
    /// `Atmosphere::ground_albedo`, linear [r, g, b], each in [0, 1].
    /// Default [0.3, 0.3, 0.3].
    #[serde(default)]
    pub(super) ground_albedo: Option<[FlexF32; 3]>,
    /// Multiplier on the Earth medium's scattering and absorption
    /// (`ScatteringMedium::with_density_multiplier`), finite and > 0.
    /// Default 1.0.
    #[serde(default)]
    pub(super) density: Option<FlexF32>,
    /// `AtmosphereSettings::rendering_method`: `"lut"` (Bevy's default
    /// `LookupTexture`) or `"raymarched"`.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_ATMOSPHERE_RENDERING))))]
    pub(super) rendering: Option<String>,
    /// `AtmosphereSettings::sky_max_samples`, 1..=256 (Bevy default 16).
    #[serde(default)]
    pub(super) sky_samples: Option<u32>,
    /// `AtmosphereSettings::aerial_view_lut_max_distance` in metres,
    /// finite and > 0 (Bevy default 32 000).
    #[serde(default)]
    pub(super) aerial_view_max_distance: Option<FlexF32>,
    /// `true` = Bevy `AtmosphereEnvironmentMapLight` on the camera: the
    /// sky lights the scene (ambient diffuse + reflections). pbr only.
    #[serde(default)]
    pub(super) environment_light: Option<bool>,
    /// `AtmosphereEnvironmentMapLight::intensity`, finite and >= 0
    /// (default 1.0). Needs `environment_light = true`.
    #[serde(default)]
    pub(super) environment_intensity: Option<FlexF32>,
    /// `AtmosphereEnvironmentMapLight::size`: cubemap edge, a power of
    /// two in 16..=512 (default 128). Needs `environment_light = true`.
    #[serde(default)]
    pub(super) environment_size: Option<u32>,
}

/// Why `[atmosphere] environment_light = true` refuses anything that
/// changes the sky over the shot. Bevy 0.20.1 runs the environment-map
/// filter (`light_probe::generate`, Render-schedule systems ordered
/// before `RenderSystems::Render`) before the render-graph node that
/// renders the atmosphere into the source cubemap
/// (`atmosphere_environment`), so the light the objects receive is
/// always the PREVIOUS frame's sky. With a changing sky, frame N of a
/// full render then differs from frame N of a `--frame-range` shard
/// (measured: the first shard frame differs, the rest match), which
/// breaks the engine's frame-index-purity rule.
pub const ATMOSPHERE_ENV_LAG: &str = "Bevy filters the atmosphere environment map one frame behind the sky (its filter runs before the pass that renders the sky cubemap), so a changing sky would make a frame depend on the frame before it and a --frame-range shard would differ from the full render. Keep the sun, the atmosphere and the camera position static, or remove environment_light";

/// Resolved `[atmosphere]`.
#[derive(Clone, Debug, PartialEq)]
pub struct AtmosphereKnobs {
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub ground_albedo: [f32; 3],
    pub density: f32,
    pub raymarched: bool,
    pub sky_samples: u32,
    pub aerial_view_max_distance: f32,
    /// `Some((intensity, size))` = `environment_light = true`.
    pub environment: Option<(f32, u32)>,
}

impl AtmosphereKnobs {
    pub fn settings_component(&self) -> bevy::pbr::AtmosphereSettings {
        bevy::pbr::AtmosphereSettings {
            sky_max_samples: self.sky_samples,
            aerial_view_lut_max_distance: self.aerial_view_max_distance,
            rendering_method: if self.raymarched {
                bevy::pbr::AtmosphereMode::Raymarched
            } else {
                bevy::pbr::AtmosphereMode::LookupTexture
            },
            ..Default::default()
        }
    }
}

/// `[atmosphere] ground_albedo`: each channel finite in [0, 1].
pub(super) fn atmosphere_albedo_check(source: &str, a: [f32; 3]) -> Result<[f32; 3], String> {
    if a.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) {
        return Ok(a);
    }
    Err(format!("{source}: [atmosphere] ground_albedo must be linear [r, g, b] with each channel in [0, 1], got {a:?}"))
}

/// `[atmosphere] environment_intensity`: finite and >= 0.
pub(super) fn atmosphere_env_intensity_check(source: &str, v: f32) -> Result<f32, String> {
    if v.is_finite() && v >= 0.0 {
        return Ok(v);
    }
    Err(format!("{source}: [atmosphere] environment_intensity must be finite and >= 0, got {v}"))
}

/// Resolve `[atmosphere]`.
pub(super) fn resolve_atmosphere(
    dto: Option<&AtmosphereDto>,
    style: &str,
    lights: &[SceneLight],
    source: &str,
) -> Result<Option<AtmosphereKnobs>, String> {
    let Some(d) = dto else {
        if lights.iter().any(|l| l.sun_disk.is_some()) {
            return Err(format!(
                "{source}: a [[light]] sets `sun_disk_angle` / `sun_disk_intensity`, but there is no [atmosphere] table (Bevy draws the sun disk only inside the atmosphere's sky) — add [atmosphere] or remove the keys"
            ));
        }
        return Ok(None);
    };
    let ctx = format!("{source}: [atmosphere]");
    if style == "wire" {
        return Err(format!(
            "{ctx} does not apply to style \"wire\" (the wire pack renders everything as lines over a flat background); remove the table or switch the scene to pbr, toon or flat"
        ));
    }
    if !lights.iter().any(|l| l.kind == LightKind::Directional) {
        return Err(format!(
            "{ctx} needs at least one kind = \"directional\" light: Bevy's atmosphere is lit by the scene's directional lights (each one is a sun), so without one the sky would be black"
        ));
    }
    let pos = |key: &str, v: f32| -> Result<f32, String> {
        if v.is_finite() && v > 0.0 {
            Ok(v)
        } else {
            Err(format!("{ctx} {key} must be finite and > 0, got {v}"))
        }
    };
    let inner_radius = match d.inner_radius {
        None => 6_360_000.0,
        Some(v) => pos("inner_radius", v.0)?,
    };
    let outer_radius = match d.outer_radius {
        None => 6_460_000.0,
        Some(v) => pos("outer_radius", v.0)?,
    };
    if outer_radius <= inner_radius {
        return Err(format!(
            "{ctx} outer_radius ({outer_radius}) must be greater than inner_radius ({inner_radius}): the atmosphere is the shell between the two"
        ));
    }
    let ground_albedo = match d.ground_albedo {
        None => [0.3; 3],
        Some(a) => atmosphere_albedo_check(source, [a[0].0, a[1].0, a[2].0])?,
    };
    let density = match d.density {
        None => 1.0,
        Some(v) => pos("density", v.0)?,
    };
    let raymarched = match d.rendering.as_deref() {
        None | Some("lut") => false,
        Some("raymarched") => true,
        Some(other) => {
            return Err(format!("{ctx} unknown rendering {other:?}; valid: {VALID_ATMOSPHERE_RENDERING}"));
        }
    };
    let sky_samples = d.sky_samples.unwrap_or(16);
    if !(1..=256).contains(&sky_samples) {
        return Err(format!("{ctx} sky_samples must be an integer in 1..=256, got {sky_samples}"));
    }
    let aerial_view_max_distance = match d.aerial_view_max_distance {
        None => 3.2e4,
        Some(v) => pos("aerial_view_max_distance", v.0)?,
    };
    let env_on = d.environment_light.unwrap_or(false);
    if !env_on && (d.environment_intensity.is_some() || d.environment_size.is_some()) {
        return Err(format!(
            "{ctx} environment_intensity / environment_size need `environment_light = true` — without the switch they would be silently ignored"
        ));
    }
    let environment = if env_on {
        if style != "pbr" {
            return Err(format!(
                "{ctx} environment_light = true only applies to style \"pbr\" (the {style} shader never samples environment maps); the atmosphere sky itself still works in {style} — remove environment_light"
            ));
        }
        let intensity = match d.environment_intensity {
            None => 1.0,
            Some(v) => atmosphere_env_intensity_check(source, v.0)?,
        };
        let size = d.environment_size.unwrap_or(128);
        if !(16..=512).contains(&size) || !size.is_power_of_two() {
            return Err(format!("{ctx} environment_size must be a power of two in 16..=512, got {size}"));
        }
        Some((intensity, size))
    } else {
        None
    };
    Ok(Some(AtmosphereKnobs {
        inner_radius,
        outer_radius,
        ground_albedo,
        density,
        raymarched,
        sky_samples,
        aerial_view_max_distance,
        environment,
    }))
}

/// One sky source per scene: `[environment]` (flat preset sky + sun
/// disc), `[sky]` (procedural dome), `[skybox]` and `[atmosphere]`
/// each paint the background, so any two together would hide one
/// behind the other (or double-light the scene) — a hard error naming
/// both. `[gi]` builds its environment map from the preset, so it
/// cannot sit next to an image or atmosphere environment light either
/// (it needs `[environment]`, which is refused here already).
pub(super) fn check_sky_sources(
    source: &str,
    environment: bool,
    sky: bool,
    skybox: bool,
    atmosphere: bool,
) -> Result<(), String> {
    let mut set: Vec<&str> = Vec::new();
    if environment && (skybox || atmosphere) {
        set.push("[environment]");
    }
    if sky {
        set.push("[sky]");
    }
    if skybox {
        set.push("[skybox]");
    }
    if atmosphere {
        set.push("[atmosphere]");
    }
    if set.len() > 1 {
        return Err(format!(
            "{source}: {} cannot be combined: each one is the scene's sky (the [environment] preset paints its sky colour, sun disc and sun light; [sky] is a textured dome; [skybox] is an image cubemap; [atmosphere] is Bevy's scattering sky lit by the directional lights), so one would hide or double the other — keep one",
            set.join(" and ")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::scene_file::{parse_scene_text, LightKind, ParsedScene, ShadowFilter, SoftShadows};

    const HEAD: &str = "name = \"b3\"\nstyle = \"STYLE\"\nduration_frames = 1\nwidth = 64\nheight = 36\n\n";
    const SUN: &str = "[[light]]\nname = \"sun\"\nkind = \"directional\"\ndirection = [0.0, -0.5, 0.866]\nintensity = 1000.0\n";
    const BALL: &str = "\n[[entity]]\nname = \"ball\"\nshape = \"sphere\"\nsize = [0.5]\nposition = [0.0, 0.5, 0.0]\ncolor = [200, 200, 200]\n";

    fn scene(style: &str, body: &str) -> String {
        format!("{}{body}{BALL}", HEAD.replace("STYLE", style))
    }
    fn parse(style: &str, body: &str) -> Result<ParsedScene, String> {
        parse_scene_text(&scene(style, body), "test")
    }
    fn err(style: &str, body: &str) -> String {
        match parse(style, body) {
            Ok(_) => panic!("expected an error for:\n{body}"),
            Err(e) => e,
        }
    }
    fn texture(name: &str) -> String {
        format!("{}/assets/textures/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    const RECT: &str = "[[light]]\nname = \"panel\"\nkind = \"rect\"\nposition = [0.0, 2.0, 0.0]\ndirection = [0.0, -1.0, 0.0]\nintensity = 100000.0\n";

    #[test]
    fn rect_light_parses_with_defaults() {
        let s = parse("pbr", RECT).expect("rect parses");
        assert_eq!(s.lights[0].kind, LightKind::Rect);
        assert_eq!(s.lights[0].rect_size, Some([1.0, 1.0]));
        let s = parse("pbr", &format!("{RECT}width = 3.0\nheight = 0.5\n")).unwrap();
        assert_eq!(s.lights[0].rect_size, Some([3.0, 0.5]));
    }

    #[test]
    fn rect_light_rules() {
        assert!(err("toon", RECT).contains("light kind \"rect\" only applies to style \"pbr\""));
        assert!(err("pbr", &format!("{RECT}shadows = true\n")).contains("light kind \"rect\": `shadows` does not apply"));
        assert!(err("pbr", &format!("{RECT}width = 0.0\n")).contains("width"));
        assert!(err("pbr", &RECT.replace("position = [0.0, 2.0, 0.0]\n", "")).contains("`position` is required"));
        assert!(err("pbr", &format!("{SUN}width = 2.0\n")).contains("`width` is only valid on a rect light"));
    }

    #[test]
    fn contact_shadows_rules() {
        let on = format!("[shadows]\ncontact = true\n\n{SUN}contact_shadows = true\n");
        let s = parse("pbr", &on).expect("contact parses");
        let c = s.shadows.contact.as_ref().expect("contact knobs");
        assert_eq!((c.steps, c.thickness, c.length), (16, 0.1, 0.3), "Bevy's defaults");
        assert!(s.lights[0].contact_shadows);
        // The flag without the camera switch, and the switch without a flag.
        assert!(err("pbr", &format!("{SUN}contact_shadows = true\n")).contains("there is no `[shadows] contact = true`"));
        assert!(err("pbr", &format!("[shadows]\ncontact = true\n\n{SUN}")).contains("no [[light]] sets `contact_shadows = true`"));
        // Knobs without the switch, ranges, style.
        assert!(err("pbr", &format!("[shadows]\ncontact_length = 0.5\n\n{SUN}")).contains("need `contact = true`"));
        assert!(err("pbr", &on.replace("contact = true\n", "contact = true\ncontact_steps = 0\n")).contains("1..=128"));
        assert!(err("pbr", &on.replace("contact = true\n", "contact = true\ncontact_thickness = -1.0\n")).contains("contact_thickness must be finite and > 0"));
        assert!(err("toon", &on).contains("only applies to style \"pbr\""));
        assert!(err("pbr", &format!("[shadows]\n\n{SUN}")).contains("sets nothing"));
    }

    #[test]
    fn shadow_filter_rules() {
        let s = parse("pbr", &format!("[shadows]\nfilter = \"hardware_2x2\"\n\n{SUN}shadows = true\n")).unwrap();
        assert_eq!(s.shadows.filter, Some(ShadowFilter::Hardware2x2));
        assert!(err("pbr", &format!("[shadows]\nfilter = \"temporal\"\n\n{SUN}")).contains("\"temporal\" is refused"));
        assert!(err("pbr", &format!("[shadows]\nfilter = \"pcf\"\n\n{SUN}")).contains("unknown filter"));
        assert!(err("wire", &format!("[shadows]\nfilter = \"gaussian\"\n\n{SUN}")).contains("does not apply to style \"wire\""));
    }

    #[test]
    fn soft_shadow_rules() {
        let s = parse("pbr", &format!("{SUN}shadows = true\nsoft_shadow_size = 3.0\n")).unwrap();
        assert_eq!(s.lights[0].soft_shadows, SoftShadows::Size(3.0));
        // Directional: needs a shadow map, takes the size, not the switch.
        assert!(err("pbr", &format!("{SUN}soft_shadow_size = 3.0\n")).contains("soft_shadow_size"));
        assert!(err("pbr", &format!("{SUN}shadows = true\nsoft_shadows = true\n")).contains("takes `soft_shadow_size"));
        // Spot: needs radius > 0.
        let spot = "[[light]]\nkind = \"spot\"\nposition = [0.0, 3.0, 0.0]\ndirection = [0.0, -1.0, 0.0]\nintensity = 100000.0\nsoft_shadows = true\n";
        assert!(err("pbr", spot).contains("needs `radius` > 0"));
        let s = parse("pbr", &format!("{spot}radius = 0.5\n")).unwrap();
        assert_eq!(s.lights[0].soft_shadows, SoftShadows::On);
        // Toon: the key-light path keeps the gradient; the light loop
        // (a spot light turns it on) quantises it away.
        assert!(parse("toon", &format!("{SUN}shadows = true\nsoft_shadow_size = 3.0\n")).is_ok());
        assert!(err("toon", &format!("{spot}radius = 0.5\n")).contains("no visible effect in style \"toon\""));
        assert!(parse("flat", &format!("{spot}radius = 0.5\n")).is_ok());
        assert!(err("wire", &format!("{SUN}shadows = true\nsoft_shadow_size = 3.0\n")).contains("wire"));
    }

    #[test]
    fn skybox_rules() {
        let eq = texture("test-sky-equirect.png");
        let s = parse("pbr", &format!("[skybox]\npath = {eq:?}\n\n{SUN}")).expect("equirect skybox");
        let sky = s.skybox.as_ref().unwrap();
        assert_eq!(sky.cubemap.face_size, 64, "256-wide equirect -> 64 px faces");
        assert_eq!(sky.cubemap.data.len(), 64 * 64 * 6 * 8);
        assert_eq!(sky.brightness, 1000.0);
        assert!(sky.environment_intensity.is_none());
        let s = parse("pbr", &format!("[skybox]\npath = {eq:?}\nenvironment_light = true\nbrightness = 500.0\n\n{SUN}")).unwrap();
        assert_eq!(s.skybox.as_ref().unwrap().environment_intensity, Some(500.0), "defaults to brightness");
        let st = texture("test-sky-stack.png");
        let s = parse("toon", &format!("[skybox]\npath = {st:?}\nlayout = \"stack\"\n\n{SUN}")).expect("stack skybox in toon");
        assert_eq!(s.skybox.as_ref().unwrap().cubemap.face_size, 32);
        assert!(err("toon", &format!("[skybox]\npath = {eq:?}\nenvironment_light = true\n\n{SUN}")).contains("only applies to style \"pbr\""));
        assert!(err("pbr", &format!("[skybox]\npath = {st:?}\n\n{SUN}")).contains("needs a 2:1"));
        assert!(err("pbr", &format!("[skybox]\npath = {eq:?}\nlayout = \"stack\"\n\n{SUN}")).contains("height = 6 x width"));
        assert!(err("pbr", &format!("[skybox]\npath = {eq:?}\nface_size = 48\n\n{SUN}")).contains("power of two"));
        assert!(err("pbr", &format!("[skybox]\npath = {eq:?}\nenvironment_intensity = 2.0\n\n{SUN}")).contains("needs `environment_light = true`"));
        assert!(err("pbr", &format!("[skybox]\npath = {eq:?}\nbrightness = -1.0\n\n{SUN}")).contains(">= 0"));
        assert!(err("pbr", &format!("[skybox]\npath = \"missing.png\"\n\n{SUN}")).contains("cannot read image"));
        assert!(err("wire", &format!("[skybox]\npath = {eq:?}\n\n{SUN}")).contains("wire"));
    }

    #[test]
    fn equirect_cubemap_faces_point_the_right_way() {
        // The test image's markers sit just above the horizon: red at
        // +X, green at -X, magenta at +Z. Layer order +X, -X, +Y, -Y,
        // +Z, -Z; Bevy looks a world direction up at (x, y, -z), so the
        // +Z layer holds world -Z and the -Z layer world +Z. Sample each
        // side face's centre column a few texels above the horizon row
        // (face rows grow toward -Y).
        let eq = texture("test-sky-equirect.png");
        let s = parse("pbr", &format!("[skybox]\npath = {eq:?}\ncolor_space = \"linear\"\n\n{SUN}")).unwrap();
        let cube = &s.skybox.as_ref().unwrap().cubemap;
        let f = cube.face_size as usize;
        let texel = |face: usize| -> [f32; 3] {
            let i = ((face * f + f / 2 - f / 16) * f + f / 2) * 8;
            let ch = |c: usize| half::f16::from_le_bytes([cube.data[i + 2 * c], cube.data[i + 2 * c + 1]]).to_f32();
            [ch(0), ch(1), ch(2)]
        };
        let (px, nx, pz) = (texel(0), texel(1), texel(5));
        assert!(px[0] > 0.6 && px[1] < 0.3 && px[2] < 0.3, "+X red, got {px:?}");
        assert!(nx[1] > 0.6 && nx[0] < 0.3 && nx[2] < 0.3, "-X green, got {nx:?}");
        assert!(pz[0] > 0.6 && pz[2] > 0.6 && pz[1] < 0.3, "+Z magenta, got {pz:?}");
    }

    #[test]
    fn atmosphere_rules() {
        let s = parse("pbr", &format!("[atmosphere]\n\n{SUN}sun_disk_angle = 2.0\n")).expect("atmosphere parses");
        let a = s.atmosphere.as_ref().unwrap();
        assert_eq!((a.inner_radius, a.outer_radius, a.sky_samples), (6_360_000.0, 6_460_000.0, 16));
        assert!(a.environment.is_none());
        assert_eq!(s.lights[0].sun_disk, Some([2.0, 1.0]));
        assert!(parse("flat", &format!("[atmosphere]\n\n{SUN}")).is_ok());
        assert!(err("pbr", "[atmosphere]\n").contains("needs at least one kind = \"directional\" light"));
        assert!(err("pbr", &format!("{SUN}sun_disk_angle = 2.0\n")).contains("there is no [atmosphere] table"));
        assert!(err("pbr", &format!("[atmosphere]\n\n{SUN}sun_disk_angle = 20.0\n")).contains("sun_disk_angle"));
        assert!(err("pbr", &format!("[atmosphere]\nouter_radius = 6000000.0\n\n{SUN}")).contains("must be greater than inner_radius"));
        assert!(err("pbr", &format!("[atmosphere]\nground_albedo = [1.5, 0.3, 0.3]\n\n{SUN}")).contains("ground_albedo"));
        assert!(err("pbr", &format!("[atmosphere]\nrendering = \"fast\"\n\n{SUN}")).contains("unknown rendering"));
        assert!(err("pbr", &format!("[atmosphere]\nenvironment_size = 100\n\n{SUN}")).contains("need `environment_light = true`"));
        assert!(err("pbr", &format!("[atmosphere]\nenvironment_light = true\nenvironment_size = 100\n\n{SUN}")).contains("power of two in 16..=512"));
        assert!(err("toon", &format!("[atmosphere]\nenvironment_light = true\n\n{SUN}")).contains("only applies to style \"pbr\""));
    }

    #[test]
    fn atmosphere_environment_light_refuses_a_changing_sky() {
        let base = format!("[atmosphere]\nenvironment_light = true\n\n{SUN}");
        assert!(parse("pbr", &base).is_ok());
        let sun_track = "\n[[track]]\nname = \"s\"\nkind = \"param\"\ntarget = \"light.sun.intensity\"\n[[track.keyframes]]\nframe = 0\nvalue = 500.0\n";
        assert!(err("pbr", &format!("{base}{sun_track}")).contains("one frame behind the sky"));
        let albedo = "\n[[track]]\nname = \"g\"\nkind = \"param\"\ntarget = \"atmosphere.ground_albedo\"\n[[track.keyframes]]\nframe = 0\nvalue = [0.2, 0.2, 0.2]\n";
        assert!(err("pbr", &format!("{base}{albedo}")).contains("one frame behind the sky"));
        let cam = "\n[[track]]\nname = \"c\"\nkind = \"camera_position\"\ntarget = \"camera\"\n[[track.keyframes]]\nframe = 0\nvalue = [0.0, 1.0, 5.0]\n";
        assert!(err("pbr", &format!("{base}{cam}")).contains("moves the camera"));
        // Measured shard-exact next to the environment light (look-at,
        // ev100, fov, a point light, an entity): allowed.
        let look = "\n[[track]]\nname = \"l\"\nkind = \"camera_look_at\"\ntarget = \"camera\"\n[[track.keyframes]]\nframe = 0\nvalue = [1.0, 2.0, -5.0]\n";
        let ev = "\n[[track]]\nname = \"e\"\nkind = \"param\"\ntarget = \"camera.ev100\"\n[[track.keyframes]]\nframe = 0\nvalue = 9.0\n";
        assert!(parse("pbr", &format!("{base}{look}{ev}")).is_ok());
        // Without the environment light the same tracks are fine.
        let plain = format!("[atmosphere]\n\n{SUN}");
        assert!(parse("pbr", &format!("{plain}{sun_track}{albedo}{cam}")).is_ok());
    }

    #[test]
    fn b1_exposure_and_exr_combine_with_b3() {
        let eq = texture("test-sky-equirect.png");
        let cam = "\n[[camera]]\nposition = [0.0, 1.0, 5.0]\nlook_at = [0.0, 1.0, 0.0]\nev100 = 8.7\n";
        let exr = "\n[output]\nformat = \"exr\"\n";
        assert!(parse("pbr", &format!("[skybox]\npath = {eq:?}\nenvironment_light = true\n\n{SUN}{cam}{exr}")).is_ok());
        assert!(parse("pbr", &format!("[atmosphere]\nenvironment_light = true\n\n{SUN}{cam}{exr}")).is_ok());
        assert!(parse("pbr", &format!("{RECT}{cam}{exr}")).is_ok());
    }

    #[test]
    fn point_soft_shadows_in_toon_are_refused() {
        // `radius` (required by soft_shadows) turns the toon light loop on.
        let pt = "[[light]]\nkind = \"point\"\nposition = [0.0, 3.0, 0.0]\nintensity = 100000.0\nradius = 0.5\nsoft_shadows = true\n";
        assert!(parse("pbr", pt).is_ok());
        assert!(parse("flat", pt).is_ok());
        assert!(err("toon", pt).contains("no visible effect in style \"toon\""));
    }

    #[test]
    fn one_sky_source_per_scene() {
        let eq = texture("test-sky-equirect.png");
        let e = err("pbr", &format!("[skybox]\npath = {eq:?}\n\n[atmosphere]\n\n{SUN}"));
        assert!(e.contains("[skybox] and [atmosphere] cannot be combined"), "{e}");
        let e = err("pbr", &format!("[environment]\npreset = \"day\"\n\n[atmosphere]\n\n{SUN}"));
        assert!(e.contains("[environment] and [atmosphere] cannot be combined"), "{e}");
    }

    #[test]
    fn scenes_without_b3_keys_resolve_to_defaults() {
        let s = parse("pbr", SUN).unwrap();
        assert_eq!(s.shadows, Default::default());
        assert!(s.skybox.is_none() && s.atmosphere.is_none());
        assert_eq!(s.lights[0].soft_shadows, SoftShadows::Off);
        assert!(!s.lights[0].contact_shadows && s.lights[0].sun_disk.is_none() && s.lights[0].rect_size.is_none());
    }

    #[test]
    fn b3_param_tracks() {
        let track = |target: &str, value: &str| {
            format!("\n[[track]]\nname = \"t\"\nkind = \"param\"\ntarget = \"{target}\"\n[[track.keyframes]]\nframe = 0\nvalue = {value}\n")
        };
        assert!(parse("pbr", &format!("{RECT}{}", track("light.panel.width", "2.0"))).is_ok());
        assert!(err("pbr", &format!("{RECT}{}", track("light.panel.width", "0.0"))).contains("width"));
        assert!(err("pbr", &format!("{SUN}{}", track("light.sun.width", "2.0"))).contains("applies to rect lights"));
        let contact = format!("[shadows]\ncontact = true\n\n{SUN}contact_shadows = true\n");
        assert!(parse("pbr", &format!("{contact}{}", track("shadows.contact_length", "0.5"))).is_ok());
        assert!(err("pbr", &format!("{SUN}{}", track("shadows.contact_length", "0.5"))).contains("contact shadows are off"));
        assert!(err("pbr", &format!("{contact}{}", track("shadows.contact_steps", "8"))).contains("contact_steps"));
        let eq = texture("test-sky-equirect.png");
        let sky = format!("[skybox]\npath = {eq:?}\n\n{SUN}");
        assert!(parse("pbr", &format!("{sky}{}", track("skybox.rotation", "[0.0, 90.0, 0.0]"))).is_ok());
        assert!(parse("pbr", &format!("{sky}{}", track("skybox.brightness", "500.0"))).is_ok());
        assert!(err("pbr", &format!("{sky}{}", track("skybox.environment_intensity", "500.0"))).contains("environment_light = true"));
        assert!(err("pbr", &format!("{SUN}{}", track("skybox.brightness", "500.0"))).contains("no [skybox] table"));
        let soft = format!("{SUN}shadows = true\nsoft_shadow_size = 2.0\n");
        assert!(parse("pbr", &format!("{soft}{}", track("light.sun.soft_shadow_size", "4.0"))).is_ok());
        assert!(err("pbr", &format!("{SUN}shadows = true\n{}", track("light.sun.soft_shadow_size", "4.0"))).contains("no static `soft_shadow_size`"));
        let atm = format!("[atmosphere]\n\n{SUN}sun_disk_angle = 1.0\n");
        assert!(parse("pbr", &format!("{atm}{}", track("light.sun.sun_disk_angle", "3.0"))).is_ok());
        assert!(parse("pbr", &format!("{atm}{}", track("atmosphere.ground_albedo", "[0.1, 0.2, 0.3]"))).is_ok());
    }
}
