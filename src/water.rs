//! Water surface, loop 10 (Engineer C).
//!
//! A `[water]` scene table places one water surface: a subdivided plane
//! whose vertices are displaced every frame by CPU Gerstner waves, with a
//! `StandardMaterial` using Bevy's screen-space specular transmission
//! (ior 1.33) for refraction and the PBR specular term (+ the `[gi]` sky
//! env map when the scene has one) for reflection.
//!
//! Why CPU displacement, not a custom shader: only `StandardMaterial`
//! materials whose `specular_transmission > 0` are routed to Bevy's
//! `Transmissive3d` pass and get the `view_transmission_texture` binding
//! (`bevy_pbr/src/material.rs:1749`, `render/mesh.rs:869`) — a custom
//! water material would have to re-implement the whole transmission
//! plumbing to refract the scene behind the surface. CPU displacement
//! reuses the verified path: the waves move the geometry (and its
//! normals, which is what the refraction offset is computed from), and
//! Bevy's own shader does the rest.
//!
//! Why Gerstner (not plain sine heightfield): horizontal crest
//! displacement gives the sharp-crest / flat-trough profile real water
//! has, and the analytic normals are exact (unit-tested against finite
//! differences below). Three fixed components: the primary along
//! `wave_direction`, two secondaries at +40° / -55° with 0.5x / 0.25x
//! amplitude and 0.55x / 0.35x wavelength (fixed phases 1.7 / 3.1) —
//! the TOML knobs scale the whole set, they do not re-author it.
//!
//! Determinism: the surface is a pure function of (vertex, frame
//! index). `update_water` reads the same `FrameTick` resource
//! `apply_timeline` reads (`t = tick / 60`), so saved frame N shows
//! wave time N/60 s. No wall clock, no RNG, no temporal state. The
//! mesh asset is rewritten each `Update` (identical values during
//! pre-roll, while the tick is frozen) and re-extracted by the render
//! world through the standard changed-asset path. The water entity
//! carries `NoFrustumCulling`: Bevy does not update an entity's `Aabb`
//! component when its mesh is mutated (`Mesh::try_insert_attribute`
//! docs), so the flat-plane AABB would go stale as the waves move —
//! the water is the scene's ground-like surface and is always meant to
//! be rendered, so culling it is never correct anyway.
//!
//! Honest limits (see the spec): reflection is the PBR specular term
//! (sun glint + env-map sky), NOT a planar mirror pass — Bevy ships no
//! planar-reflection component, and a second-camera re-render per frame
//! is out of scope for one round. The surface is one-sided (viewed from
//! above); transmissive objects do not refract each other (Bevy's
//! `steps = 1` transmission texture is copied once before the whole
//! transmissive phase).

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};

use crate::headless::FrameTick;

/// Total Gerstner steepness across the three components (GPU Gems
/// convention: per-wave `Q_i = Q / (k_i * A_i * N)`). 0.35 gives
/// visibly sharp crests without looping the grid over itself; it is a
/// fixed design constant, not a knob — a steepness knob that could
/// self-intersect the mesh would be a footgun, not a look.
const TOTAL_STEEPNESS: f32 = 0.35;

/// Frames per second of the engine's frame clock: wave time is
/// `tick / 60`, matching the timeline's seconds-per-frame.
const FRAMES_PER_SECOND: f32 = 60.0;

/// Resolved `[water]` settings (loop 10): the scene's water surface.
/// `None` on `ParsedScene` = no `[water]` table, or `enabled = false`:
/// no mesh spawns, no `WaterState`, no `ScreenSpaceTransmission` from
/// water — the pre-loop-10 pipeline, bit-identical.
#[derive(Clone, Debug)]
pub struct WaterSettings {
    /// Water surface centre [x, y, z] in world space. Default [0, 0, 0].
    pub center: [f32; 3],
    /// Water surface size [x, z] in metres. Default [20, 20].
    pub size: [f32; 2],
    /// Grid subdivisions per side (segments + 1 vertices per side).
    /// Default 64. Range 8..=128 in the scene file.
    pub segments: u32,
    /// Deep-water color, sRGB. Tints the transmitted light (the base
    /// color modulates transmission) and the attenuation. Default
    /// [10, 60, 74] (dark teal).
    pub color: [u8; 3],
    /// `StandardMaterial::perceptual_roughness`. Default 0.08: sharp
    /// sun glint, near-mirror sky reflection at grazing angles.
    pub roughness: f32,
    /// `StandardMaterial::specular_transmission`. Default 1.0: all
    /// light is transmitted (refracted), none diffusely reflected.
    pub transmission: f32,
    /// `StandardMaterial::thickness` in metres. Default 0.6: the
    /// refracted ray is propagated through this thickness (thick-lens
    /// distortion) and the attenuation below applies over it.
    pub thickness: f32,
    /// `StandardMaterial::ior`. Default 1.33 (water's physical value).
    pub ior: f32,
    /// `StandardMaterial::attenuation_color`, sRGB. Default = the
    /// water color: transmitted light is tinted toward it.
    pub attenuation_color: [u8; 3],
    /// `StandardMaterial::attenuation_distance` in metres. `None` =
    /// Bevy's default (infinity — no absorption). Default `Some(2.0)`:
    /// mild tinting over the 0.6 m thickness.
    pub attenuation_distance: Option<f32>,
    /// Primary wave amplitude in metres. Default 0.12.
    pub wave_amplitude: f32,
    /// Primary wavelength in metres. Default 2.5.
    pub wave_length: f32,
    /// Wave phase speed in metres per second (same for all three
    /// components — non-dispersive, stylized). Default 1.2.
    pub wave_speed: f32,
    /// Primary wave travel direction [x, z] (normalized at resolve).
    /// Default [1.0, 0.3].
    pub wave_direction: [f32; 2],
}

impl Default for WaterSettings {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0, 0.0],
            size: [20.0, 20.0],
            segments: 64,
            color: [10, 60, 74],
            roughness: 0.08,
            transmission: 1.0,
            thickness: 0.6,
            ior: 1.33,
            attenuation_color: [10, 60, 74],
            attenuation_distance: Some(2.0),
            wave_amplitude: 0.12,
            wave_length: 2.5,
            wave_speed: 1.2,
            wave_direction: [1.0, 0.3],
        }
    }
}

impl WaterSettings {
    /// The water's `StandardMaterial`: transmission 1.0 (refraction),
    /// ior 1.33, low roughness (sharp glint), no metallic. Built from
    /// the resolved settings — one place, so the spawn site cannot
    /// drift from the defaults.
    pub fn standard_material(&self) -> StandardMaterial {
        StandardMaterial {
            base_color: Color::srgb_u8(self.color[0], self.color[1], self.color[2]),
            perceptual_roughness: self.roughness,
            metallic: 0.0,
            specular_transmission: self.transmission,
            thickness: self.thickness,
            ior: self.ior,
            attenuation_color: Color::srgb_u8(
                self.attenuation_color[0],
                self.attenuation_color[1],
                self.attenuation_color[2],
            ),
            attenuation_distance: self.attenuation_distance.unwrap_or(f32::INFINITY),
            ..default()
        }
    }
}

/// One Gerstner wave component: a directional wave with horizontal
/// crest displacement. `steepness` is this component's `Q_i` (see
/// `TOTAL_STEEPNESS`); `omega = k * phase_speed`.
#[derive(Clone, Copy, Debug)]
pub struct Wave {
    /// Unit travel direction [x, z].
    pub dir: [f32; 2],
    /// Amplitude in metres.
    pub amplitude: f32,
    /// Wave number 2*pi / wavelength.
    pub k: f32,
    /// Angular frequency, rad/s.
    pub omega: f32,
    /// Fixed phase offset, rad.
    pub phase: f32,
    /// Steepness Q_i (0..=1 after clamping).
    pub steepness: f32,
}

/// The three wave components for a settings set. Fixed structure:
/// primary along `wave_direction`, secondaries at +40° / -55° with
/// 0.5x / 0.25x amplitude, 0.55x / 0.35x wavelength, phases 1.7 / 3.1.
/// Pure function of the settings — same settings, same waves.
pub fn wave_components(settings: &WaterSettings) -> [Wave; 3] {
    let base = normalize2(settings.wave_direction);
    let specs: [([f32; 2], f32, f32, f32); 3] = [
        (base, 1.0, 1.0, 0.0),
        (rotate2(base, 40.0f32.to_radians()), 0.5, 0.55, 1.7),
        (rotate2(base, (-55.0f32).to_radians()), 0.25, 0.35, 3.1),
    ];
    let mut waves = [Wave {
        dir: [1.0, 0.0],
        amplitude: 0.0,
        k: 1.0,
        omega: 0.0,
        phase: 0.0,
        steepness: 0.0,
    }; 3];
    for (i, (dir, amp_scale, len_scale, phase)) in specs.iter().enumerate() {
        let amplitude = settings.wave_amplitude * amp_scale;
        let wavelength = settings.wave_length * len_scale;
        let k = 2.0 * std::f32::consts::PI / wavelength;
        // GPU Gems: Q_i = Q / (k_i * A_i * N). Clamped to [0, 1]:
        // a tiny amplitude would otherwise push Q_i past 1 and loop
        // the crests over themselves.
        let steepness = if amplitude > 0.0 && k > 0.0 {
            (TOTAL_STEEPNESS / (k * amplitude * 3.0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        waves[i] = Wave {
            dir: *dir,
            amplitude,
            k,
            omega: k * settings.wave_speed,
            phase: *phase,
            steepness,
        };
    }
    waves
}

/// Normalize a 2D direction; the zero vector (or non-finite input)
/// falls back to +X — the scene loader rejects those before this is
/// ever called, so this is a backstop, not a user-input path.
fn normalize2(d: [f32; 2]) -> [f32; 2] {
    let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
    if len.is_finite() && len > 0.0 {
        [d[0] / len, d[1] / len]
    } else {
        [1.0, 0.0]
    }
}

/// Rotate a 2D direction by `angle` radians (counter-clockwise in the
/// XZ plane, seen from above).
fn rotate2(d: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.sin_cos();
    [d[0] * c - d[1] * s, d[0] * s + d[1] * c]
}

/// Gerstner displacement + analytic normal at flat-grid point (`x`,
/// `z`) and wave time `t` (seconds). Returns the displaced position
/// (relative to the flat grid point — add the water centre at the
/// spawn site) and the unit surface normal.
///
/// Per wave: `theta = k * (D . p) - omega * t + phase`, and
///   `P = (x + sum Q_i A_i D_x cos theta, sum A_i sin theta,
///          z + sum Q_i A_i D_z cos theta)`.
/// The partials are
///   `dP/dx = (1 - sum Q_i A_i k_i D_x^2 sin theta,
///              sum A_i k_i D_x cos theta,
///              -sum Q_i A_i k_i D_x D_z sin theta)`
///   `dP/dz = (-sum Q_i A_i k_i D_x D_z sin theta,
///              sum A_i k_i D_z cos theta,
///              1 - sum Q_i A_i k_i D_z^2 sin theta)`
/// and the normal is `normalize(cross(dP/dz, dP/dx))` (that order
/// gives +Y on flat water: dP/dz=(0,0,1), dP/dx=(1,0,0),
/// cross = (0,1,0)).
pub fn displace(x: f32, z: f32, t: f32, waves: &[Wave; 3]) -> (Vec3, Vec3) {
    let mut px = x;
    let mut py = 0.0f32;
    let mut pz = z;
    // Accumulators for the two partials (x-component, y, z each).
    let mut ddx = [1.0f32, 0.0, 0.0];
    let mut ddz = [0.0f32, 0.0, 1.0];
    for w in waves {
        let theta = w.k * (w.dir[0] * x + w.dir[1] * z) - w.omega * t + w.phase;
        let (sin, cos) = theta.sin_cos();
        let qa = w.steepness * w.amplitude;
        px += qa * w.dir[0] * cos;
        py += w.amplitude * sin;
        pz += qa * w.dir[1] * cos;
        let ak = w.amplitude * w.k;
        let qak = qa * w.k;
        ddx[0] -= qak * w.dir[0] * w.dir[0] * sin;
        ddx[1] += ak * w.dir[0] * cos;
        ddx[2] -= qak * w.dir[0] * w.dir[1] * sin;
        ddz[0] -= qak * w.dir[0] * w.dir[1] * sin;
        ddz[1] += ak * w.dir[1] * cos;
        ddz[2] -= qak * w.dir[1] * w.dir[1] * sin;
    }
    let ddx = Vec3::new(ddx[0], ddx[1], ddx[2]);
    let ddz = Vec3::new(ddz[0], ddz[1], ddz[2]);
    let normal = ddz.cross(ddx).normalize_or_zero();
    // Degenerate case (amplitudes that cancel the partials — only at
    // absurd steepness): fall back to up rather than a zero normal.
    let normal = if normal == Vec3::ZERO {
        Vec3::Y
    } else {
        normal
    };
    (Vec3::new(px, py, pz), normal)
}

/// Build the flat water grid mesh: (`segments` + 1)^2 vertices in the
/// XZ plane at y = 0, centred on the origin (the spawn transform adds
/// `center`), with positions, +Y normals, UVs, and indices wound so
/// the front face points up (CCW from above). Returns the mesh and the
/// flat (x, z) coordinates per vertex, in vertex order — the update
/// system displaces from those, never from the mesh's current
/// positions, so a missed frame cannot accumulate drift.
pub fn build_water_mesh(segments: u32, size: [f32; 2]) -> (Mesh, Vec<[f32; 2]>) {
    let n = segments as usize + 1;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(n * n);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(n * n);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(n * n);
    let mut flat: Vec<[f32; 2]> = Vec::with_capacity(n * n);
    for iz in 0..n {
        for ix in 0..n {
            let fx = ix as f32 / segments as f32;
            let fz = iz as f32 / segments as f32;
            let x = (fx - 0.5) * size[0];
            let z = (fz - 0.5) * size[1];
            positions.push([x, 0.0, z]);
            normals.push([0.0, 1.0, 0.0]);
            uvs.push([fx, fz]);
            flat.push([x, z]);
        }
    }
    // Quad (ix, iz): A=(ix,iz), B=(ix+1,iz), C=(ix,iz+1), D=(ix+1,iz+1).
    // Triangles (A, D, B) and (A, C, D): cross(AB, AD) is -Y, so the
    // reversed order is what faces up (verified by the unit test).
    let mut indices: Vec<u32> = Vec::with_capacity(segments as usize * segments as usize * 6);
    for iz in 0..segments as usize {
        for ix in 0..segments as usize {
            let a = (iz * n + ix) as u32;
            let b = (iz * n + ix + 1) as u32;
            let c = ((iz + 1) * n + ix) as u32;
            let d = ((iz + 1) * n + ix + 1) as u32;
            indices.extend_from_slice(&[a, d, b, a, c, d]);
        }
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    (mesh, flat)
}

/// Live water state: the mesh to displace, the flat grid it is
/// displaced from, and the resolved wave components. Inserted as a
/// resource in `setup_scene_file` when the scene has `[water]`; absent
/// otherwise, so `update_water` is a no-op on every other scene.
#[derive(Resource)]
pub struct WaterState {
    pub mesh: Handle<Mesh>,
    pub flat: Vec<[f32; 2]>,
    pub waves: [Wave; 3],
}

/// Per-frame water update: rewrite the mesh's positions + normals from
/// the Gerstner waves at wave time `tick / 60`. Runs in `Update` for
/// scene-file renders (registered in `headless::run_unified`); a no-op
/// when the scene has no water (no `WaterState` resource) or the mesh
/// asset is gone. The displacement is recomputed from the flat grid
/// every frame, so it is a pure function of the frame index — a
/// re-render of the same frame reproduces the same vertices exactly.
pub fn update_water(
    mut meshes: ResMut<Assets<Mesh>>,
    tick: Res<FrameTick>,
    state: Option<ResMut<WaterState>>,
) {
    let Some(state) = state else {
        return;
    };
    let Some(mut mesh) = meshes.get_mut(&state.mesh) else {
        return;
    };
    let t = tick.0 as f32 / FRAMES_PER_SECOND;
    let n = state.flat.len();
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(n);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(n);
    for &[x, z] in &state.flat {
        let (pos, nrm) = displace(x, z, t, &state.waves);
        positions.push([pos.x, pos.y, pos.z]);
        normals.push([nrm.x, nrm.y, nrm.z]);
    }
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn flat_water_is_flat_and_up() {
        // Zero amplitude: no displacement, normal exactly +Y, at any t.
        let mut settings = WaterSettings::default();
        settings.wave_amplitude = 0.0;
        let waves = wave_components(&settings);
        for (x, z) in [(0.0, 0.0), (3.5, -2.0), (-9.9, 9.9)] {
            for t in [0.0, 1.0, 123.456] {
                let (pos, nrm) = displace(x, z, t, &waves);
                assert_eq!(pos, Vec3::new(x, 0.0, z));
                assert_eq!(nrm, Vec3::Y);
            }
        }
    }

    #[test]
    fn analytic_normal_matches_finite_difference() {
        // The analytic Gerstner normal must agree with a central
        // difference of the displaced height — else the lighting and
        // the refraction offset are computed from a wrong normal.
        let settings = WaterSettings::default();
        let waves = wave_components(&settings);
        let eps = 0.01;
        for (x, z, t) in [
            (0.0, 0.0, 0.0),
            (1.3, -0.7, 0.5),
            (-4.2, 3.1, 2.75),
            (7.7, 7.7, 11.0),
        ] {
            let (_, nrm) = displace(x, z, t, &waves);
            // Height function: displace and read y (the horizontal
            // shift is second-order at this steepness, so the
            // heightfield gradient is the right comparison).
            let h = |xx: f32, zz: f32| displace(xx, zz, t, &waves).0.y;
            let gx = (h(x + eps, z) - h(x - eps, z)) / (2.0 * eps);
            let gz = (h(x, z + eps) - h(x, z - eps)) / (2.0 * eps);
            let fd = Vec3::new(-gx, 1.0, -gz).normalize();
            assert!(
                (nrm - fd).length() < 0.05,
                "analytic {nrm:?} vs finite-difference {fd:?} at ({x}, {z}, t={t})"
            );
            assert!(approx(nrm.length(), 1.0, 1e-5));
        }
    }

    #[test]
    fn displacement_is_deterministic_and_moves_with_time() {
        let settings = WaterSettings::default();
        let waves = wave_components(&settings);
        let (a, _) = displace(1.0, 2.0, 3.0, &waves);
        let (b, _) = displace(1.0, 2.0, 3.0, &waves);
        assert_eq!(a, b);
        // Same point, different times: the surface moves (waves are
        // not frozen), and the motion is bounded by the amplitudes.
        let (c, _) = displace(1.0, 2.0, 3.5, &waves);
        assert_ne!(a, c);
        let total_amp: f32 = waves.iter().map(|w| w.amplitude).sum();
        assert!((a.y).abs() <= total_amp + 1e-5);
        assert!((c.y).abs() <= total_amp + 1e-5);
    }

    #[test]
    fn grid_winding_faces_up() {
        // Every triangle's geometric normal must be +Y: the winding
        // is what the GPU culls on, so a flipped winding would make
        // the water invisible from above.
        let (mesh, _) = build_water_mesh(4, [4.0, 4.0]);
        let positions: Vec<[f32; 3]> = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .expect("positions")
            .as_float3()
            .expect("float3 positions")
            .to_vec();
        let indices: Vec<u32> = match mesh.indices().expect("indices") {
            Indices::U32(v) => v.clone(),
            Indices::U16(v) => v.iter().map(|&i| i as u32).collect(),
        };
        assert_eq!(indices.len(), 4 * 4 * 6);
        for tri in indices.chunks_exact(3) {
            let a = Vec3::from_array(positions[tri[0] as usize]);
            let b = Vec3::from_array(positions[tri[1] as usize]);
            let c = Vec3::from_array(positions[tri[2] as usize]);
            let n = (b - a).cross(c - a);
            assert!(n.y > 0.0, "triangle {tri:?} faces down: {n:?}");
            assert!(approx(n.x, 0.0, 1e-6) && approx(n.z, 0.0, 1e-6));
        }
        // Vertex count and flat-extent sanity (min/max from the
        // positions themselves — `Mesh::compute_aabb` is not public
        // in Bevy 0.20, and the entity's AABB is moot anyway: the
        // water spawns with `NoFrustumCulling`).
        assert_eq!(positions.len(), 25);
        let min_x = positions.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let max_x = positions.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
        let min_z = positions.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
        let max_z = positions.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
        assert_eq!((min_x, max_x, min_z, max_z), (-2.0, 2.0, -2.0, 2.0));
        assert!(positions.iter().all(|p| p[1] == 0.0));
    }

    #[test]
    fn wave_components_follow_the_knobs() {
        let mut settings = WaterSettings::default();
        settings.wave_amplitude = 0.2;
        settings.wave_length = 4.0;
        settings.wave_speed = 2.0;
        let waves = wave_components(&settings);
        // Primary: amplitude and wavelength as authored, omega = k*c.
        assert!(approx(waves[0].amplitude, 0.2, 1e-6));
        assert!(approx(
            waves[0].k,
            2.0 * std::f32::consts::PI / 4.0,
            1e-6
        ));
        assert!(approx(waves[0].omega, waves[0].k * 2.0, 1e-6));
        // Secondaries scale as documented.
        assert!(approx(waves[1].amplitude, 0.1, 1e-6));
        assert!(approx(waves[2].amplitude, 0.05, 1e-6));
        // Steepness never exceeds 1 (no looped crests).
        assert!(waves.iter().all(|w| (0.0..=1.0).contains(&w.steepness)));
        // Direction is normalized.
        let d = waves[0].dir;
        assert!(approx((d[0] * d[0] + d[1] * d[1]).sqrt(), 1.0, 1e-6));
    }
}
