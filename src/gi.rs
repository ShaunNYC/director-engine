//! Global illumination, wave 1 (loop 9): sky image-based lighting.
//!
//! The one GI route that is landable in a single round (irradiance
//! volumes, SSGI and voxel cone tracing were spiked and are NO-GO): a
//! *view environment map* —
//! Bevy's shipped `EnvironmentMapLight` on the camera — whose
//! diffuse/specular cubemaps are authored here, in code, from the
//! scene's `[environment]` preset. No compute passes, no baker, no
//! external assets: the cubemap is a pure function of the preset sky
//! colour, built once in `Startup`, so the mechanism is deterministic
//! by construction and headless-safe on lavapipe (a view env map
//! needs no binding arrays, unlike probe env maps).
//!
//! What it is, honestly: indirect light from the *environment*
//! (sky/ground). Up-facing surfaces get sky light, down-facing
//! surfaces get ground light, sideways surfaces get the horizon.
//! It does NOT capture light bounced off scene geometry (no
//! inter-reflection, no colour bleed) — that needs irradiance
//! volumes / SSGI / voxel cone tracing, all NO-GO this round.
//!
//! Shape (mirrors Bevy's own `EnvironmentMapLight::
//! hemispherical_gradient`, `bevy_light/src/probe.rs`): two 4x4x6
//! `Rgba16Float` cubemaps, one handle each for diffuse and specular.
//! 4x4 (not Bevy's 1x1) so the horizon blends continuously instead
//! of snapping at the 45-degree face boundaries.
//!
//! The diffuse map is a *real* irradiance map, not the raw sky: each
//! texel stores E(n) = integral over the sphere of L(w) * max(0, n.w)
//! dw, evaluated by fixed numeric integration (256-point Fibonacci
//! sphere, no RNG). The sky radiance model L depends only on the
//! direction's y-component, so E depends only on n.y too — the
//! integral is tabulated once on a 33-point n.y grid and interpolated
//! per texel. The specular map stores the raw radiance L (the same
//! approximation Bevy's helper makes: one image for both maps).
//!
//! Cubemap face order is [+X, -X, +Y, -Y, +Z, -Z] (Bevy/wgpu
//! convention, same as the helper). Only the y-component of each
//! texel direction is needed (L depends only on y): +Y face = +1,
//! -Y face = -1, side faces y = 1 - 2v with v = (row + 0.5) / 4
//! (row 0 is the top of the face, i.e. the sky side — the Vulkan
//! cubemap convention, tc = -y on side faces). Verified empirically:
//! a GI sphere renders sky-bright on top and dark underneath.

use bevy::{
    asset::RenderAssetUsages,
    image::Image,
    light::EnvironmentMapLight,
    render::render_resource::{
        Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor,
        TextureViewDimension,
    },
};

/// Cubemap face resolution in texels. 4x4: enough for a smooth
/// horizon blend on a gradient sky, cheap to build (96 texels/map).
const FACE_SIZE: u32 = 4;

/// Fibonacci-sphere sample count for the irradiance integral. Fixed
/// points, no RNG — the same samples every run, so the table (and
/// therefore every hash) is exactly reproducible.
const INTEGRATION_SAMPLES: usize = 256;

/// n.y grid points for the irradiance table (inclusive -1..=1).
const TABLE_POINTS: usize = 33;

/// Ground bounce: the preset carries no ground colour, so the ground
/// is the sky darkened by this factor in linear space. A derivation,
/// not a magic number: bare ground under a bright sky reflects an
/// order of magnitude less light upward than the sky sends down.
/// Documented here and in the spec (§7.10) so it is a decision.
/// `pub(crate)`: the procedural sky dome (`crate::sky`) derives its
/// below-horizon colour from the same factor, so the visible sky and
/// the GI light agree on the ground.
pub(crate) const GROUND_DARKEN: f32 = 0.12;

/// Sky-radiance scale (measured calibration): the preset sky colour is unit-scale sRGB (0-1), but the
/// pipeline is physical (EV100 exposure — see the measured sweep:
/// with this scale at 1.0, the ground disc reads 57 sRGB; at 20 it
/// reads 66, at 50 it reads 78, at 100 it reads 95, and the sphere
/// top/bottom contrast is 66/60, 78/63, 95/67 respectively). A real
/// sky is ~10^2 cd/m^2, so the authored unit-scale radiance is
/// multiplied by 50 to land in the pipeline's physical range at the
/// default `intensity = 1.0`. 50 is the balanced point of the sweep:
/// the directionality is unmistakable (sphere top 78 vs bottom 63)
/// and nothing clips (brightest pixel 113 sRGB). The user-facing
/// `[gi] intensity` stays a clean multiplier around that calibrated
/// default (2.0 = twice as bright, 0 = off).
const SKY_RADIANCE_SCALE: f32 = 50.0;

/// Sky radiance model: a smooth horizon blend between ground and sky
/// as a function of the direction's y-component only.
/// `t1 = smoothstep(-0.08, 0.25, y)` blends ground -> horizon (the
/// horizon band); `t2 = smoothstep(0.6, 0.85, y)` blends horizon ->
/// zenith (the overhead sky deepens). With `zenith == horizon` the
/// second blend is a no-op and this is exactly the loop-9 model, so
/// every loop-9 cubemap (and pin) is unchanged — the second blend only
/// starts above y = 0.6, where the first blend has already saturated
/// at the horizon. The procedural sky dome (`crate::sky`) samples this
/// same function for its texture, so the visible sky and the GI light
/// are one sky model, not two.
pub(crate) fn sky_radiance(
    dir_y: f32,
    zenith: [f32; 3],
    horizon: [f32; 3],
    ground: [f32; 3],
) -> [f32; 3] {
    let t1 = smoothstep(-0.08, 0.25, dir_y);
    let t2 = smoothstep(0.6, 0.85, dir_y);
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let low = ground[c] + (horizon[c] - ground[c]) * t1;
        out[c] = low + (zenith[c] - low) * t2;
    }
    out
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Fixed Fibonacci-sphere directions (deterministic: golden-angle
/// spiral, no RNG). Uniform over the sphere, so the integral below
/// is a plain mean times 4*pi.
fn fibonacci_sphere() -> [[f32; 3]; INTEGRATION_SAMPLES] {
    let mut dirs = [[0.0f32; 3]; INTEGRATION_SAMPLES];
    let golden_angle = std::f32::consts::PI * (3.0 - 5.0f32.sqrt());
    for (i, d) in dirs.iter_mut().enumerate() {
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / INTEGRATION_SAMPLES as f32;
        let r = (1.0 - y * y).max(0.0).sqrt();
        let theta = golden_angle * i as f32;
        *d = [r * theta.cos(), y, r * theta.sin()];
    }
    dirs
}

/// Irradiance table: E(n) for n.y on a 33-point grid, n taken in the
/// x-y plane (valid by Y-rotation symmetry: L depends only on y, so
/// E depends only on n.y). E(n) = 4*pi * mean_j(L(w_j) *
/// max(0, n.w_j)) over the Fibonacci samples.
fn irradiance_table(
    zenith: [f32; 3],
    horizon: [f32; 3],
    ground: [f32; 3],
) -> [[f32; 3]; TABLE_POINTS] {
    let samples = fibonacci_sphere();
    let mut table = [[0.0f32; 3]; TABLE_POINTS];
    for (i, e) in table.iter_mut().enumerate() {
        let ny = -1.0 + 2.0 * i as f32 / (TABLE_POINTS - 1) as f32;
        let nx = (1.0 - ny * ny).max(0.0).sqrt();
        let mut acc = [0.0f32; 3];
        for w in &samples {
            let cos = (nx * w[0] + ny * w[1]).max(0.0);
            if cos > 0.0 {
                let l = sky_radiance(w[1], zenith, horizon, ground);
                acc[0] += l[0] * cos;
                acc[1] += l[1] * cos;
                acc[2] += l[2] * cos;
            }
        }
        let scale = 4.0 * std::f32::consts::PI / INTEGRATION_SAMPLES as f32;
        *e = [acc[0] * scale, acc[1] * scale, acc[2] * scale];
    }
    table
}

/// Irradiance for a direction with the given y-component, linearly
/// interpolated on the table.
fn irradiance_at(dir_y: f32, table: &[[f32; 3]; TABLE_POINTS]) -> [f32; 3] {
    let x = ((dir_y.clamp(-1.0, 1.0) + 1.0) * 0.5) * (TABLE_POINTS - 1) as f32;
    let i = (x.floor() as usize).min(TABLE_POINTS - 2);
    let f = x - i as f32;
    let a = table[i];
    let b = table[i + 1];
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

/// y-component of the direction a cubemap texel points in. Face
/// order [+X, -X, +Y, -Y, +Z, -Z]; `row` 0 is the top of the face.
fn texel_dir_y(face: usize, row: u32) -> f32 {
    match face {
        2 => 1.0,  // +Y: straight up
        3 => -1.0, // -Y: straight down
        // Side faces: the top row is the sky side (Vulkan cubemap
        // convention, tc = -y), the bottom row the ground side.
        _ => 1.0 - 2.0 * (row as f32 + 0.5) / FACE_SIZE as f32,
    }
}

fn pack_f16(c: [f32; 3]) -> [u8; 8] {
    let mut out = [0u8; 8];
    for (i, v) in c.iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&half::f16::from_f32(*v).to_le_bytes());
    }
    out[6..8].copy_from_slice(&half::f16::from_f32(1.0).to_le_bytes());
    out
}

fn cubemap_image(data: Vec<u8>) -> Image {
    Image {
        texture_view_descriptor: Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::Cube),
            ..Default::default()
        }),
        ..Image::new(
            Extent3d {
                width: FACE_SIZE,
                height: FACE_SIZE,
                depth_or_array_layers: 6,
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba16Float,
            RenderAssetUsages::RENDER_WORLD,
        )
    }
}

/// Build the sky environment map for a scene: diffuse = convolved
/// irradiance, specular = raw sky radiance, both from the preset sky
/// colour (`sky_srgb`, sRGB bytes). `intensity` is Bevy's
/// `EnvironmentMapLight` scale (cd/m^2); the caller passes the
/// scene's `[gi] intensity`. The zenith is the sky colour itself (the
/// loop-9 flat sky); a scene with a `[sky]` table uses
/// [`sky_environment_map_gradient`] instead, so the GI light follows
/// the visible sky's gradient.
pub fn sky_environment_map(
    images: &mut bevy::asset::Assets<Image>,
    sky_srgb: [u8; 3],
    intensity: f32,
) -> EnvironmentMapLight {
    sky_environment_map_gradient(images, sky_srgb, sky_srgb, intensity)
}

/// Build the sky environment map from a two-colour sky (loop 10):
/// `zenith_srgb` is the overhead sky, `horizon_srgb` the horizon sky.
/// The ground is the horizon darkened by `GROUND_DARKEN`, as in
/// [`sky_environment_map`]. When the two colours are equal this is
/// exactly [`sky_environment_map`].
pub fn sky_environment_map_gradient(
    images: &mut bevy::asset::Assets<Image>,
    zenith_srgb: [u8; 3],
    horizon_srgb: [u8; 3],
    intensity: f32,
) -> EnvironmentMapLight {
    // LinearRgba fields are public; no trait import needed.
    let zenith_linear =
        bevy::color::Color::srgb_u8(zenith_srgb[0], zenith_srgb[1], zenith_srgb[2])
            .to_linear();
    let zenith = [
        zenith_linear.red,
        zenith_linear.green,
        zenith_linear.blue,
    ];
    let horizon_linear = bevy::color::Color::srgb_u8(
        horizon_srgb[0],
        horizon_srgb[1],
        horizon_srgb[2],
    )
    .to_linear();
    let horizon = [
        horizon_linear.red,
        horizon_linear.green,
        horizon_linear.blue,
    ];
    let ground = [
        horizon[0] * GROUND_DARKEN,
        horizon[1] * GROUND_DARKEN,
        horizon[2] * GROUND_DARKEN,
    ];
    let table = irradiance_table(zenith, horizon, ground);

    let mut diffuse_data = Vec::with_capacity((FACE_SIZE * FACE_SIZE * 6 * 8) as usize);
    let mut specular_data = Vec::with_capacity((FACE_SIZE * FACE_SIZE * 6 * 8) as usize);
    for face in 0..6 {
        for row in 0..FACE_SIZE {
            let dir_y = texel_dir_y(face, row);
            let e = irradiance_at(dir_y, &table);
            let l = sky_radiance(dir_y, zenith, horizon, ground);
            // Unit-scale authored radiance -> pipeline physical
            // range (see SKY_RADIANCE_SCALE).
            let e = [e[0] * SKY_RADIANCE_SCALE, e[1] * SKY_RADIANCE_SCALE, e[2] * SKY_RADIANCE_SCALE];
            let l = [l[0] * SKY_RADIANCE_SCALE, l[1] * SKY_RADIANCE_SCALE, l[2] * SKY_RADIANCE_SCALE];
            for _col in 0..FACE_SIZE {
                diffuse_data.extend_from_slice(&pack_f16(e));
                specular_data.extend_from_slice(&pack_f16(l));
            }
        }
    }

    let diffuse_map = images.add(cubemap_image(diffuse_data));
    let specular_map = images.add(cubemap_image(specular_data));
    EnvironmentMapLight {
        diffuse_map,
        specular_map,
        intensity,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irradiance_table_is_monotone_in_y() {
        // Up-facing irradiance (sky) must exceed down-facing (ground).
        let sky = [0.25, 0.61, 0.84];
        let ground = [sky[0] * GROUND_DARKEN, sky[1] * GROUND_DARKEN, sky[2] * GROUND_DARKEN];
        let table = irradiance_table(sky, sky, ground);
        for c in 0..3 {
            assert!(table[TABLE_POINTS - 1][c] > table[0][c]);
            for i in 1..TABLE_POINTS {
                assert!(table[i][c] >= table[i - 1][c] - 1e-6);
            }
        }
    }

    #[test]
    fn uniform_sky_gives_pi_times_radiance() {
        // For a uniform sky L0, E = pi * L0 in every direction.
        let sky = [0.5, 0.5, 0.5];
        let ground = sky;
        let table = irradiance_table(sky, sky, ground);
        let pi = std::f32::consts::PI;
        for e in table {
            for c in 0..3 {
                assert!((e[c] - pi * 0.5).abs() < 0.05, "E={e:?}");
            }
        }
    }

    #[test]
    fn zenith_equals_horizon_reproduces_loop9_model() {
        // The three-level model with zenith == horizon is exactly the
        // loop-9 two-level model at every y (the second blend only
        // starts where the first has saturated).
        let horizon = [0.25, 0.61, 0.84];
        let ground = [
            horizon[0] * GROUND_DARKEN,
            horizon[1] * GROUND_DARKEN,
            horizon[2] * GROUND_DARKEN,
        ];
        for i in 0..=100 {
            let y = -1.0 + 2.0 * i as f32 / 100.0;
            let three = sky_radiance(y, horizon, horizon, ground);
            let t = smoothstep(-0.08, 0.25, y);
            let two = [
                ground[0] + (horizon[0] - ground[0]) * t,
                ground[1] + (horizon[1] - ground[1]) * t,
                ground[2] + (horizon[2] - ground[2]) * t,
            ];
            for c in 0..3 {
                assert!((three[c] - two[c]).abs() < 1e-6, "y={y} c={c}");
            }
        }
    }

    #[test]
    fn gradient_zenith_is_darker_overhead() {
        // A darker zenith reads overhead: radiance at y = 1 is the
        // zenith, at y = 0.25 the horizon, below the horizon the ground.
        let zenith = [0.05, 0.15, 0.35];
        let horizon = [0.25, 0.61, 0.84];
        let ground = [
            horizon[0] * GROUND_DARKEN,
            horizon[1] * GROUND_DARKEN,
            horizon[2] * GROUND_DARKEN,
        ];
        // (Approximate: the blend is `low + (zenith - low) * t` in f32,
        // so the endpoint lands 1 ulp off the input — 0.049999997, not
        // 0.05. Exact equality would test float associativity, not the
        // model.)
        let up = sky_radiance(1.0, zenith, horizon, ground);
        for c in 0..3 {
            assert!((up[c] - zenith[c]).abs() < 1e-6, "up[{c}] {}", up[c]);
        }
        let mid = sky_radiance(0.25, zenith, horizon, ground);
        for c in 0..3 {
            assert!((mid[c] - horizon[c]).abs() < 1e-6, "mid[{c}] {}", mid[c]);
        }
        let down = sky_radiance(-1.0, zenith, horizon, ground);
        for c in 0..3 {
            assert!((down[c] - ground[c]).abs() < 1e-6, "down[{c}] {}", down[c]);
        }
    }
}
