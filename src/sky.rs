//! Procedural sky (loop 10, wave 2): a visible gradient sky with clouds
//! and a sun glow, as a textured dome.
//!
//! The problem it solves: the `[environment]` preset's sky is a flat
//! clear colour — the place changes, but the sky itself has no
//! gradient, no clouds, no sun glow. `[sky]` replaces that flat colour
//! with a dome: a big inward-facing lat-long sphere (radius 40) centred
//! on the origin, textured with an equirectangular image generated in
//! code at `Startup` — no image files shipped, no shader work per
//! style.
//!
//! The texture is a pure function of the `[sky]` knobs + the preset:
//! * the gradient is [`crate::gi::sky_radiance`] — the SAME sky model
//!   the GI cubemap uses (zenith / horizon / ground, two smoothsteps),
//!   so the visible sky and the GI light are one sky, not two. When a
//!   scene has both `[sky]` and `[gi]`, the env map is built from the
//!   sky's own zenith/horizon
//!   (`crate::gi::sky_environment_map_gradient`); a `[gi]`-only scene
//!   keeps the loop-9 flat sky and its pin.
//! * the sun glow is a power falloff around the preset sun direction
//!   (the same direction the sun disc sits in), in the disc's colour.
//! * the clouds are the material system's value-noise fBm
//!   (`crate::material::fbm_value`), periodic in u so the seam wraps,
//!   masked by a coverage smoothstep — `clouds = 0` is a clean gradient
//!   sky, `1` is overcast.
//!
//! Rendering, per style: the dome is unlit in every style (PBR:
//! `StandardMaterial { unlit: true }`; toon: `emissive.x = 1` with the
//! texture, the sun-disc treatment; flat: the new `FlatParams.emissive`
//! field, the same treatment). Distance fog still applies on top of
//! the dome exactly as it applies to the sun disc — in the `foggy`
//! preset (density 0.06) the dome reads mostly as the fog colour,
//! which IS the preset sky colour, so the scene degrades to today's
//! flat sky instead of breaking. The dome is `NotShadowCaster`: a
//! 40-metre sphere must never cast a shadow onto the scene.
//!
//! Limits (documented, not hidden): the dome is fixed at the origin,
//! radius 40 — the camera must stay inside it (every shipped scene
//! does; a camera track that flies past 40 units would exit the sky).
//! The clouds are a 2D equirectangular texture, not volumetric
//! clouds: they stretch near the poles and have no parallax. The sun
//! glow is centred on the preset sun direction, not the clamped disc
//! position, so glow and disc can sit a few degrees apart.

use bevy::{
    asset::RenderAssetUsages,
    color::Color,
    image::{Image, ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    mesh::{Indices, Mesh, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

/// Dome radius in metres. The camera must stay inside it (see the
/// module docs). 40 is far outside every shipped camera path
/// (cameras sit ~9–15 units out) and far inside Bevy's default far
/// plane (1000), so the dome is always the background and never
/// clipped.
pub const SKY_DOME_RADIUS: f32 = 40.0;

/// Dome tessellation: 48 segments around, 24 rings pole to pole.
/// Fine enough that the gradient and the cloud field read smooth at
/// 640x360 (1225 vertices, 2304 triangles — one draw call).
pub const SKY_DOME_SEGMENTS: u32 = 48;
pub const SKY_DOME_RINGS: u32 = 24;

/// Sky texture resolution: 512x256 equirectangular. Fine enough that
/// the gradient is smooth and the clouds read at 640x360; generation
/// is one fBm evaluation per texel (131k), instant at `Startup`.
pub const SKY_TEXTURE_WIDTH: u32 = 512;
pub const SKY_TEXTURE_HEIGHT: u32 = 256;

/// Default zenith darkening: the overhead sky is the preset sky
/// darkened by this factor in LINEAR space (0.5 = one stop darker).
/// A derivation, not a tune: the horizon is the bright scattered sky,
/// the zenith is the same sky seen through less air — half the
/// radiance is the classic clear-day gradient. An author who wants a
/// different zenith sets `zenith_color` explicitly.
pub const ZENITH_DARKEN: f32 = 0.5;

/// Sun-glow falloff: `pow(max(dot(dir, sun_dir), 0), 8)` — a broad
/// halo (~30 degrees) around the sun, not a second disc.
const SUN_GLOW_POWER: f32 = 8.0;

/// Cloud coverage mapping: the cloud mask is
/// `smoothstep(1 - clouds, 1 - clouds + 0.25, fbm)`. `clouds = 0`
/// thresholds at 1.0 (fbm never reaches it — no clouds); `1`
/// thresholds at 0.0 (overcast). 0.25 is the soft edge width.
const CLOUD_EDGE: f32 = 0.25;

/// Default sun-glow strength (0..=1). 0.5 is a visible halo that does
/// not wash out the horizon.
pub const DEFAULT_SUN_GLOW: f32 = 0.5;

/// Default cloud coverage (0..=1). 0.0: a clean gradient sky unless
/// the author asks for clouds.
pub const DEFAULT_CLOUDS: f32 = 0.0;

/// Default cloud noise cells around the sky (1..=32, integer — the
/// field tiles, so the seam wraps). Default 4.
pub const DEFAULT_CLOUD_SCALE: u32 = 4;

/// Maximum cloud noise cells around the sky.
pub const MAX_CLOUD_SCALE: u32 = 32;

/// Default cloud fBm octaves (1..=8). Default 3.
pub const DEFAULT_CLOUD_OCTAVES: u32 = 3;

/// Maximum cloud fBm octaves.
pub const MAX_CLOUD_OCTAVES: u32 = 8;

/// Default cloud colour (sRGB): white.
pub const DEFAULT_CLOUD_COLOR: [u8; 3] = [255, 255, 255];

/// A resolved `[sky]` table: the scene's procedural sky. `None` on
/// `ParsedScene` = no `[sky]` table, the flat preset clear colour,
/// bit-identical to before. All colours are resolved sRGB bytes
/// (defaults already applied in `convert`, so `setup_scene_file`
/// only builds).
#[derive(Clone, Debug)]
pub struct SkySettings {
    /// Overhead sky colour (sRGB). Default: the preset sky darkened
    /// by [`ZENITH_DARKEN`] in linear space.
    pub zenith: [u8; 3],
    /// Horizon sky colour (sRGB). Default: the preset sky colour.
    pub horizon: [u8; 3],
    /// Sun-glow strength (0..=1). Default [`DEFAULT_SUN_GLOW`].
    pub sun_glow: f32,
    /// Cloud coverage (0..=1). Default [`DEFAULT_CLOUDS`] (no clouds).
    pub clouds: f32,
    /// Cloud noise seed. Same seed -> same clouds.
    pub cloud_seed: u64,
    /// Cloud noise cells around the sky (1..=32, integer — the field
    /// tiles, so the seam wraps). Default 4.
    pub cloud_scale: u32,
    /// Cloud fBm octaves (1..=8). Default 3.
    pub cloud_octaves: u32,
    /// Cloud colour (sRGB). Default white.
    pub cloud_color: [u8; 3],
}

/// Derive the default zenith colour from the preset sky: the sky
/// darkened by [`ZENITH_DARKEN`] in linear space, back to sRGB bytes.
pub fn derive_zenith(sky_srgb: [u8; 3]) -> [u8; 3] {
    let linear = Color::srgb_u8(sky_srgb[0], sky_srgb[1], sky_srgb[2]).to_linear();
    let dark = Color::LinearRgba(bevy::color::LinearRgba::new(
        linear.red * ZENITH_DARKEN,
        linear.green * ZENITH_DARKEN,
        linear.blue * ZENITH_DARKEN,
        1.0,
    ));
    let rgba = dark.to_srgba().to_u8_array();
    [rgba[0], rgba[1], rgba[2]]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The sky dome mesh: a lat-long sphere, radius [`SKY_DOME_RADIUS`],
/// centred on the origin, wound so its FRONT faces point INWARD (the
/// camera sits inside the sphere — with Bevy's default back-face
/// culling, outward-wound triangles would be invisible from inside).
/// Normals point inward too (toward the centre); UVs are
/// equirectangular (u = azimuth / 2*pi, v = 0 at the north pole),
/// matching the texture [`sky_image`] generates, so texel (i, j)
/// lands on the vertex whose direction it was computed for.
pub fn sky_dome_mesh() -> Mesh {
    let segs = SKY_DOME_SEGMENTS as usize;
    let rings = SKY_DOME_RINGS as usize;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity((rings + 1) * (segs + 1));
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity((rings + 1) * (segs + 1));
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity((rings + 1) * (segs + 1));
    for j in 0..=rings {
        let v = j as f32 / rings as f32;
        // Latitude: +90 (north pole) at v = 0, -90 at v = 1.
        let lat = (0.5 - v) * std::f32::consts::PI;
        let (sin_lat, cos_lat) = lat.sin_cos();
        for i in 0..=segs {
            let u = i as f32 / segs as f32;
            let az = u * 2.0 * std::f32::consts::PI;
            let (sin_az, cos_az) = az.sin_cos();
            let dir = [cos_lat * cos_az, sin_lat, cos_lat * sin_az];
            positions.push([
                dir[0] * SKY_DOME_RADIUS,
                dir[1] * SKY_DOME_RADIUS,
                dir[2] * SKY_DOME_RADIUS,
            ]);
            // Inward normal: toward the centre.
            normals.push([-dir[0], -dir[1], -dir[2]]);
            uvs.push([u, v]);
        }
    }
    // Inward winding: for the quad (ring j, seg i) the two triangles
    // are (a, b, d) and (a, d, c) with a = (j, i), b = (j+1, i),
    // c = (j, i+1), d = (j+1, i+1) — verified at the north pole: the
    // triangle (pole, az=0, az=90deg) has a geometric normal pointing
    // down-inward, i.e. its vertices read counter-clockwise from
    // inside, so it is front-facing from inside the dome.
    let mut indices: Vec<u32> = Vec::with_capacity(rings * segs * 6);
    let row = segs + 1;
    for j in 0..rings {
        for i in 0..segs {
            let a = (j * row + i) as u32;
            let b = ((j + 1) * row + i) as u32;
            let c = (j * row + i + 1) as u32;
            let d = ((j + 1) * row + i + 1) as u32;
            indices.extend_from_slice(&[a, b, d, a, d, c]);
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_indices(Indices::U32(indices))
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

/// Direction a sky-texel (u, v) points in: u = azimuth / 2*pi,
/// v = 0 at the north pole — the same mapping [`sky_dome_mesh`]
/// uses for its UVs, so the texture and the mesh agree texel for
/// vertex.
fn texel_direction(u: f32, v: f32) -> [f32; 3] {
    let lat = (0.5 - v) * std::f32::consts::PI;
    let az = u * 2.0 * std::f32::consts::PI;
    let (sin_lat, cos_lat) = lat.sin_cos();
    let (sin_az, cos_az) = az.sin_cos();
    [cos_lat * cos_az, sin_lat, cos_lat * sin_az]
}

/// Build the sky texture: an equirectangular image of the resolved
/// sky — gradient (the GI sky model) + sun glow + clouds — in sRGB
/// bytes. `sun_dir` is the preset sun direction (unit) and
/// `sun_disc_srgb` the disc colour (the glow's colour). Pure function
/// of the inputs: same settings, same bytes, every run.
pub fn sky_image(
    images: &mut Assets<Image>,
    settings: &SkySettings,
    sun_dir: Vec3,
    sun_disc_srgb: [u8; 3],
) -> Handle<Image> {
    let to_linear = |c: [u8; 3]| -> [f32; 3] {
        let l = Color::srgb_u8(c[0], c[1], c[2]).to_linear();
        [l.red, l.green, l.blue]
    };
    let zenith = to_linear(settings.zenith);
    let horizon = to_linear(settings.horizon);
    let ground = [
        horizon[0] * crate::gi::GROUND_DARKEN,
        horizon[1] * crate::gi::GROUND_DARKEN,
        horizon[2] * crate::gi::GROUND_DARKEN,
    ];
    let cloud_rgb = to_linear(settings.cloud_color);
    let sun_rgb = to_linear(sun_disc_srgb);

    let w = SKY_TEXTURE_WIDTH as usize;
    let h = SKY_TEXTURE_HEIGHT as usize;
    let mut data = vec![0u8; w * h * 4];
    for j in 0..h {
        let v = (j as f32 + 0.5) / h as f32;
        for i in 0..w {
            let u = (i as f32 + 0.5) / w as f32;
            let dir = texel_direction(u, v);
            // Gradient: the GI sky model (one sky, not two).
            let mut rgb = crate::gi::sky_radiance(dir[1], zenith, horizon, ground);
            // Sun glow: power falloff around the sun direction.
            let s = (dir[0] * sun_dir.x + dir[1] * sun_dir.y + dir[2] * sun_dir.z).max(0.0);
            let glow = s.powf(SUN_GLOW_POWER) * settings.sun_glow;
            for c in 0..3 {
                rgb[c] += sun_rgb[c] * glow;
            }
            // Clouds: fBm mask, only above the horizon (faded in
            // over the horizon band so no cloud hangs below it).
            if settings.clouds > 0.0 {
                let fbm = crate::material::fbm_value(
                    u * settings.cloud_scale as f32,
                    v * settings.cloud_scale as f32,
                    settings.cloud_seed,
                    settings.cloud_scale,
                    settings.cloud_octaves,
                );
                let mask = smoothstep(
                    1.0 - settings.clouds,
                    1.0 - settings.clouds + CLOUD_EDGE,
                    fbm,
                ) * smoothstep(-0.02, 0.15, dir[1]);
                for c in 0..3 {
                    rgb[c] += (cloud_rgb[c] - rgb[c]) * mask;
                }
            }
            let px = Color::LinearRgba(bevy::color::LinearRgba::new(
                rgb[0].clamp(0.0, 1.0),
                rgb[1].clamp(0.0, 1.0),
                rgb[2].clamp(0.0, 1.0),
                1.0,
            ))
            .to_srgba()
            .to_u8_array();
            let out = (j * w + i) * 4;
            data[out] = px[0];
            data[out + 1] = px[1];
            data[out + 2] = px[2];
            data[out + 3] = 255;
        }
    }
    // The texture tiles in u (the cloud field's period wraps exactly
    // at the seam), so the sampler repeats: the default ClampToEdge
    // would leave a one-texel discontinuity where azimuth 359.3deg
    // meets 0.35deg. V repeats too (harmless — the poles converge).
    let mut image = Image::new(
        Extent3d {
            width: SKY_TEXTURE_WIDTH,
            height: SKY_TEXTURE_HEIGHT,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        ..Default::default()
    });
    images.add(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings() -> SkySettings {
        SkySettings {
            zenith: [60, 100, 160],
            horizon: [135, 206, 235],
            sun_glow: 0.5,
            clouds: 0.0,
            cloud_seed: 0,
            cloud_scale: 4,
            cloud_octaves: 3,
            cloud_color: [255, 255, 255],
        }
    }

    #[test]
    fn dome_mesh_normals_point_inward() {
        // Every vertex normal points at the centre (inward): the dot
        // of (position, normal) is -radius.
        let mesh = sky_dome_mesh();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .expect("positions")
            .as_float3()
            .expect("float3 positions");
        let normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .expect("normals")
            .as_float3()
            .expect("float3 normals");
        assert_eq!(positions.len(), normals.len());
        for (p, n) in positions.iter().zip(normals.iter()) {
            let dot = p[0] * n[0] + p[1] * n[1] + p[2] * n[2];
            assert!((dot + SKY_DOME_RADIUS).abs() < 1e-4, "dot {dot}");
        }
        // UVs span the full [0, 1] x [0, 1] equirect. (Bevy 0.20 has
        // no `as_float2` accessor — only `as_float3` — so match the
        // Float32x2 variant directly.)
        let uvs = mesh
            .attribute(Mesh::ATTRIBUTE_UV_0)
            .expect("uvs");
        let uvs = match uvs {
            bevy::mesh::VertexAttributeValues::Float32x2(v) => v,
            other => panic!("uvs must be Float32x2, got {other:?}"),
        };
        assert!(uvs.iter().any(|uv| uv[0] == 0.0 && uv[1] == 0.0));
        assert!(uvs.iter().any(|uv| uv[0] == 1.0 && uv[1] == 1.0));
    }

    #[test]
    fn texel_direction_endpoints() {
        // v = 0 is the north pole, v = 1 the south pole, v = 0.5 the
        // equator (any azimuth). (Approximate: cos(pi/2) in f32 is
        // -4.37e-8, not 0, so the pole x/z are ~1e-8, not exactly 0 —
        // the equator assertion already used an epsilon; the poles do
        // now too.)
        let close = |a: [f32; 3], b: [f32; 3]| {
            (0..3).all(|c| (a[c] - b[c]).abs() < 1e-6)
        };
        assert!(close(texel_direction(0.25, 0.0), [0.0, 1.0, 0.0]));
        let eq = texel_direction(0.0, 0.5);
        assert!((eq[0] - 1.0).abs() < 1e-6 && eq[1].abs() < 1e-6 && eq[2].abs() < 1e-6);
        assert!(close(texel_direction(0.75, 1.0), [0.0, -1.0, 0.0]));
    }

    #[test]
    fn derive_zenith_darkens_in_linear() {
        // Day sky (135, 206, 235) darkened by 0.5 in linear space is
        // NOT half the sRGB bytes (that would be a gamma error: 68,
        // 103, 118): linear darkening lands brighter than half-bytes
        // (about 98, 151, 173) and darker than the sky itself.
        let z = derive_zenith([135, 206, 235]);
        assert!(z[0] > 68 && z[0] < 135, "zenith r {}", z[0]);
        assert!(z[1] > 103 && z[1] < 206, "zenith g {}", z[1]);
        assert!(z[2] > 118 && z[2] < 235, "zenith b {}", z[2]);
    }
}
