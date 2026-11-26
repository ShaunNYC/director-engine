//! CPU particle system (loop 10, wave 2; loop 15 adds speedlines):
//! deterministic simulated particles — rain, snow, smoke, fire,
//! dust, speedlines.
//!
//! The spike verdict: Bevy 0.20
//! has no built-in GPU particle system, and the external plugin
//! (`bevy_hanabi`) is NO-GO for this engine — it is not in the local
//! cargo registry cache, the registry is unreachable from this VM
//! (crates.io 403), its compute-shader simulation uses GPU atomics
//! (run-to-run ordering is a driver property, not a guarantee), and it
//! simulates on wall-clock delta time. So particles are CPU entities:
//! each particle is one ordinary spawned mesh (cube or sphere) whose
//! transform is a pure function of the frame index, computed here from
//! seeded per-particle parameters. No wall clock, no RNG at runtime,
//! no GPU state — a particle at frame N is where the formula puts it,
//! on every run, on every driver.
//!
//! The model, per particle: seeded parameters (home position in the
//! emitter footprint, fall/rise speed, phase, size jitter, sway
//! amplitude/period) from an integer SplitMix stream over
//! (`seed`, emitter, index); position at frame `f` is the seeded
//! motion integrated over `f / 24` seconds, wrapped into the emitter
//! column (`height`) so the swarm is in steady state from frame 0
//! (no spin-up: frame 0 already shows the full swarm, which is what
//! makes a 1-frame pin meaningful). Scale carries the life phase:
//! smoke grows as it rises, fire shrinks as it burns out and
//! flickers by a per-(frame, particle) integer hash.
//!
//! What it is NOT (documented limits): there is no per-particle
//! colour or opacity animation — one shared material per emitter, and
//! this engine has no transparency model for particles — so fire does
//! not cool from yellow to red and smoke does not fade out; size is
//! the only life-phase channel. Particle count is capped at 200 per
//! emitter (a draw call per particle on lavapipe). Tracks on
//! individual particles are a parse-time hard error: the particle
//! system owns those transforms (see `scene_file::convert`).

use bevy::prelude::*;

use crate::headless::FrameTick;

/// Seconds per frame at the default 24 fps. A scene's own `fps`
/// replaces it per emitter (`ParticleEmitter::frame_dt`, set by
/// `convert`); particle motion integrates over `frame * frame_dt`
/// seconds.
pub const FRAME_DT: f32 = 1.0 / 24.0;

/// Maximum particles per emitter. One draw call per particle on
/// lavapipe (software rasterizer), so the cap is a perf rail: 200
/// small spheres at 640x360 render in seconds; 1000 would not.
pub const MAX_PARTICLES_PER_EMITTER: u32 = 200;

/// Default particles per emitter.
pub const DEFAULT_PARTICLES: u32 = 80;

/// Default emitter column height in metres.
pub const DEFAULT_HEIGHT: f32 = 6.0;

/// Default speed multiplier.
pub const DEFAULT_SPEED: f32 = 1.0;

/// Default base particle size in metres.
pub const DEFAULT_BASE_SIZE: f32 = 0.08;

/// The valid effect names, for the unknown-effect hard error in
/// `scene_file::convert` (keep in sync with
/// [`ParticleEffect::from_name`]).
pub const VALID_EFFECTS: &str = "rain, snow, smoke, fire, dust, speedlines";

/// The six effects. Each is a preset of (direction, base speed,
/// shape, colour) over the one parametric model — see
/// [`ParticleEmitter::effect_params`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleEffect {
    Rain,
    Snow,
    Smoke,
    Fire,
    Dust,
    Speedlines,
}

/// Travel axis of an effect's motion: the five loop-10 effects
/// travel vertically (extent = the emitter `height`); speedlines
/// travels horizontally along local X (extent = `area[0]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TravelAxis {
    Vertical,
    HorizontalX,
}

impl ParticleEffect {
    /// Parse an effect name, or `None` (the caller hard-errors with
    /// the valid list).
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "rain" => Some(ParticleEffect::Rain),
            "snow" => Some(ParticleEffect::Snow),
            "smoke" => Some(ParticleEffect::Smoke),
            "fire" => Some(ParticleEffect::Fire),
            "dust" => Some(ParticleEffect::Dust),
            "speedlines" => Some(ParticleEffect::Speedlines),
            _ => None,
        }
    }

    /// (base vertical speed in m/s, shape, default colour). Positive
    /// speed rises (smoke/fire), negative falls (rain/snow); dust is
    /// 0 — it drifts, it does not travel vertically.
    pub fn params(self) -> (f32, crate::scene_file::Shape, [u8; 3]) {
        use crate::scene_file::Shape;
        match self {
            ParticleEffect::Rain => (9.0, Shape::Cube, [180, 200, 230]),
            ParticleEffect::Snow => (1.2, Shape::Sphere, [255, 255, 255]),
            ParticleEffect::Smoke => (0.8, Shape::Sphere, [200, 200, 200]),
            ParticleEffect::Fire => (1.8, Shape::Sphere, [255, 140, 40]),
            ParticleEffect::Dust => (0.0, Shape::Cube, [200, 180, 150]),
            ParticleEffect::Speedlines => (12.0, Shape::Cube, [255, 255, 255]),
        }
    }

    /// Per-effect default `stretch` (streak length = thickness *
    /// stretch): rain 5.0 (the loop-10 hard-coded value, made
    /// explicit), speedlines 12.0. `None` = the effect is not a
    /// streak effect — an explicit `stretch` on it is a hard error
    /// (see `scene_file::convert`).
    pub fn stretch_default(self) -> Option<f32> {
        match self {
            ParticleEffect::Rain => Some(5.0),
            ParticleEffect::Speedlines => Some(12.0),
            _ => None,
        }
    }

    /// Travel axis of this effect (a property of the effect, not a
    /// TOML key).
    pub fn travel_axis(self) -> TravelAxis {
        match self {
            ParticleEffect::Speedlines => TravelAxis::HorizontalX,
            _ => TravelAxis::Vertical,
        }
    }
}

/// One emitter: a `[[entity]] kind = "particles"` entry after
/// validation. `origin` is the emitter base position in world space
/// (entity position + instance-placement offset); particle homes are
/// seeded offsets inside `area` around it, rotated by `yaw_deg`.
/// `name` is the TOML entity name (not an entity itself) — the spawn
/// loop maps particle entity names (`{name}#p{global_index}`) back
/// to (emitter, index) through it.
#[derive(Clone, Debug)]
pub struct ParticleEmitter {
    pub name: String,
    pub effect: ParticleEffect,
    pub origin: [f32; 3],
    /// Yaw in degrees (entity rotation + instance-placement yaw):
    /// rotates the footprint, so a scattered emitter can face any way.
    pub yaw_deg: f32,
    /// Particles in this emitter (1..=MAX_PARTICLES_PER_EMITTER).
    pub count: u32,
    pub seed: u64,
    /// Footprint [x, z] in metres around `origin`.
    pub area: [f32; 2],
    /// Column height in metres (fall/rise extent).
    pub height: f32,
    /// Global speed multiplier.
    pub speed: f32,
    /// Resolved streak stretch (streak length = thickness *
    /// stretch): the per-effect default or the explicit `[entity.particles]`
    /// value. Only read by the streak effects (rain, speedlines).
    pub stretch: f32,
    /// Base particle size in metres (the mesh size; the runtime scale
    /// carries per-particle jitter and life phase).
    pub base_size: f32,
    /// Entity `scale` (uniform — non-uniform scale is a parse-time
    /// hard error on particles): multiplies particle size.
    pub size_scale: f32,
    /// First global particle index of this emitter (particle entity
    /// names are `name#<first_index + k>`).
    pub first_index: u32,
    /// Seconds per frame (`1 / fps`; [`FRAME_DT`] at the default
    /// 24 fps). Set by `convert` from the scene's `fps`.
    pub frame_dt: f32,
}

/// Marker on every spawned particle entity: which emitter it belongs
/// to, and its index within that emitter.
#[derive(Component, Clone, Copy, Debug)]
pub struct Particle {
    pub emitter: usize,
    pub index: u32,
}

/// All emitters of the scene, for the runtime system. Inserted by
/// `setup_scene_file` only when the scene has particles.
#[derive(Resource, Clone, Debug)]
pub struct Particles(pub Vec<ParticleEmitter>);

// ---------------------------------------------------------------------------
// Seeded per-particle parameters (integer SplitMix, no RNG crate)
// ---------------------------------------------------------------------------

/// SplitMix64: integer-only, so particle parameters are deterministic
/// across runs and platforms. Same construction as the scatter
/// placement (`scene_file::splitmix64`) — kept local so this module
/// stands alone.
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn rng_f32(state: &mut u64) -> f32 {
    (splitmix64(state) >> 40) as f32 / 16_777_216.0
}

/// Integer hash to [0, 1): the fire flicker input — a pure function of
/// (frame, particle), no state carried between frames.
fn hash01(a: u64, b: u64) -> f32 {
    let mut z = a ^ b.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z = z ^ (z >> 31);
    (z >> 40) as f32 / 16_777_216.0
}

/// Seeded parameters for one particle, derived from (`seed`, emitter,
/// index). Every field is a pure function of those three inputs.
#[derive(Clone, Copy, Debug)]
struct ParticleParams {
    /// Home position in the footprint, metres from the emitter origin
    /// (before yaw).
    x0: f32,
    z0: f32,
    /// Vertical speed in m/s (signed: rain/snow negative, smoke/fire
    /// positive, dust 0), with per-particle variation baked in.
    speed: f32,
    /// Phase: fraction of the column (0..1) the particle has already
    /// travelled at frame 0 — the steady-state offset.
    phase: f32,
    /// Size multiplier (0.7..1.3).
    size: f32,
    /// Horizontal sway amplitude in metres.
    sway_amp: f32,
    /// Sway period in seconds.
    sway_period: f32,
    /// Vertical cross-section home, in [0, height]. Only drawn (as
    /// the eighth SplitMix draw) and only read for speedlines; 0.0
    /// for the vertical effects.
    y0: f32,
}

fn particle_params(emitter: &ParticleEmitter, emitter_idx: usize, index: u32) -> ParticleParams {
    let mut st = emitter.seed
        ^ (emitter_idx as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (index as u64 + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x0 = (rng_f32(&mut st) - 0.5) * emitter.area[0];
    let z0 = (rng_f32(&mut st) - 0.5) * emitter.area[1];
    let (base_speed, _, _) = emitter.effect.params();
    let speed = base_speed * (0.7 + 0.6 * rng_f32(&mut st)) * emitter.speed;
    let phase = rng_f32(&mut st);
    let size = 0.7 + 0.6 * rng_f32(&mut st);
    // Drawn (sixth draw) for every effect, then forced to 0 for
    // speedlines — drawn-then-zeroed, never skipped, so the
    // sway_period and y0 draws do not shift.
    let mut sway_amp = 0.2 + 0.5 * rng_f32(&mut st);
    let sway_period = 2.0 + 3.0 * rng_f32(&mut st);
    // Eighth SplitMix draw, speedlines branch only, after all seven
    // existing draws — the shared prefix of the stream is identical
    // across all effects. `x0` (first draw) is drawn but discarded
    // for speedlines: the along-travel coordinate `u` replaces it.
    let y0 = if emitter.effect == ParticleEffect::Speedlines {
        rng_f32(&mut st) * emitter.height
    } else {
        0.0
    };
    if emitter.effect == ParticleEffect::Speedlines {
        sway_amp = 0.0;
    }
    ParticleParams {
        x0,
        z0,
        speed,
        phase,
        size,
        sway_amp,
        sway_period,
        y0,
    }
}

/// Rotate a local (x, z) offset by `yaw_deg` around Y (same
/// convention as the kit builder's `rotate_y`).
fn rotate_y(x: f32, z: f32, yaw_deg: f32) -> (f32, f32) {
    let a = yaw_deg.to_radians();
    let (s, c) = (a.sin(), a.cos());
    (x * c + z * s, -x * s + z * c)
}

/// The transform of one particle at `frame`: (translation, scale,
/// rotation). Pure function of (emitter, emitter index, particle
/// index, frame) — this is the whole determinism argument, and it is
/// unit-tested below. Rotation is identity for the five vertical
/// effects; for speedlines it is the yaw rotation, so the stretch
/// lies along the travel direction instead of world X.
pub fn particle_transform(
    emitter: &ParticleEmitter,
    emitter_idx: usize,
    index: u32,
    frame: u32,
) -> (Vec3, Vec3, Quat) {
    let p = particle_params(emitter, emitter_idx, index);
    let t = frame as f32 * emitter.frame_dt;
    // Speedlines travels horizontally along local X: extent =
    // area[0], cross-section = height (vertical) x area[1] (depth),
    // vertical home y0 seeded as the eighth draw, sway zero. The
    // streaks enter at one end and exit at the other, wrapped, so
    // the swarm is in steady state from frame 0 like the rest.
    if emitter.effect.travel_axis() == TravelAxis::HorizontalX {
        let extent = emitter.area[0];
        let travelled = (t * p.speed.abs() + p.phase * extent) % extent;
        let u = -extent / 2.0 + travelled;
        let (x, z) = rotate_y(u, p.z0, emitter.yaw_deg);
        let size = p.size * emitter.base_size * emitter.size_scale;
        return (
            Vec3::new(
                emitter.origin[0] + x,
                emitter.origin[1] + p.y0,
                emitter.origin[2] + z,
            ),
            Vec3::new(size * emitter.stretch, size, size),
            Quat::from_rotation_y(emitter.yaw_deg.to_radians()),
        );
    }
    // Distance travelled within the column, wrapped: the swarm is in
    // steady state from frame 0 (a particle that would have left the
    // column re-enters at the other end).
    let travelled = (t * p.speed.abs() + p.phase * emitter.height) % emitter.height;
    let frac = travelled / emitter.height;
    // Sway: one sine/cosine pair, period from the seeded params.
    let sway_phase = 2.0 * std::f32::consts::PI * (t / p.sway_period + p.phase);
    let sway_x = p.sway_amp * sway_phase.sin();
    let sway_z = p.sway_amp * 0.6 * sway_phase.cos();
    let (x, z) = rotate_y(p.x0 + sway_x, p.z0 + sway_z, emitter.yaw_deg);
    // Base size: the emitter's `base_size` (entity `size`, default
    // 0.08 m) times the per-particle jitter times the uniform entity
    // scale. (`base_size` was stored on the emitter but never
    // multiplied in — every particle rendered at ~1 m, and rain
    // streaks at 5 m tall. Found by rendering: the rain frame was
    // full of giant slabs.)
    let size = p.size * emitter.base_size * emitter.size_scale;
    let (y, scale) = match emitter.effect {
        ParticleEffect::Rain => (
            emitter.origin[1] + emitter.height - travelled,
            // Streak: stretched vertically by the resolved stretch
            // (5.0 by default — the loop-10 hard-coded value, made
            // explicit). The horizontal sway is folded into x/z
            // above; rain barely sways (its amplitude is the same
            // field, but the fall is so fast the sway reads as a
            // slant, not a wander).
            Vec3::new(size, size * emitter.stretch, size),
        ),
        ParticleEffect::Snow => (
            emitter.origin[1] + emitter.height - travelled,
            Vec3::splat(size),
        ),
        ParticleEffect::Smoke => (
            emitter.origin[1] + travelled,
            // Grows as it rises: 0.6x at the base, 2x at the top.
            Vec3::splat(size * (0.6 + 1.4 * frac)),
        ),
        ParticleEffect::Fire => {
            // Shrinks as it burns out, and flickers: the flicker is a
            // per-(frame, particle) hash, so frame N always flickers
            // the same way.
            let flicker = 0.85
                + 0.3
                    * hash01(
                        emitter.seed,
                        (index as u64) << 32 | frame as u64,
                    );
            (
                emitter.origin[1] + travelled,
                Vec3::splat(size * (1.3 - 0.9 * frac) * flicker),
            )
        }
        ParticleEffect::Dust => (
            // No vertical travel: a gentle bob around the middle of
            // the column, period from the seeded params.
            emitter.origin[1] + emitter.height * 0.5
                + 0.3 * (2.0 * std::f32::consts::PI * (t / p.sway_period)).sin(),
            Vec3::splat(size),
        ),
        // Unreachable: speedlines returns above, before this match.
        ParticleEffect::Speedlines => unreachable!("speedlines handled above"),
    };
    (
        Vec3::new(emitter.origin[0] + x, y, emitter.origin[2] + z),
        scale,
        Quat::IDENTITY,
    )
}

/// Runtime system: set every particle's transform from the frame
/// tick. Runs after `apply_timeline` in the SceneFile update chain
/// (the particle system owns particle transforms — tracks on
/// individual particles are a parse-time hard error, so the ordering
/// is belt-and-braces, not the mechanism). No-op when the scene has
/// no particles (no resource, empty query).
pub fn animate_particles(
    tick: Res<FrameTick>,
    particles: Option<Res<Particles>>,
    mut query: Query<(&mut Transform, &Particle)>,
) {
    let Some(particles) = particles else {
        return;
    };
    for (mut transform, particle) in query.iter_mut() {
        let emitter = &particles.0[particle.emitter];
        let (translation, scale, rotation) =
            particle_transform(emitter, particle.emitter, particle.index, tick.0);
        transform.translation = translation;
        transform.scale = scale;
        transform.rotation = rotation;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_emitter(effect: ParticleEffect) -> ParticleEmitter {
        ParticleEmitter {
            name: "rain".to_string(),
            effect,
            origin: [0.0, 0.0, 0.0],
            yaw_deg: 0.0,
            count: 80,
            seed: 7,
            area: [10.0, 10.0],
            height: 6.0,
            speed: 1.0,
            stretch: 5.0,
            base_size: 0.08,
            size_scale: 1.0,
            first_index: 0,
            frame_dt: FRAME_DT,
        }
    }

    fn speedlines_emitter() -> ParticleEmitter {
        // The example emitter shape: travel extent 12 m
        // along local X, 2 m vertical cross-section, 3 m depth,
        // thickness 0.05 m, stretch default 12.0, yaw 0.
        ParticleEmitter {
            name: "speedlines".to_string(),
            effect: ParticleEffect::Speedlines,
            origin: [0.0, 0.0, 0.0],
            yaw_deg: 0.0,
            count: 120,
            seed: 7,
            area: [12.0, 3.0],
            height: 2.0,
            speed: 1.0,
            stretch: 12.0,
            base_size: 0.05,
            size_scale: 1.0,
            first_index: 0,
            frame_dt: FRAME_DT,
        }
    }

    #[test]
    fn golden_values_existing_effects_unchanged() {
        // (a) Golden values: the five existing effects' transforms at
        // frames 0/12/47 for particles 0..=2, recorded on master
        // (7533a2b) before the loop-15 axis generalization, via the
        // temporary golden_values_print test. The refactor must not
        // move any of these (translation, scale); rotation is
        // identity for all five (asserted once the refactor lands
        // the 3-tuple return). Emitter: test_emitter (seed 7,
        // area [10, 10], height 6, speed 1, base_size 0.08).
        let cases: &[(ParticleEffect, u32, u32, [f32; 3], [f32; 3])] = &[
        (ParticleEffect::Dust, 0, 0, [-3.5489297, 3.0, -1.5226009], [0.083614215, 0.083614215, 0.083614215]),
        (ParticleEffect::Dust, 0, 1, [-3.1888268, 3.0, 1.4095728], [0.08011499, 0.08011499, 0.08011499]),
        (ParticleEffect::Dust, 0, 2, [-0.70180225, 3.0, -2.0829728], [0.10133627, 0.10133627, 0.10133627]),
        (ParticleEffect::Dust, 12, 0, [-3.099732, 3.2916868, -1.403041], [0.083614215, 0.083614215, 0.083614215]),
        (ParticleEffect::Dust, 12, 1, [-3.209167, 3.2064805, 1.1784142], [0.08011499, 0.08011499, 0.08011499]),
        (ParticleEffect::Dust, 12, 2, [-1.2780915, 3.268876, -2.0930672], [0.10133627, 0.10133627, 0.10133627]),
        (ParticleEffect::Dust, 47, 0, [-3.5322723, 2.7390165, -1.7621989], [0.083614215, 0.083614215, 0.083614215]),
        (ParticleEffect::Dust, 47, 1, [-4.140005, 3.0502977, 1.1608264], [0.08011499, 0.08011499, 0.08011499]),
        (ParticleEffect::Dust, 47, 2, [-0.6832979, 2.7192307, -1.5438337], [0.10133627, 0.10133627, 0.10133627]),
        (ParticleEffect::Fire, 0, 0, [-3.5489297, 4.9639587, -1.5226009], [0.040490493, 0.040490493, 0.040490493]),
        (ParticleEffect::Fire, 0, 1, [-3.1888268, 1.187926, 1.4095728], [0.09539335, 0.09539335, 0.09539335]),
        (ParticleEffect::Fire, 0, 2, [-0.70180225, 2.4415479, -2.0829728], [0.09252658, 0.09252658, 0.09252658]),
        (ParticleEffect::Fire, 12, 0, [-3.099732, 5.9764104, -1.403041], [0.036843866, 0.036843866, 0.036843866]),
        (ParticleEffect::Fire, 12, 1, [-3.209167, 2.0646477, 1.1784142], [0.082496226, 0.082496226, 0.082496226]),
        (ParticleEffect::Fire, 12, 2, [-1.2780915, 3.4929602, -2.0930672], [0.076100856, 0.076100856, 0.076100856]),
        (ParticleEffect::Fire, 47, 0, [-3.5322723, 2.9293947, -1.7621989], [0.06816761, 0.06816761, 0.06816761]),
        (ParticleEffect::Fire, 47, 1, [-4.140005, 4.6217527, 1.1608264], [0.04950871, 0.04950871, 0.04950871]),
        (ParticleEffect::Fire, 47, 2, [-0.6832979, 0.55957985, -1.5438337], [0.1093917, 0.1093917, 0.1093917]),
        (ParticleEffect::Rain, 0, 0, [-3.5489297, 1.0360413, -1.5226009], [0.083614215, 0.4180711, 0.083614215]),
        (ParticleEffect::Rain, 0, 1, [-3.1888268, 4.8120737, 1.4095728], [0.08011499, 0.40057495, 0.08011499]),
        (ParticleEffect::Rain, 0, 2, [-0.70180225, 3.5584521, -2.0829728], [0.10133627, 0.5066813, 0.10133627]),
        (ParticleEffect::Rain, 12, 0, [-3.099732, 1.9737825, -1.403041], [0.083614215, 0.4180711, 0.083614215]),
        (ParticleEffect::Rain, 12, 1, [-3.209167, 0.4284649, 1.1784142], [0.08011499, 0.40057495, 0.08011499]),
        (ParticleEffect::Rain, 12, 2, [-1.2780915, 4.30139, -2.0930672], [0.10133627, 0.5066813, 0.10133627]),
        (ParticleEffect::Rain, 47, 0, [-3.5322723, 5.2088604, -1.7621989], [0.083614215, 0.4180711, 0.083614215]),
        (ParticleEffect::Rain, 47, 1, [-4.140005, 5.6429405, 1.1608264], [0.08011499, 0.40057495, 0.08011499]),
        (ParticleEffect::Rain, 47, 2, [-0.6832979, 0.96829224, -1.5438337], [0.10133627, 0.5066813, 0.10133627]),
        (ParticleEffect::Smoke, 0, 0, [-3.5489297, 4.9639587, -1.5226009], [0.14701529, 0.14701529, 0.14701529]),
        (ParticleEffect::Smoke, 0, 1, [-3.1888268, 1.187926, 1.4095728], [0.070275486, 0.070275486, 0.070275486]),
        (ParticleEffect::Smoke, 0, 2, [-0.70180225, 2.4415479, -2.0829728], [0.11853247, 0.11853247, 0.11853247]),
        (ParticleEffect::Smoke, 12, 0, [-3.099732, 5.413937, -1.403041], [0.15579435, 0.15579435, 0.15579435]),
        (ParticleEffect::Smoke, 12, 1, [-3.209167, 1.5775802, 1.1784142], [0.07755949, 0.07755949, 0.07755949]),
        (ParticleEffect::Smoke, 12, 2, [-1.2780915, 2.9088423, -2.0930672], [0.12958172, 0.12958172, 0.12958172]),
        (ParticleEffect::Smoke, 47, 0, [-3.5322723, 0.7263746, -1.7621989], [0.064340085, 0.064340085, 0.064340085]),
        (ParticleEffect::Smoke, 47, 1, [-4.140005, 2.7140713, 1.1608264], [0.09880448, 0.09880448, 0.09880448]),
        (ParticleEffect::Smoke, 47, 2, [-0.6832979, 4.2717843, -1.5438337], [0.16180867, 0.16180867, 0.16180867]),
        (ParticleEffect::Snow, 0, 0, [-3.5489297, 1.0360413, -1.5226009], [0.083614215, 0.083614215, 0.083614215]),
        (ParticleEffect::Snow, 0, 1, [-3.1888268, 4.8120737, 1.4095728], [0.08011499, 0.08011499, 0.08011499]),
        (ParticleEffect::Snow, 0, 2, [-0.70180225, 3.5584521, -2.0829728], [0.10133627, 0.10133627, 0.10133627]),
        (ParticleEffect::Snow, 12, 0, [-3.099732, 0.3610735, -1.403041], [0.083614215, 0.083614215, 0.083614215]),
        (ParticleEffect::Snow, 12, 1, [-3.209167, 4.2275925, 1.1784142], [0.08011499, 0.08011499, 0.08011499]),
        (ParticleEffect::Snow, 12, 2, [-1.2780915, 2.8575106, -2.0930672], [0.10133627, 0.10133627, 0.10133627]),
        (ParticleEffect::Snow, 47, 0, [-3.5322723, 4.392417, -1.7621989], [0.083614215, 0.083614215, 0.083614215]),
        (ParticleEffect::Snow, 47, 1, [-4.140005, 2.522856, 1.1608264], [0.08011499, 0.08011499, 0.08011499]),
        (ParticleEffect::Snow, 47, 2, [-0.6832979, 0.8130975, -1.5438337], [0.10133627, 0.10133627, 0.10133627]),
        ];
        for (effect, frame, idx, want_t, want_s) in cases {
            let e = test_emitter(*effect);
            let (t, s, r) = particle_transform(&e, 0, *idx, *frame);
            assert_eq!(t, Vec3::from_array(*want_t), "{effect:?} f{frame} i{idx} translation");
            assert_eq!(s, Vec3::from_array(*want_s), "{effect:?} f{frame} i{idx} scale");
            assert_eq!(r, Quat::IDENTITY, "{effect:?} f{frame} i{idx} rotation");
        }
    }

    #[test]
    fn transform_is_a_pure_function_of_frame() {
        // Same inputs -> same transform, twice; different frames differ.
        let e = test_emitter(ParticleEffect::Rain);
        let a = particle_transform(&e, 0, 3, 12);
        let b = particle_transform(&e, 0, 3, 12);
        assert_eq!(a, b);
        let c = particle_transform(&e, 0, 3, 13);
        assert_ne!(a, c);
        // Different particles differ.
        let d = particle_transform(&e, 0, 4, 12);
        assert_ne!(a, d);
    }

    #[test]
    fn rain_falls_and_wraps_inside_the_column() {
        // Rain starts at the top and falls; over a full fall the
        // particle wraps back to the top instead of leaving.
        let e = test_emitter(ParticleEffect::Rain);
        let (top, _, _) = particle_transform(&e, 0, 0, 0);
        assert!((0.0..=6.0).contains(&top.y));
        // After enough frames the particle has wrapped at least once
        // (9 m/s * t wraps a 6 m column every ~16 frames at speed 1).
        let mut saw_top = false;
        let mut saw_bottom = false;
        for f in 0..48 {
            let (pos, _, _) = particle_transform(&e, 0, 0, f);
            assert!((0.0..=6.0).contains(&pos.y), "frame {f}: y {}", pos.y);
            if pos.y > 5.5 {
                saw_top = true;
            }
            if pos.y < 0.5 {
                saw_bottom = true;
            }
        }
        assert!(saw_top && saw_bottom, "rain never crossed the column");
    }

    #[test]
    fn smoke_rises_and_grows() {
        // Smoke rises from the base; its scale grows with the rise
        // fraction. Find a particle that does not wrap between frames
        // 0 and 1 (y still rising), then its scale must grow.
        let e = test_emitter(ParticleEffect::Smoke);
        let mut checked = false;
        for idx in 0..10 {
            let (p0, s0, _) = particle_transform(&e, 0, idx, 0);
            let (p1, s1, _) = particle_transform(&e, 0, idx, 1);
            if p1.y >= p0.y {
                assert!(s1.x >= s0.x, "smoke must grow: {} -> {}", s0.x, s1.x);
                assert!(p1.y >= p0.y, "smoke must rise: {} -> {}", p0.y, p1.y);
                checked = true;
                break;
            }
        }
        assert!(checked, "no unwrapped smoke particle in 10 tries");
    }

    #[test]
    fn fire_shrinks_as_it_burns_out() {
        // Fire's scale shrinks with the rise fraction, modulo the
        // flicker — so divide the flicker out (it is a pure function
        // of (seed, frame, index), recomputable here) and compare the
        // burn-out factor across two frames of one rise (y still
        // rising, no wrap).
        let e = test_emitter(ParticleEffect::Fire);
        let mut checked = false;
        for idx in 0..10 {
            let (p0, s0, _) = particle_transform(&e, 0, idx, 0);
            let (p12, s12, _) = particle_transform(&e, 0, idx, 12);
            if p12.y <= p0.y {
                continue; // wrapped between the frames; try another
            }
            let f0 = 0.85 + 0.3 * hash01(e.seed, (idx as u64) << 32 | 0);
            let f12 = 0.85 + 0.3 * hash01(e.seed, (idx as u64) << 32 | 12);
            assert!(
                s12.x / f12 < s0.x / f0,
                "fire must shrink: {} -> {}",
                s0.x / f0,
                s12.x / f12
            );
            checked = true;
            break;
        }
        assert!(checked, "no unwrapped fire particle in 10 tries");
    }

    #[test]
    fn dust_stays_in_the_column() {
        // Dust never leaves the column: y stays within the bob band
        // around the middle, x/z within the footprint + sway.
        let e = test_emitter(ParticleEffect::Dust);
        for f in (0..96).step_by(7) {
            let (pos, _, _) = particle_transform(&e, 0, 2, f);
            assert!((2.5..=3.5).contains(&pos.y), "frame {f}: y {}", pos.y);
            assert!(pos.x.abs() <= 6.0 && pos.z.abs() <= 6.0);
        }
    }

    #[test]
    fn speed_zero_freezes_vertical_motion() {
        // speed 0: the swarm's vertical motion freezes (the
        // steady-state swarm, held) — the horizontal sway is a
        // separate oscillation and keeps moving, so only y is frozen.
        let mut e = test_emitter(ParticleEffect::Snow);
        e.speed = 0.0;
        let a = particle_transform(&e, 0, 1, 0);
        let b = particle_transform(&e, 0, 1, 47);
        assert_eq!(a.0.y, b.0.y, "frozen snow must not fall");
    }

    #[test]
    fn speedlines_travels_along_local_x_and_wraps() {
        // (b) Speedlines travels along local X inside area[0]
        // (x in [-6, 6]), y stays in [origin_y, origin_y + height],
        // z stays in the depth extent ([-1.5, 1.5]), across 48
        // frames — and it moves (x is not frozen) and wraps (some
        // particle crosses the extent end and re-enters).
        let e = speedlines_emitter();
        let mut moved = false;
        let mut wrapped = false;
        let mut prev_x = None;
        for idx in 0..5 {
            let mut xs = Vec::new();
            for f in 0..48 {
                let (pos, scale, _) = particle_transform(&e, 0, idx, f);
                assert!((-6.0..=6.0).contains(&pos.x), "idx {idx} f{f}: x {}", pos.x);
                assert!((0.0..=2.0).contains(&pos.y), "idx {idx} f{f}: y {}", pos.y);
                assert!((-1.5..=1.5).contains(&pos.z), "idx {idx} f{f}: z {}", pos.z);
                // Streak scale: stretched 12x along X, thickness
                // across (size * stretch, size, size).
                assert!(scale.x > scale.y * 10.0, "streak must be stretched: {scale:?}");
                assert_eq!(scale.y, scale.z, "streak cross-section is square: {scale:?}");
                xs.push(pos.x);
            }
            if xs.iter().any(|&x| (x - xs[0]).abs() > 0.01) {
                moved = true;
            }
            // A wrap is a large negative jump between consecutive
            // frames (travel is +X, so re-entry drops x by ~extent).
            if xs.windows(2).any(|w| w[1] - w[0] < -6.0) {
                wrapped = true;
            }
            let _ = prev_x;
            prev_x = Some(xs[47]);
        }
        assert!(moved, "speedlines must move along X");
        assert!(wrapped, "speedlines must wrap inside the extent over 48 frames");
    }

    #[test]
    fn speedlines_rotation_is_yaw_and_existing_is_identity() {
        // (c) Speedlines rotation is the yaw rotation; the five
        // existing effects' rotation is identity.
        let mut e = speedlines_emitter();
        e.yaw_deg = 90.0;
        let (_, _, r) = particle_transform(&e, 0, 0, 12);
        assert_eq!(r, Quat::from_rotation_y(90.0f32.to_radians()));
        e.yaw_deg = 0.0;
        let (_, _, r0) = particle_transform(&e, 0, 0, 12);
        assert_eq!(r0, Quat::IDENTITY);
        for effect in [
            ParticleEffect::Rain,
            ParticleEffect::Snow,
            ParticleEffect::Smoke,
            ParticleEffect::Fire,
            ParticleEffect::Dust,
        ] {
            let ve = test_emitter(effect);
            let (_, _, rv) = particle_transform(&ve, 0, 1, 12);
            assert_eq!(rv, Quat::IDENTITY, "{effect:?} rotation must stay identity");
        }
    }

    #[test]
    fn speedlines_speed_zero_freezes_along_travel() {
        // (d) Speedlines with speed = 0 freezes the along-travel
        // position — and with sway forced to 0, y/z are fixed too,
        // so the whole translation is frozen.
        let mut e = speedlines_emitter();
        e.speed = 0.0;
        let a = particle_transform(&e, 0, 1, 0);
        let b = particle_transform(&e, 0, 1, 47);
        assert_eq!(a.0, b.0, "frozen speedlines must not move: {:?} -> {:?}", a.0, b.0);
        assert_eq!(a.1, b.1, "frozen speedlines scale must not change");
    }
}
