//! Seeded density noise for the `[volumetrics]` fog volume:
//! `[volumetrics.density_noise]`.
//!
//! Bevy's `FogVolume::density_texture` is a 3D texture whose R channel
//! multiplies `density_factor` at every raymarch step, sampled at the
//! step's position in the volume's own UVW box ([0, 1]^3) plus
//! `density_texture_offset`. This module bakes that texture on the CPU
//! from a periodic fBm value-noise field (so a `Repeat` sampler tiles
//! it seamlessly) and scrolls the offset with the frame index.
//!
//! Determinism: every lattice value is a SplitMix64 hash of (seed,
//! octave, wrapped lattice coordinate) — integer math, no RNG state,
//! no wall clock — and the offset at frame `f` is
//! `fract(scroll * f * den / num)` (the scene's `fps`, default 24 / 1)
//! computed in f64, a pure function of `f`.
//! Each octave doubles the lattice frequency (lacunarity 2, fixed so
//! every octave stays periodic over the texture).

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::FogVolume;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use serde::Deserialize;

use crate::headless::FrameTick;
use crate::scene_file::FlexF32;

/// `[volumetrics.density_noise]`. Unknown keys are hard errors.
#[derive(Deserialize, Clone, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DensityNoiseDto {
    /// Noise seed. Default 0.
    #[serde(default)]
    pub seed: Option<u64>,
    /// Texture edge in texels (resolution^3 texels), 8..=128. Default 32.
    #[serde(default)]
    pub resolution: Option<u32>,
    /// Lattice cells across the texture edge for octave 0,
    /// 1..=resolution. Default 4.
    #[serde(default)]
    pub frequency: Option<u32>,
    /// fBm octaves, 1..=6. Default 3.
    #[serde(default)]
    pub octaves: Option<u32>,
    /// Amplitude multiplier per octave, (0, 1]. Default 0.5.
    #[serde(default)]
    pub persistence: Option<FlexF32>,
    /// Contrast around 0.5 (> 0): n' = clamp((n - 0.5) * c + 0.5). Default 1.
    #[serde(default)]
    pub contrast: Option<FlexF32>,
    /// How much the noise modulates density, 0..=1:
    /// texel = 1 - amount + amount * n'. Default 1.
    #[serde(default)]
    pub amount: Option<FlexF32>,
    /// Scroll velocity of the texture in volume-UVW units per second
    /// [u, v, w] (1.0 = one whole box per second). Default [0, 0, 0].
    #[serde(default)]
    pub scroll: Option<[FlexF32; 3]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DensityNoise {
    pub seed: u64,
    pub resolution: u32,
    pub frequency: u32,
    pub octaves: u32,
    pub persistence: f32,
    pub contrast: f32,
    pub amount: f32,
    pub scroll: [f32; 3],
}

pub fn resolve(source: &str, d: &DensityNoiseDto) -> Result<DensityNoise, String> {
    let err = |m: String| Err(format!("{source}: [volumetrics.density_noise] {m}"));
    let resolution = d.resolution.unwrap_or(32);
    if !(8..=128).contains(&resolution) {
        return err(format!("resolution must be 8..=128, got {resolution}"));
    }
    let frequency = d.frequency.unwrap_or(4);
    if frequency == 0 || frequency > resolution {
        return err(format!(
            "frequency must be 1..=resolution ({resolution}), got {frequency}"
        ));
    }
    let octaves = d.octaves.unwrap_or(3);
    if !(1..=6).contains(&octaves) {
        return err(format!("octaves must be 1..=6, got {octaves}"));
    }
    if frequency << (octaves - 1) > resolution {
        return err(format!(
            "frequency {frequency} with {octaves} octaves reaches {} lattice cells, more than resolution {resolution} texels (the top octave would alias) — lower frequency/octaves or raise resolution",
            frequency << (octaves - 1)
        ));
    }
    let persistence = d.persistence.map(|v| v.0).unwrap_or(0.5);
    if !persistence.is_finite() || persistence <= 0.0 || persistence > 1.0 {
        return err(format!("persistence must be in (0, 1], got {persistence}"));
    }
    if octaves == 1 && d.persistence.is_some() {
        return err("persistence has no effect with octaves = 1 — remove it".into());
    }
    let contrast = d.contrast.map(|v| v.0).unwrap_or(1.0);
    if !contrast.is_finite() || contrast <= 0.0 {
        return err(format!("contrast must be finite and > 0, got {contrast}"));
    }
    let amount = d.amount.map(|v| v.0).unwrap_or(1.0);
    if !amount.is_finite() || !(0.0..=1.0).contains(&amount) || amount == 0.0 {
        return err(format!(
            "amount must be in (0, 1] (0 would make the texture a no-op — remove the table instead), got {amount}"
        ));
    }
    let scroll = d.scroll.map(|s| [s[0].0, s[1].0, s[2].0]).unwrap_or([0.0; 3]);
    if scroll.iter().any(|s| !s.is_finite()) {
        return err(format!("scroll must be finite, got {scroll:?}"));
    }
    Ok(DensityNoise {
        seed: d.seed.unwrap_or(0),
        resolution,
        frequency,
        octaves,
        persistence,
        contrast,
        amount,
        scroll,
    })
}

pub(crate) fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Lattice value in [0, 1] at wrapped integer coordinates.
fn lattice(seed: u64, octave: u32, x: u32, y: u32, z: u32) -> f32 {
    let k = mix64(seed ^ mix64(((octave as u64) << 48) ^ ((x as u64) << 32) ^ ((y as u64) << 16) ^ z as u64));
    (k >> 40) as f32 / ((1u64 << 24) - 1) as f32
}

pub(crate) fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Periodic value noise at texel-centre coordinate `p` (in [0, 1)),
/// `period` cells across.
fn value_noise(seed: u64, octave: u32, period: u32, p: [f32; 3]) -> f32 {
    let mut i = [0u32; 3];
    let mut f = [0f32; 3];
    for a in 0..3 {
        let x = p[a] * period as f32;
        let fl = x.floor();
        i[a] = (fl as i64).rem_euclid(period as i64) as u32;
        f[a] = smooth(x - fl);
    }
    let n = |dx: u32, dy: u32, dz: u32| {
        lattice(seed, octave, (i[0] + dx) % period, (i[1] + dy) % period, (i[2] + dz) % period)
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let x00 = lerp(n(0, 0, 0), n(1, 0, 0), f[0]);
    let x10 = lerp(n(0, 1, 0), n(1, 1, 0), f[0]);
    let x01 = lerp(n(0, 0, 1), n(1, 0, 1), f[0]);
    let x11 = lerp(n(0, 1, 1), n(1, 1, 1), f[0]);
    lerp(lerp(x00, x10, f[1]), lerp(x01, x11, f[1]), f[2])
}

/// 1D value-noise fBm in [-1, 1] at `x` lattice cells (the track
/// noise layer, `[[track]] noise_*`): the 1D sibling of
/// [`value_noise`] — the same SplitMix64 lattice hash ([`mix64`]),
/// the same smoothstep fade ([`smooth`]), octaves at lacunarity 2 and
/// persistence 0.5, normalised by the summed amplitudes. Unbounded
/// (not periodic): the lattice cell is `floor(x * 2^octave)` as an
/// integer, so the value at any `x` is a pure function of
/// `(seed, component, x, octaves)` — no state, no frame order.
/// `component` decorrelates the axes of a vector track.
pub(crate) fn value_noise_1d_fbm(seed: u64, component: u32, x: f64, octaves: u32) -> f32 {
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    let mut amp = 1.0f32;
    for o in 0..octaves {
        let xo = x * (1u64 << o) as f64;
        let cell = xo.floor();
        let t = smooth((xo - cell) as f32);
        let c = cell as i64 as u64;
        let h = |c: u64| -> f32 {
            let k = mix64(mix64(mix64(seed ^ mix64(c)) ^ o as u64) ^ component as u64);
            (k >> 40) as f32 / ((1u64 << 24) - 1) as f32 * 2.0 - 1.0
        };
        let (a, b) = (h(c), h(c.wrapping_add(1)));
        sum += amp * (a + (b - a) * t);
        norm += amp;
        amp *= 0.5;
    }
    sum / norm
}

/// The texel bytes (R8, x fastest, then y, then z).
pub fn bake(n: &DensityNoise) -> Vec<u8> {
    let r = n.resolution;
    let mut out = Vec::with_capacity((r * r * r) as usize);
    let norm: f32 = (0..n.octaves).map(|o| n.persistence.powi(o as i32)).sum();
    for z in 0..r {
        for y in 0..r {
            for x in 0..r {
                let p = [
                    (x as f32 + 0.5) / r as f32,
                    (y as f32 + 0.5) / r as f32,
                    (z as f32 + 0.5) / r as f32,
                ];
                let mut v = 0.0;
                let mut amp = 1.0;
                for o in 0..n.octaves {
                    v += amp * value_noise(n.seed, o, n.frequency << o, p);
                    amp *= n.persistence;
                }
                let v = ((v / norm - 0.5) * n.contrast + 0.5).clamp(0.0, 1.0);
                let t = 1.0 - n.amount + n.amount * v;
                out.push((t * 255.0).round() as u8);
            }
        }
    }
    out
}

/// The repeat-sampled, linearly filtered 3D density texture.
pub fn build_image(n: &DensityNoise) -> Image {
    let r = n.resolution;
    let mut image = Image::new(
        Extent3d { width: r, height: r, depth_or_array_layers: r },
        TextureDimension::D3,
        bake(n),
        TextureFormat::R8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        address_mode_w: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..Default::default()
    });
    image
}

/// Texture offset at `frame`: `fract(scroll * seconds(frame))` per
/// axis, seconds = `frame * den / num` at the scene's `fps` (`frame /
/// 24` at the default, bit for bit).
pub fn offset_at(scroll: [f32; 3], frame: u64, fps: crate::scene_file::Fps) -> Vec3 {
    let t = fps.secs_f64(frame as f64);
    let w = |s: f32| ((s as f64 * t).rem_euclid(1.0)) as f32;
    Vec3::new(w(scroll[0]), w(scroll[1]), w(scroll[2]))
}

/// On the `FogVolume` entity when its noise scrolls.
#[derive(Component, Clone, Copy)]
pub struct DensityScroll(pub [f32; 3]);

/// Per-frame: set every scrolling volume's texture offset from the
/// frame index (never accumulated, so any frame renders alone).
pub fn scroll_density(
    tick: Res<FrameTick>,
    fps: Option<Res<crate::scene_file::SceneFps>>,
    mut q: Query<(&mut FogVolume, &DensityScroll)>,
) {
    let fps = crate::scene_file::fps_of(fps.as_deref());
    for (mut vol, s) in &mut q {
        let o = offset_at(s.0, tick.0 as u64, fps);
        if vol.density_texture_offset != o {
            vol.density_texture_offset = o;
        }
    }
}

pub fn describe(n: &DensityNoise) -> serde_json::Value {
    serde_json::json!({
        "seed": n.seed,
        "resolution": n.resolution,
        "frequency": n.frequency,
        "octaves": n.octaves,
        "persistence": n.persistence,
        "contrast": n.contrast,
        "amount": n.amount,
        "scroll": n.scroll,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(src: &str) -> Result<DensityNoise, String> {
        resolve("t", &toml::from_str::<DensityNoiseDto>(src).unwrap())
    }

    #[test]
    fn bake_is_seeded_periodic_and_in_range() {
        let n = noise("seed = 3\nresolution = 16\nfrequency = 2\noctaves = 2").unwrap();
        let a = bake(&n);
        assert_eq!(a, bake(&n));
        assert_eq!(a.len(), 16 * 16 * 16);
        let b = bake(&noise("seed = 4\nresolution = 16\nfrequency = 2\noctaves = 2").unwrap());
        assert_ne!(a, b);
        // Periodic: the lattice wraps, so sampling one period further
        // gives the same value.
        let v0 = value_noise(3, 0, 4, [0.1, 0.2, 0.3]);
        let v1 = value_noise(3, 0, 4, [1.1, 1.2, 1.3]);
        assert!((v0 - v1).abs() < 1e-5);
        assert!(a.iter().any(|&t| t < 100) && a.iter().any(|&t| t > 150));
    }

    #[test]
    fn amount_lifts_the_floor() {
        let n = noise("resolution = 8\nfrequency = 2\namount = 0.25").unwrap();
        assert!(bake(&n).iter().all(|&t| t >= 191));
    }

    #[test]
    fn offset_is_a_pure_function_of_the_frame() {
        let o = offset_at([0.5, -0.25, 0.0], 36, Default::default());
        assert!((o.x - 0.75).abs() < 1e-6 && (o.y - 0.625).abs() < 1e-6 && o.z == 0.0);
        assert_eq!(offset_at([0.5, 0.0, 0.0], 48, Default::default()).x, 0.0);
    }

    #[test]
    fn validation() {
        for bad in [
            "resolution = 4",
            "frequency = 0",
            "frequency = 40",
            "octaves = 7",
            "frequency = 20\noctaves = 2",
            "persistence = 0",
            "octaves = 1\npersistence = 0.5",
            "contrast = 0",
            "amount = 0",
            "scroll = [1, 0, nan]",
        ] {
            assert!(
                toml::from_str::<DensityNoiseDto>(bad).map_or(true, |d| resolve("t", &d).is_err()),
                "{bad}"
            );
        }
        assert!(toml::from_str::<DensityNoiseDto>("speed = 1").is_err());
    }

    #[test]
    fn volumetric_point_light_scene_rules() {
        let head = "name = \"t\"\nstyle = \"pbr\"\nduration_frames = 1\nwidth = 64\nheight = 36\n";
        let light = "[[light]]\nkind = \"point\"\nposition = [0, 1, 0]\nintensity = 100\nvolumetric = true\n";
        let parse = |body: &str| crate::scene_file::parse_scene_text(&format!("{head}{body}"), "t.toml");
        let ok = parse(&format!("[volumetrics]\n[volumetrics.density_noise]\nseed = 2\nscroll = [0.1, 0, 0]\n{light}")).unwrap();
        assert!(ok.lights[0].volumetric);
        let v = ok.volumetrics.unwrap();
        assert_eq!(v.density_noise.unwrap().scroll, [0.1, 0.0, 0.0]);
        // A volumetric point light with no table, and the asymmetry
        // knob with no volumetric directional light, are hard errors.
        assert!(parse(light).unwrap_err().contains("no [volumetrics] table"));
        assert!(parse(&format!("[volumetrics]\nscattering_asymmetry = 0.3\n{light}"))
            .unwrap_err()
            .contains("scattering_asymmetry"));
        assert!(parse(&format!("[volumetrics]\n[volumetrics.density_noise]\nfrequncy = 2\n{light}")).is_err());
    }
}
