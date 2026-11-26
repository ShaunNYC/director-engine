//! Simulated particle emitters: the generic emitter model behind
//! `[[entity]] kind = "particles"` + `[entity.emitter]`.
//!
//! The loop-10 presets (`[entity.particles] effect = "rain" | ...`,
//! `particles.rs`) are closed-form: each particle's transform is a
//! formula of the frame index. This module is the open, knob-driven
//! model next to them: explicit emission rate and bursts, an emitter
//! shape, an initial velocity cone, gravity, drag, lifetime ranges,
//! size / colour / alpha curves over life, collision against the
//! ground and declared colliders (bounce, friction, kill-on-hit),
//! sub-emitters spawned on collision or death, bursts on gameplay
//! events, and two render modes — camera-facing billboards and
//! ribbons (trail strips through a particle's position history, or one
//! strip through a followed emitter's path).
//!
//! Determinism: the state at frame `f` is a pure function of
//! (scene, `f`). The world is stepped one frame (`1/24` s, optionally
//! split into substeps) at a time from step `-prewarm` up to `f`;
//! when the requested frame is behind the simulated one, the world is
//! rebuilt from scratch and re-stepped, so a frame-range shard or a
//! strided render reaches exactly the state a full render shows at
//! that frame. Every random draw is an integer SplitMix64 stream
//! keyed on (seed, emitter index, spawn serial) — no RNG crate, no
//! wall clock, no hash-map iteration anywhere in the simulation or the
//! mesh build. Particles live in a `Vec` in spawn order and die with a
//! stable `retain`, so iteration order is a property of the code.
//!
//! Rendering: one dynamic mesh per emitter, rebuilt each frame on the
//! CPU (vertex positions, normals, UVs, linear RGBA vertex colours),
//! drawn with a `StandardMaterial` (unlit by default; `lit = true` for
//! PBR shading). Alpha-blended emitters sort their quads back to front
//! (stable sort, index tie-break). The emitter mesh carries
//! `NoFrustumCulling` (its AABB would go stale as particles move) and
//! `NotShadowCaster`.

use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy_material::AlphaMode;
use serde::Deserialize;

use crate::headless::FrameTick;
use crate::scene_file::FlexF32;
use crate::timeline::{TimelineCamera, Track};

/// Seconds per frame at the default 24 fps (see `SimEmitter::frame_dt`).
pub const FRAME_DT: f32 = 1.0 / 24.0;
/// Hard cap on live particles per simulated emitter (CPU sim + one
/// quad each in one mesh; a perf rail, not a renderer limit).
pub const MAX_SIM_PARTICLES: u32 = 4096;
/// Upper bound on `rate` (particles per second). Far above anything a
/// pool of `MAX_SIM_PARTICLES` can show; it only stops absurd values.
pub const MAX_SIM_RATE: f32 = 1.0e6;
/// Default capacity.
pub const DEFAULT_MAX_PARTICLES: u32 = 256;
/// WP-H3: most lights one emitter's particles carry.
pub const MAX_PARTICLE_LIGHTS: u32 = 1024;
/// WP-H3 `light_select` values.
pub const VALID_LIGHT_SELECTS: &str = "oldest, brightest";
/// Default billboard size (full width, metres) when `size` is absent.
pub const DEFAULT_SIM_SIZE: f32 = 0.1;
/// Upper bound on ribbon points per strip.
pub const MAX_RIBBON_SEGMENTS: u32 = 256;
/// Upper bound on `soft_distance` (world units): only stops absurd
/// values; a fade longer than the scene is already "always faded".
pub const MAX_SOFT_DISTANCE: f32 = 1000.0;

pub(crate) const VALID_SHAPES: &str = "point, box, sphere, cone";
pub(crate) const VALID_BLENDS: &str = "opaque, alpha, additive";
pub(crate) const VALID_SPRITES: &str = "square, disc, soft";
pub(crate) const VALID_RENDERS: &str = "billboard, ribbon";
pub(crate) const VALID_RIBBON_SOURCES: &str = "particles, emitter";
pub(crate) const VALID_RIBBON_FACINGS: &str = "camera, axis";
pub(crate) const VALID_COLLIDER_SHAPES: &str = "plane, box, sphere";
pub(crate) const VALID_SUB_ON: &str = "collision, death";
pub(crate) const VALID_FOLLOW_SPACES: &str = "world, local";
pub(crate) const VALID_FLIPBOOK_MODES: &str = "loop, once, lifetime";
/// Largest flipbook grid edge (cells per row / column).
pub const MAX_FLIPBOOK_EDGE: u32 = 64;

// ---------------------------------------------------------------------------
// TOML DTOs (`[entity.emitter]` and its sub-tables)
// ---------------------------------------------------------------------------

/// The `[entity.emitter]` table. Every key is optional; unknown keys
/// are a hard error (`deny_unknown_fields`).
#[derive(Deserialize, Clone, Debug, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct EmitterDto {
    #[serde(default)]
    pub max_particles: Option<u32>,
    #[serde(default)]
    pub rate: Option<FlexF32>,
    #[serde(default)]
    pub rate_frames: Option<[u32; 2]>,
    #[serde(default)]
    pub burst: Vec<BurstDto>,
    #[serde(default)]
    pub prewarm_frames: Option<u32>,
    #[serde(default)]
    pub substeps: Option<u32>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SHAPES))))]
    pub shape: Option<String>,
    #[serde(default)]
    pub shape_size: Option<Vec<FlexF32>>,
    #[serde(default)]
    pub direction: Option<[FlexF32; 3]>,
    #[serde(default)]
    pub spread: Option<FlexF32>,
    #[serde(default)]
    pub speed: Option<[FlexF32; 2]>,
    #[serde(default)]
    pub gravity: Option<[FlexF32; 3]>,
    #[serde(default)]
    pub drag: Option<FlexF32>,
    #[serde(default)]
    pub lifetime: Option<[FlexF32; 2]>,
    #[serde(default)]
    pub size_over_life: Option<Vec<[FlexF32; 2]>>,
    #[serde(default)]
    pub color_over_life: Option<Vec<[FlexF32; 4]>>,
    #[serde(default)]
    pub alpha_over_life: Option<Vec<[FlexF32; 2]>>,
    #[serde(default)]
    pub emissive: Option<FlexF32>,
    #[serde(default)]
    pub lit: Option<bool>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_BLENDS))))]
    pub blend: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SPRITES))))]
    pub sprite: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_RENDERS))))]
    pub render: Option<String>,
    #[serde(default)]
    pub follow: Option<String>,
    /// WP8: emission rotates with the followed entity's world rotation
    /// (default false = position only, the pre-WP8 behaviour).
    #[serde(default)]
    pub follow_rotation: Option<bool>,
    /// WP8: emission offset / shape scale with the followed entity's
    /// world scale (default false).
    #[serde(default)]
    pub follow_scale: Option<bool>,
    /// WP8: `world` (default; emitted particles stay where they were
    /// emitted — a trail) | `local` (particles live in the followed
    /// entity's frame and move with it — attached).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_FOLLOW_SPACES))))]
    pub follow_space: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_RIBBON_SOURCES))))]
    pub ribbon_source: Option<String>,
    #[serde(default)]
    pub ribbon_segments: Option<u32>,
    #[serde(default)]
    pub ribbon_history: Option<u32>,
    #[serde(default)]
    pub ribbon_min_distance: Option<FlexF32>,
    #[serde(default)]
    pub ribbon_width: Option<Vec<[FlexF32; 2]>>,
    #[serde(default)]
    pub ribbon_fade: Option<Vec<[FlexF32; 2]>>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_RIBBON_FACINGS))))]
    pub ribbon_facing: Option<String>,
    #[serde(default)]
    pub ribbon_axis: Option<[FlexF32; 3]>,
    #[serde(default)]
    pub collide_ground: Option<bool>,
    #[serde(default)]
    pub ground_height: Option<FlexF32>,
    #[serde(default)]
    pub collider: Vec<ColliderDto>,
    /// Names of scene entities to collide with (step 1): each named
    /// entity's shape becomes a SimCollider at parse time.
    #[serde(default)]
    pub collide_with: Vec<String>,
    #[serde(default)]
    pub bounce: Option<FlexF32>,
    #[serde(default)]
    pub friction: Option<FlexF32>,
    #[serde(default)]
    pub kill_on_hit: Option<bool>,
    #[serde(default)]
    pub sub_emitter: Vec<SubEmitterDto>,
    /// WP8 soft particles: fade distance in world units (default 0 =
    /// off) against opaque geometry behind the particle, read from the
    /// depth prepass.
    #[serde(default)]
    pub soft_distance: Option<FlexF32>,
    /// WP8: image file for the particle (billboard / ribbon) texture,
    /// relative to the file that declares it (like material map
    /// paths). Replaces the generated `sprite` mask.
    #[serde(default)]
    pub texture: Option<String>,
    /// WP8 flipbook: `[columns, rows]` sprite-sheet grid of `texture`,
    /// cells read left to right, top to bottom.
    #[serde(default)]
    pub flipbook: Option<[u32; 2]>,
    /// WP8 flipbook: sheet cells per second (loop / once modes).
    #[serde(default)]
    pub flipbook_fps: Option<FlexF32>,
    /// WP8 flipbook: `loop` (default) | `once` (hold the last cell) |
    /// `lifetime` (the whole sheet once over each particle's life).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_FLIPBOOK_MODES))))]
    pub flipbook_mode: Option<String>,
    /// WP-H3: point lights carried by the particles. `light_count`
    /// lights (1..=MAX_PARTICLE_LIGHTS, <= max_particles) are spawned
    /// once; every frame they sit on the `light_select`-first living
    /// particles. Absent = no lights (the default).
    #[serde(default)]
    pub light_count: Option<u32>,
    /// WP-H3: lumens per light at full particle alpha (required with
    /// light_count); scaled by the particle's alpha_over_life.
    #[serde(default)]
    pub light_intensity: Option<FlexF32>,
    /// WP-H3: light range in metres, > 0 (required with light_count).
    #[serde(default)]
    pub light_range: Option<FlexF32>,
    /// WP-H3: light radius in metres, >= 0 (default 0).
    #[serde(default)]
    pub light_radius: Option<FlexF32>,
    /// WP-H3: sRGB light colour; absent = each light takes its
    /// particle's color_over_life colour.
    #[serde(default)]
    pub light_color: Option<[u8; 3]>,
    /// WP-H3: which particles get the lights: `oldest` (default,
    /// largest age first) | `brightest` (largest alpha x luminance
    /// first); ties by pool index (spawn order among living particles).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_LIGHT_SELECTS))))]
    pub light_select: Option<String>,
}

/// `[[entity.emitter.burst]]`: `count` particles at `frame`, or on
/// every gameplay event of kind `on_event` (optionally only when the
/// event's target is `event_target`). Exactly one of `frame` /
/// `on_event`.
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BurstDto {
    pub count: u32,
    #[serde(default)]
    pub frame: Option<u32>,
    #[serde(default)]
    pub on_event: Option<String>,
    #[serde(default)]
    pub event_target: Option<String>,
}

/// `[[entity.emitter.collider]]`: a world-space collision primitive.
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(target_arch = "wasm32"), schemars(rename = "EmitterColliderDto"))]
pub struct ColliderDto {
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_COLLIDER_SHAPES))))]
    pub shape: String,
    #[serde(default)]
    pub center: Option<[FlexF32; 3]>,
    #[serde(default)]
    pub size: Option<[FlexF32; 3]>,
    #[serde(default)]
    pub radius: Option<FlexF32>,
    #[serde(default)]
    pub normal: Option<[FlexF32; 3]>,
    /// Euler rotation in degrees (XYZ order) for a box collider;
    /// identity when omitted. Only valid on shape = "box".
    #[serde(default)]
    pub rotation: Option<[FlexF32; 3]>,
}

/// `[[entity.emitter.sub_emitter]]`: on each `on` event of this
/// emitter's particles, spawn `count` particles of the named emitter
/// at the event position.
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SubEmitterDto {
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SUB_ON))))]
    pub on: String,
    pub emitter: String,
    pub count: u32,
    #[serde(default)]
    pub inherit_velocity: Option<FlexF32>,
}

// ---------------------------------------------------------------------------
// Resolved model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EmitShape {
    Point,
    /// Full extents [x, y, z].
    Box([f32; 3]),
    /// Radius: uniform in the ball.
    Sphere(f32),
    /// Base disc radius: spawn on a disc perpendicular to `direction`.
    Cone(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Opaque,
    Alpha,
    Additive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sprite {
    Square,
    Disc,
    Soft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RibbonSource {
    Particles,
    Emitter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RibbonFacing {
    Camera,
    Axis(Vec3),
}

#[derive(Clone, Debug)]
pub struct RibbonSettings {
    pub source: RibbonSource,
    pub segments: u32,
    pub history: u32,
    pub min_distance: f32,
    pub width: Curve1,
    pub fade: Curve1,
    pub facing: RibbonFacing,
}

#[derive(Clone, Debug)]
pub enum RenderMode {
    Billboard,
    Ribbon(RibbonSettings),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SimCollider {
    /// Half-space below the plane through `point` with unit `normal`.
    Plane { point: Vec3, normal: Vec3 },
    /// Box: centre + half extents + rotation (local to world; the SDF applies its inverse, identity = axis-aligned).
    Box { center: Vec3, half: Vec3, rotation: Quat },
    Sphere { center: Vec3, radius: f32 },
}

#[derive(Clone, Debug)]
pub struct Collision {
    pub colliders: Vec<SimCollider>,
    pub bounce: f32,
    pub friction: f32,
    pub kill_on_hit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubOn {
    Collision,
    Death,
}

#[derive(Clone, Debug)]
pub struct SubEmitter {
    pub on: SubOn,
    /// Index of the child in the scene's simulated-emitter list.
    pub child: usize,
    pub count: u32,
    pub inherit_velocity: f32,
}

/// WP8: a particle texture read from an image file.
#[derive(Clone, Debug)]
pub struct SimTexture {
    /// As written in the scene.
    pub path: String,
    /// Joined onto the declaring file's directory.
    pub resolved: std::path::PathBuf,
    pub pixels: std::sync::Arc<crate::texture::Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlipbookMode {
    Loop,
    Once,
    Lifetime,
}

/// WP8: a sprite-sheet animation over the particle texture.
#[derive(Clone, Debug)]
pub struct Flipbook {
    pub columns: u32,
    pub rows: u32,
    /// Sheet cells per second (unused by `Lifetime`).
    pub fps: f32,
    pub mode: FlipbookMode,
    /// UV rectangle [u0, v0, u1, v1] of every cell, in cell order,
    /// from Bevy's `TextureAtlasLayout::from_grid` (row-major,
    /// top-left origin: Bevy's sprite-atlas convention).
    pub cells: Vec<[f32; 4]>,
}

/// Epsilon added before flooring the flipbook position (in cells), so
/// a particle exactly on a cell boundary (an integer number of frames
/// at a cells-per-frame ratio that is not exact in binary) lands on the
/// later cell on every host.
pub const FLIPBOOK_EPS: f64 = 1e-6;

/// The flipbook cell a particle shows: a pure function of its age.
/// `age_frames` is the particle's age in scene frames (fractional for
/// spawns spread across a step), `fps_num / fps_den` the scene frame
/// rate, `life` its lifetime in seconds.
///
/// * `Loop`: cell = floor(age_s * fps) mod cells.
/// * `Once`: the same, held on the last cell.
/// * `Lifetime`: the sheet stretched over the life: floor(age_s / life
///   * cells), held on the last cell.
pub fn flipbook_cell(
    mode: FlipbookMode,
    cells: u32,
    fps: f32,
    age_frames: f64,
    fps_num: u32,
    fps_den: u32,
    life: f32,
) -> u32 {
    let age_frames = age_frames.max(0.0);
    let x = match mode {
        // age_s * fps = age_frames * den * fps / num (numerator first,
        // so integer ratios such as 12 cells/s at 24 fps are exact).
        FlipbookMode::Loop | FlipbookMode::Once => {
            age_frames * fps_den as f64 * fps as f64 / fps_num as f64
        }
        FlipbookMode::Lifetime => {
            age_frames * fps_den as f64 * cells as f64 / (fps_num as f64 * life as f64)
        }
    };
    let i = (x + FLIPBOOK_EPS).floor();
    let i = if i.is_finite() && i > 0.0 { i.min(u64::MAX as f64) as u64 } else { 0 };
    match mode {
        FlipbookMode::Loop => (i % cells as u64) as u32,
        FlipbookMode::Once | FlipbookMode::Lifetime => i.min(cells as u64 - 1) as u32,
    }
}

#[derive(Clone, Debug)]
pub struct FrameBurst {
    pub frame: u32,
    pub count: u32,
}

#[derive(Clone, Debug)]
pub struct EventBurst {
    pub kind: String,
    pub target: Option<String>,
    pub count: u32,
}

/// A piecewise-linear scalar curve over t in [0, 1] (clamped outside
/// the first/last key).
#[derive(Clone, Debug, PartialEq)]
pub struct Curve1(pub Vec<(f32, f32)>);

impl Curve1 {
    pub fn constant(v: f32) -> Self {
        Curve1(vec![(0.0, v)])
    }
    pub fn eval(&self, t: f32) -> f32 {
        let k = &self.0;
        if t <= k[0].0 {
            return k[0].1;
        }
        for w in k.windows(2) {
            let (a, b) = (w[0], w[1]);
            if t <= b.0 {
                let span = b.0 - a.0;
                let u = if span > 0.0 { (t - a.0) / span } else { 0.0 };
                return a.1 + (b.1 - a.1) * u;
            }
        }
        k[k.len() - 1].1
    }
}

/// A piecewise-linear colour curve (LINEAR rgb) over t in [0, 1].
#[derive(Clone, Debug, PartialEq)]
pub struct CurveRgb(pub Vec<(f32, [f32; 3])>);

impl CurveRgb {
    pub fn eval(&self, t: f32) -> [f32; 3] {
        let k = &self.0;
        if t <= k[0].0 {
            return k[0].1;
        }
        for w in k.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            if t <= b.0 {
                let span = b.0 - a.0;
                let u = if span > 0.0 { (t - a.0) / span } else { 0.0 };
                return [
                    a.1[0] + (b.1[0] - a.1[0]) * u,
                    a.1[1] + (b.1[1] - a.1[1]) * u,
                    a.1[2] + (b.1[2] - a.1[2]) * u,
                ];
            }
        }
        k[k.len() - 1].1
    }
}

/// The emitter's path when it follows a track-animated entity: the
/// entity's `translation` track (if any) over its static position,
/// plus the emitter's own `position` as an offset.
#[derive(Clone, Debug)]
pub struct FollowPath {
    pub target: String,
    pub base: Vec3,
    pub track: Option<Track>,
    /// WP8: the followed entity and its ancestors (target first, root
    /// last), each with its spawn-time local transform and its
    /// transform tracks. Empty = the pre-WP8 position-only path above
    /// (a top-level target followed without `follow_rotation` /
    /// `follow_scale`), which keeps that code path bit-identical.
    /// Non-empty = the followed entity's world transform is composed
    /// from the chain with Bevy's own `GlobalTransform::mul_transform`
    /// (the operation Bevy's transform propagation applies), see
    /// [`follow_global`].
    pub chain: Vec<FollowNode>,
}

/// One entity of a follow chain: what `setup` spawns (position, the
/// entity rotation composed with the shape's base rotation, scale) and
/// the tracks `apply_timeline` / the param system write over it
/// (translation, rotation_euler, `entity.<name>.scale`).
#[derive(Clone, Debug)]
pub struct FollowNode {
    pub name: String,
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub translation: Option<Track>,
    pub rotation_euler: Option<Track>,
    pub scale_track: Option<Track>,
}

/// One resolved simulated emitter.
#[derive(Clone, Debug)]
pub struct SimEmitter {
    pub name: String,
    /// Emitter position (world), or the offset from the followed
    /// entity when `follow` is set.
    pub origin: Vec3,
    pub rotation: Quat,
    pub follow: Option<FollowPath>,
    /// Unresolved follow target name (resolved into `follow` once the
    /// timeline exists — see `resolve_follow`).
    pub follow_name: Option<String>,
    /// WP8 `follow_rotation`: the emitter frame rotates with the
    /// followed entity's world rotation.
    pub follow_rotation: bool,
    /// WP8 `follow_scale`: the emitter frame scales with the followed
    /// entity's world scale.
    pub follow_scale: bool,
    /// WP8 `follow_space = "local"`: particles are simulated in the
    /// emitter frame and drawn through it at the current frame.
    pub follow_local: bool,
    /// WP8 `soft_distance` (world units, 0 = off): alpha fades to 0
    /// where the particle meets opaque geometry, over this depth gap.
    pub soft_distance: f32,
    /// WP8 particle texture (replaces the generated sprite mask).
    pub texture: Option<SimTexture>,
    /// WP8 sprite-sheet animation over `texture`.
    pub flipbook: Option<Flipbook>,
    /// Scene frame rate `num / den` (set by `convert` with
    /// `frame_dt`); the flipbook converts particle age with it.
    pub fps: (u32, u32),
    /// Unresolved collide_with target names (resolved into
    /// `collision.colliders` by the post-loop pass in convert).
    pub collide_with_names: Vec<String>,
    pub seed: u64,
    pub max_particles: u32,
    pub rate: f32,
    pub rate_frames: Option<(u32, u32)>,
    pub bursts: Vec<FrameBurst>,
    pub event_bursts: Vec<EventBurst>,
    pub prewarm_frames: u32,
    pub substeps: u32,
    pub shape: EmitShape,
    /// Unit, local to `rotation`.
    pub direction: Vec3,
    /// Cone half-angle in degrees (0 = exactly `direction`).
    pub spread_deg: f32,
    pub speed: (f32, f32),
    pub gravity: Vec3,
    pub drag: f32,
    pub lifetime: (f32, f32),
    /// Full billboard width in metres, multiplied by `size_over_life`.
    pub base_size: f32,
    pub size_curve: Curve1,
    pub color_curve: CurveRgb,
    pub alpha_curve: Curve1,
    pub emissive: f32,
    pub lit: bool,
    pub blend: Blend,
    pub sprite: Sprite,
    pub render: RenderMode,
    pub collision: Option<Collision>,
    pub sub_emitters: Vec<SubEmitter>,
    /// Unresolved sub-emitter child names (resolved into
    /// `sub_emitters` by `resolve_links`).
    pub sub_emitter_names: Vec<(SubOn, String, u32, f32)>,
    /// Seconds per simulation frame (`1 / fps`; [`FRAME_DT`] at the
    /// default 24 fps). Set by `convert` from the scene's `fps`: the
    /// step, `rate` (particles per second), lifetimes, speeds and
    /// gravity are all in seconds, so they keep their meaning at any
    /// frame rate.
    pub frame_dt: f32,
    /// WP-H3 particle lights (`light_count` ...); None = no lights.
    pub lights: Option<ParticleLights>,
}

/// WP-H3: which living particles carry the emitter's lights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightSelect {
    /// Largest age first.
    Oldest,
    /// Largest alpha x luminance(colour) first.
    Brightest,
}

/// WP-H3: the resolved `light_*` keys of one emitter.
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleLights {
    pub count: u32,
    /// Lumens at alpha 1.
    pub intensity: f32,
    pub range: f32,
    pub radius: f32,
    /// Linear RGB; None = the particle's life colour.
    pub color: Option<[f32; 3]>,
    pub select: LightSelect,
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// Fields of the owning `[[entity]]` the emitter reads.
pub struct EntityContext<'a> {
    pub source: &'a str,
    pub name: &'a str,
    pub position: [f32; 3],
    pub rotation_deg: [f32; 3],
    pub uniform_scale: f32,
    pub size: Option<Vec<f32>>,
    pub color: Option<[u8; 3]>,
    pub seed: u64,
    pub style: &'a str,
    pub has_gameplay: bool,
    /// Directory that relative image paths (`texture`) resolve
    /// against (`None` = the process working directory).
    pub base_dir: Option<&'a std::path::Path>,
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = c / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn finite3(v: [FlexF32; 3]) -> Option<Vec3> {
    let v = Vec3::new(v[0].0, v[1].0, v[2].0);
    if v.is_finite() {
        Some(v)
    } else {
        None
    }
}

/// Validate a `[[t, v], ...]` curve: >= 1 key, t in [0, 1] strictly
/// increasing, values finite and in [lo, hi].
pub fn parse_curve1(
    keys: &[[FlexF32; 2]],
    lo: f32,
    hi: f32,
    what: &str,
    err: &dyn Fn(String) -> String,
) -> Result<Curve1, String> {
    if keys.is_empty() {
        return Err(err(format!("{what} needs at least one [t, value] key")));
    }
    let mut out = Vec::with_capacity(keys.len());
    let mut prev = -1.0f32;
    for k in keys {
        let (t, v) = (k[0].0, k[1].0);
        if !t.is_finite() || !(0.0..=1.0).contains(&t) {
            return Err(err(format!("{what} key t must be finite and in [0, 1], got {t}")));
        }
        if t <= prev {
            return Err(err(format!(
                "{what} keys must have strictly increasing t, got {t} after {prev}"
            )));
        }
        if !v.is_finite() || v < lo || v > hi {
            return Err(err(format!(
                "{what} value must be finite and in [{lo}, {hi}], got {v}"
            )));
        }
        prev = t;
        out.push((t, v));
    }
    Ok(Curve1(out))
}

fn parse_color_curve(
    keys: &[[FlexF32; 4]],
    err: &dyn Fn(String) -> String,
) -> Result<CurveRgb, String> {
    if keys.is_empty() {
        return Err(err("color_over_life needs at least one [t, r, g, b] key".into()));
    }
    let mut out = Vec::with_capacity(keys.len());
    let mut prev = -1.0f32;
    for k in keys {
        let t = k[0].0;
        if !t.is_finite() || !(0.0..=1.0).contains(&t) {
            return Err(err(format!(
                "color_over_life key t must be finite and in [0, 1], got {t}"
            )));
        }
        if t <= prev {
            return Err(err(format!(
                "color_over_life keys must have strictly increasing t, got {t} after {prev}"
            )));
        }
        let mut rgb = [0.0; 3];
        for c in 0..3 {
            let v = k[c + 1].0;
            if !v.is_finite() || !(0.0..=255.0).contains(&v) {
                return Err(err(format!(
                    "color_over_life r/g/b must be finite sRGB values in [0, 255], got {v}"
                )));
            }
            rgb[c] = srgb_to_linear(v);
        }
        prev = t;
        out.push((t, rgb));
    }
    Ok(CurveRgb(out))
}

/// Resolve one `[entity.emitter]` table. Cross-emitter references
/// (`sub_emitter.emitter`) and `follow` are resolved later, once the
/// whole scene is known (`resolve_links`, `resolve_follow`).
pub fn resolve_emitter(dto: &EmitterDto, ctx: &EntityContext) -> Result<SimEmitter, String> {
    let source = ctx.source;
    let name = ctx.name;
    let err = |m: String| format!("{source}: entity {name:?} [entity.emitter]: {m}");
    let nonneg = |v: Option<FlexF32>, what: &str, default: f32| -> Result<f32, String> {
        let v = v.map(|f| f.0).unwrap_or(default);
        if !v.is_finite() || v < 0.0 {
            return Err(err(format!("{what} must be finite and >= 0, got {v}")));
        }
        Ok(v)
    };
    let unit = |v: Option<FlexF32>, what: &str, default: f32| -> Result<f32, String> {
        let v = v.map(|f| f.0).unwrap_or(default);
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(err(format!("{what} must be finite and in [0, 1], got {v}")));
        }
        Ok(v)
    };

    if ctx.style == "wire" {
        return Err(err(
            "simulated emitters do not render in style \"wire\" (the wire pack draws meshes as lines; a billboard/ribbon mesh has no meaningful wireframe) — use pbr, toon or flat".into(),
        ));
    }

    let max_particles = dto.max_particles.unwrap_or(DEFAULT_MAX_PARTICLES);
    if !(1..=MAX_SIM_PARTICLES).contains(&max_particles) {
        return Err(err(format!(
            "max_particles must be in 1..={MAX_SIM_PARTICLES}, got {max_particles}"
        )));
    }
    let rate = nonneg(dto.rate, "rate (particles per second)", 0.0)?;
    if rate > MAX_SIM_RATE {
        return Err(err(format!(
            "rate must be <= {MAX_SIM_RATE} particles per second (the pool holds at most max_particles = {MAX_SIM_PARTICLES}), got {rate}"
        )));
    }
    let rate_frames = match dto.rate_frames {
        None => None,
        Some([a, b]) => {
            if dto.rate.is_none() {
                return Err(err(
                    "rate_frames is set without rate (it bounds continuous emission, and there is none) — set rate or remove rate_frames".into(),
                ));
            }
            if b <= a {
                return Err(err(format!(
                    "rate_frames = [start, end) needs end > start, got [{a}, {b}]"
                )));
            }
            Some((a, b))
        }
    };
    let mut bursts = Vec::new();
    let mut event_bursts = Vec::new();
    for (i, b) in dto.burst.iter().enumerate() {
        if b.count == 0 || b.count > MAX_SIM_PARTICLES {
            return Err(err(format!(
                "burst #{i}: count must be in 1..={MAX_SIM_PARTICLES}, got {}",
                b.count
            )));
        }
        match (&b.frame, &b.on_event) {
            (Some(f), None) => {
                if b.event_target.is_some() {
                    return Err(err(format!(
                        "burst #{i}: event_target is only valid with on_event"
                    )));
                }
                bursts.push(FrameBurst { frame: *f, count: b.count });
            }
            (None, Some(kind)) => {
                if kind.is_empty() {
                    return Err(err(format!("burst #{i}: on_event must be a non-empty gameplay event kind (e.g. \"died\", \"enter:zone_a\")")));
                }
                if !ctx.has_gameplay {
                    return Err(err(format!(
                        "burst #{i}: on_event = {kind:?} needs a [gameplay] table (gameplay events are the only event stream; without one the burst could never fire)"
                    )));
                }
                event_bursts.push(EventBurst {
                    kind: kind.clone(),
                    target: b.event_target.clone(),
                    count: b.count,
                });
            }
            _ => {
                return Err(err(format!(
                    "burst #{i}: give exactly one of `frame` or `on_event`"
                )));
            }
        }
    }
    let prewarm_frames = dto.prewarm_frames.unwrap_or(0);
    if prewarm_frames > 2400 {
        return Err(err(format!(
            "prewarm_frames must be in 0..=2400, got {prewarm_frames}"
        )));
    }
    let substeps = dto.substeps.unwrap_or(1);
    if !(1..=16).contains(&substeps) {
        return Err(err(format!("substeps must be in 1..=16, got {substeps}")));
    }

    let shape_name = dto.shape.as_deref().unwrap_or("point");
    let size_vals: Option<Vec<f32>> = dto
        .shape_size
        .as_ref()
        .map(|v| v.iter().map(|f| f.0).collect());
    if let Some(s) = &size_vals {
        if s.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(err(format!("shape_size values must be finite and >= 0, got {s:?}")));
        }
    }
    let shape = match shape_name {
        "point" => {
            if size_vals.is_some() {
                return Err(err("shape_size is meaningless on shape \"point\" — remove it".into()));
            }
            EmitShape::Point
        }
        "box" => match size_vals.as_deref() {
            Some([x, y, z]) => EmitShape::Box([*x, *y, *z]),
            other => {
                return Err(err(format!(
                    "shape \"box\" needs shape_size = [x, y, z] (full extents), got {other:?}"
                )))
            }
        },
        "sphere" => match size_vals.as_deref() {
            Some([r]) => EmitShape::Sphere(*r),
            other => {
                return Err(err(format!(
                    "shape \"sphere\" needs shape_size = [radius], got {other:?}"
                )))
            }
        },
        "cone" => match size_vals.as_deref() {
            Some([r]) => EmitShape::Cone(*r),
            None => EmitShape::Cone(0.0),
            other => {
                return Err(err(format!(
                    "shape \"cone\" takes shape_size = [base radius] (optional, default 0 = apex), got {other:?}"
                )))
            }
        },
        other => {
            return Err(err(format!(
                "unknown shape {other:?}; valid shapes: {VALID_SHAPES}"
            )))
        }
    };
    let direction = match dto.direction {
        None => Vec3::Y,
        Some(d) => {
            let v = finite3(d).unwrap_or(Vec3::NAN);
            let len = v.length();
            if !len.is_finite() || len == 0.0 {
                return Err(err(format!(
                    "direction must be a finite non-zero [x, y, z], got {v:?}"
                )));
            }
            v / len
        }
    };
    let spread_deg = dto.spread.map(|f| f.0).unwrap_or(0.0);
    if !spread_deg.is_finite() || !(0.0..=180.0).contains(&spread_deg) {
        return Err(err(format!(
            "spread (cone half-angle, degrees) must be finite and in [0, 180], got {spread_deg}"
        )));
    }
    let speed = match dto.speed {
        None => (1.0, 1.0),
        Some([a, b]) => {
            let (a, b) = (a.0, b.0);
            if !a.is_finite() || !b.is_finite() || a < 0.0 || b < a {
                return Err(err(format!(
                    "speed = [min, max] needs finite 0 <= min <= max (m/s), got [{a}, {b}]"
                )));
            }
            (a, b)
        }
    };
    let gravity = match dto.gravity {
        None => Vec3::ZERO,
        Some(g) => finite3(g).ok_or_else(|| err("gravity must be finite [x, y, z] (m/s^2)".into()))?,
    };
    let drag = nonneg(dto.drag, "drag (1/s)", 0.0)?;
    let lifetime = match dto.lifetime {
        None => (1.0, 1.0),
        Some([a, b]) => {
            let (a, b) = (a.0, b.0);
            if !a.is_finite() || !b.is_finite() || a <= 0.0 || b < a {
                return Err(err(format!(
                    "lifetime = [min, max] needs finite 0 < min <= max (seconds), got [{a}, {b}]"
                )));
            }
            (a, b)
        }
    };
    let base_size = match &ctx.size {
        None => DEFAULT_SIM_SIZE,
        Some(s) if s.len() == 1 && s[0].is_finite() && s[0] > 0.0 => s[0],
        Some(s) => {
            return Err(err(format!(
                "entity size must be [s] with s finite and > 0 (billboard width / ribbon width scale in metres), got {s:?}"
            )))
        }
    } * ctx.uniform_scale;
    let size_curve = match &dto.size_over_life {
        None => Curve1::constant(1.0),
        Some(k) => parse_curve1(k, 0.0, 1000.0, "size_over_life", &err)?,
    };
    let color_curve = match (&dto.color_over_life, ctx.color) {
        (Some(_), Some(_)) => {
            return Err(err(
                "both entity `color` and color_over_life are set — they are the same channel; give one".into(),
            ))
        }
        (Some(k), None) => parse_color_curve(k, &err)?,
        (None, c) => {
            let c = c.unwrap_or([255, 255, 255]);
            CurveRgb(vec![(
                0.0,
                [
                    srgb_to_linear(c[0] as f32),
                    srgb_to_linear(c[1] as f32),
                    srgb_to_linear(c[2] as f32),
                ],
            )])
        }
    };
    let alpha_curve = match &dto.alpha_over_life {
        None => Curve1::constant(1.0),
        Some(k) => parse_curve1(k, 0.0, 1.0, "alpha_over_life", &err)?,
    };
    let lit = dto.lit.unwrap_or(false);
    if lit && ctx.style != "pbr" {
        return Err(err(format!(
            "lit = true needs style \"pbr\" (a lit emitter is PBR-shaded; the {} shader has no particle lighting path) — remove lit or switch to pbr",
            ctx.style
        )));
    }
    if lit && dto.emissive.is_some() {
        return Err(err(
            "emissive is the radiance multiplier of an UNLIT emitter; with lit = true the particles are PBR-shaded albedo and the key has nothing to scale — remove one".into(),
        ));
    }
    let emissive = nonneg(dto.emissive, "emissive", 1.0)?;
    let blend = match dto.blend.as_deref().unwrap_or("alpha") {
        "opaque" => Blend::Opaque,
        "alpha" => Blend::Alpha,
        "additive" => Blend::Additive,
        other => return Err(err(format!("unknown blend {other:?}; valid: {VALID_BLENDS}"))),
    };
    let sprite = match dto.sprite.as_deref().unwrap_or("square") {
        "square" => Sprite::Square,
        "disc" => Sprite::Disc,
        "soft" => Sprite::Soft,
        other => return Err(err(format!("unknown sprite {other:?}; valid: {VALID_SPRITES}"))),
    };
    if blend == Blend::Opaque && dto.alpha_over_life.is_some() {
        return Err(err(
            "alpha_over_life has no effect with blend = \"opaque\" (opaque particles ignore alpha) — use blend = \"alpha\" or \"additive\", or remove alpha_over_life".into(),
        ));
    }

    // Render mode + ribbon knobs.
    let render_name = dto.render.as_deref().unwrap_or("billboard");
    let ribbon_keys_set = dto.ribbon_source.is_some()
        || dto.ribbon_segments.is_some()
        || dto.ribbon_history.is_some()
        || dto.ribbon_min_distance.is_some()
        || dto.ribbon_width.is_some()
        || dto.ribbon_fade.is_some()
        || dto.ribbon_facing.is_some()
        || dto.ribbon_axis.is_some();
    let render = match render_name {
        "billboard" => {
            if ribbon_keys_set {
                return Err(err(
                    "ribbon_* keys are set but render = \"billboard\" — set render = \"ribbon\" or remove them".into(),
                ));
            }
            RenderMode::Billboard
        }
        "ribbon" => {
            let source = match dto.ribbon_source.as_deref().unwrap_or("particles") {
                "particles" => RibbonSource::Particles,
                "emitter" => RibbonSource::Emitter,
                other => {
                    return Err(err(format!(
                        "unknown ribbon_source {other:?}; valid: {VALID_RIBBON_SOURCES}"
                    )))
                }
            };
            let segments = dto.ribbon_segments.unwrap_or(16);
            if !(2..=MAX_RIBBON_SEGMENTS).contains(&segments) {
                return Err(err(format!(
                    "ribbon_segments (points per strip) must be in 2..={MAX_RIBBON_SEGMENTS}, got {segments}"
                )));
            }
            let history = dto.ribbon_history.unwrap_or(segments);
            if !(1..=4096).contains(&history) {
                return Err(err(format!(
                    "ribbon_history (frames of history a strip may span) must be in 1..=4096, got {history}"
                )));
            }
            let min_distance = nonneg(dto.ribbon_min_distance, "ribbon_min_distance", 0.0)?;
            let width = match &dto.ribbon_width {
                None => Curve1::constant(1.0),
                Some(k) => parse_curve1(k, 0.0, 1000.0, "ribbon_width", &err)?,
            };
            let fade = match &dto.ribbon_fade {
                None => Curve1::constant(1.0),
                Some(k) => parse_curve1(k, 0.0, 1.0, "ribbon_fade", &err)?,
            };
            if blend == Blend::Opaque && dto.ribbon_fade.is_some() {
                return Err(err(
                    "ribbon_fade has no effect with blend = \"opaque\" — use alpha or additive, or remove ribbon_fade".into(),
                ));
            }
            let facing = match dto.ribbon_facing.as_deref().unwrap_or("camera") {
                "camera" => {
                    if dto.ribbon_axis.is_some() {
                        return Err(err(
                            "ribbon_axis is only valid with ribbon_facing = \"axis\"".into(),
                        ));
                    }
                    RibbonFacing::Camera
                }
                "axis" => {
                    let a = dto
                        .ribbon_axis
                        .and_then(finite3)
                        .ok_or_else(|| err("ribbon_facing = \"axis\" needs ribbon_axis = [x, y, z]".into()))?;
                    let len = a.length();
                    if len == 0.0 {
                        return Err(err("ribbon_axis must be non-zero".into()));
                    }
                    RibbonFacing::Axis(a / len)
                }
                other => {
                    return Err(err(format!(
                        "unknown ribbon_facing {other:?}; valid: {VALID_RIBBON_FACINGS}"
                    )))
                }
            };
            if source == RibbonSource::Emitter && dto.follow.is_none() {
                return Err(err(
                    "ribbon_source = \"emitter\" draws the emitter's own path, which needs `follow = \"<entity>\"` (a static emitter has no path)".into(),
                ));
            }
            if source == RibbonSource::Emitter
                && (rate > 0.0 || !bursts.is_empty() || !event_bursts.is_empty())
            {
                return Err(err(
                    "ribbon_source = \"emitter\" draws ONE strip along the emitter's own path and emits no particles — remove rate / [[entity.emitter.burst]] (or use ribbon_source = \"particles\" for a trail per particle)".into(),
                ));
            }
            RenderMode::Ribbon(RibbonSettings {
                source,
                segments,
                history,
                min_distance,
                width,
                fade,
                facing,
            })
        }
        other => return Err(err(format!("unknown render {other:?}; valid: {VALID_RENDERS}"))),
    };

    // Collision.
    // collide_with: names only — resolution happens after the loop.
    let mut collide_with_names: Vec<String> = Vec::new();
    for (i, n) in dto.collide_with.iter().enumerate() {
        if n.trim().is_empty() {
            return Err(err(format!("collide_with #{i}: names must be non-empty")));
        }
        if n != n.trim() {
            return Err(err(format!("collide_with #{i}: names must not have leading or trailing whitespace")));
        }
        if collide_with_names.iter().any(|x| x == n) {
            return Err(err(format!("collide_with #{i}: duplicate name {n:?}")));
        }
        collide_with_names.push(n.clone());
    }
    let collide_ground = dto.collide_ground.unwrap_or(false);
    if dto.ground_height.is_some() && !collide_ground {
        return Err(err("ground_height is set without collide_ground = true".into()));
    }
    let mut colliders = Vec::new();
    if collide_ground {
        let h = dto.ground_height.map(|f| f.0).unwrap_or(0.0);
        if !h.is_finite() {
            return Err(err(format!("ground_height must be finite, got {h}")));
        }
        colliders.push(SimCollider::Plane {
            point: Vec3::new(0.0, h, 0.0),
            normal: Vec3::Y,
        });
    }
    for (i, c) in dto.collider.iter().enumerate() {
        let center = match c.center {
            None => {
                return Err(err(format!("collider #{i}: center = [x, y, z] is required")))
            }
            Some(v) => finite3(v).ok_or_else(|| err(format!("collider #{i}: center must be finite")))?,
        };
        let col = match c.shape.as_str() {
            "plane" => {
                if c.size.is_some() || c.radius.is_some() || c.rotation.is_some() {
                    return Err(err(format!("collider #{i} (plane): only center + normal are valid")));
                }
                let n = c
                    .normal
                    .and_then(finite3)
                    .ok_or_else(|| err(format!("collider #{i} (plane): normal = [x, y, z] is required")))?;
                if n.length() == 0.0 {
                    return Err(err(format!("collider #{i} (plane): normal must be non-zero")));
                }
                SimCollider::Plane { point: center, normal: n.normalize() }
            }
            "box" => {
                if c.normal.is_some() || c.radius.is_some() {
                    return Err(err(format!("collider #{i} (box): only center + size + rotation are valid")));
                }
                let s = c
                    .size
                    .and_then(finite3)
                    .ok_or_else(|| err(format!("collider #{i} (box): size = [x, y, z] (full extents) is required")))?;
                if s.min_element() <= 0.0 {
                    return Err(err(format!("collider #{i} (box): size must be > 0 on every axis")));
                }
                let rotation = match c.rotation {
                    None => Quat::IDENTITY,
                    Some(r) => {
                        let r = finite3(r).ok_or_else(|| err(format!("collider #{i} (box): rotation must be finite")))?;
                        Quat::from_euler(EulerRot::XYZ, r.x.to_radians(), r.y.to_radians(), r.z.to_radians())
                    }
                };
                SimCollider::Box { center, half: s * 0.5, rotation }
            }
            "sphere" => {
                if c.normal.is_some() || c.size.is_some() || c.rotation.is_some() {
                    return Err(err(format!("collider #{i} (sphere): only center + radius are valid")));
                }
                let r = c.radius.map(|f| f.0).unwrap_or(f32::NAN);
                if !r.is_finite() || r <= 0.0 {
                    return Err(err(format!("collider #{i} (sphere): radius must be finite and > 0")));
                }
                SimCollider::Sphere { center, radius: r }
            }
            other => {
                return Err(err(format!(
                    "collider #{i}: unknown shape {other:?}; valid: {VALID_COLLIDER_SHAPES}"
                )))
            }
        };
        colliders.push(col);
    }
    let response_keys = dto.bounce.is_some() || dto.friction.is_some() || dto.kill_on_hit.is_some();
    // collide_with names resolve after the loop (targets may be
    // declared later); a non-empty list means this emitter WILL
    // collide, so the Collision exists now with an empty vec.
    let will_collide = !collide_with_names.is_empty();
    let collision = if colliders.is_empty() && !will_collide {
        if response_keys {
            return Err(err(
                "bounce / friction / kill_on_hit are set but nothing collides — add collide_ground = true or a [[entity.emitter.collider]]".into(),
            ));
        }
        None
    } else {
        Some(Collision {
            colliders,
            bounce: unit(dto.bounce, "bounce", 0.5)?,
            friction: unit(dto.friction, "friction", 0.0)?,
            kill_on_hit: dto.kill_on_hit.unwrap_or(false),
        })
    };

    let mut sub_emitter_names = Vec::new();
    for (i, s) in dto.sub_emitter.iter().enumerate() {
        let on = match s.on.as_str() {
            "collision" => {
                if collision.is_none() {
                    return Err(err(format!(
                        "sub_emitter #{i}: on = \"collision\" but nothing collides (add collide_ground or a collider)"
                    )));
                }
                SubOn::Collision
            }
            "death" => SubOn::Death,
            other => {
                return Err(err(format!(
                    "sub_emitter #{i}: unknown on {other:?}; valid: {VALID_SUB_ON}"
                )))
            }
        };
        if s.count == 0 || s.count > 256 {
            return Err(err(format!("sub_emitter #{i}: count must be in 1..=256, got {}", s.count)));
        }
        let inherit = s.inherit_velocity.map(|f| f.0).unwrap_or(0.0);
        if !inherit.is_finite() || !(0.0..=1.0).contains(&inherit) {
            return Err(err(format!(
                "sub_emitter #{i}: inherit_velocity must be finite and in [0, 1], got {inherit}"
            )));
        }
        if s.emitter == name {
            return Err(err(format!(
                "sub_emitter #{i}: an emitter cannot be its own sub-emitter (unbounded recursion)"
            )));
        }
        sub_emitter_names.push((on, s.emitter.clone(), s.count, inherit));
    }

    // WP8 follow modes.
    let follow_rotation = dto.follow_rotation.unwrap_or(false);
    let follow_scale = dto.follow_scale.unwrap_or(false);
    let follow_local = match dto.follow_space.as_deref() {
        None | Some("world") => false,
        Some("local") => true,
        Some(other) => {
            return Err(err(format!(
                "unknown follow_space {other:?}; valid: {VALID_FOLLOW_SPACES}"
            )))
        }
    };
    if dto.follow.is_none() {
        for (set, key) in [
            (dto.follow_rotation.is_some(), "follow_rotation"),
            (dto.follow_scale.is_some(), "follow_scale"),
            (dto.follow_space.is_some(), "follow_space"),
        ] {
            if set {
                return Err(err(format!(
                    "{key} is set without follow — it says how the emitter follows an entity; set follow = \"<entity>\" or remove {key}"
                )));
            }
        }
    }
    let path_ribbon = matches!(&render, RenderMode::Ribbon(r) if r.source == RibbonSource::Emitter);
    if path_ribbon && (follow_rotation || follow_scale || follow_local) {
        return Err(err(
            "follow_rotation / follow_scale / follow_space shape how particles are emitted, and ribbon_source = \"emitter\" emits none (it draws the followed path itself) — remove them".into(),
        ));
    }
    if follow_local && collision.is_some() {
        return Err(err(
            "follow_space = \"local\" moves the particles with the followed entity, but colliders (collide_ground / [[entity.emitter.collider]] / collide_with) are world space — use follow_space = \"world\" or remove the collision keys".into(),
        ));
    }
    if follow_local && !sub_emitter_names.is_empty() {
        return Err(err(
            "follow_space = \"local\" cannot drive sub_emitters (their spawn positions are world space) — use follow_space = \"world\" or remove the sub_emitter tables".into(),
        ));
    }

    // WP8 soft particles.
    let soft_distance = nonneg(dto.soft_distance, "soft_distance (world units)", 0.0)?;
    if soft_distance > 0.0 && blend == Blend::Opaque {
        return Err(err(
            "soft_distance fades alpha where particles meet geometry, and blend = \"opaque\" ignores alpha — use blend = \"alpha\" or \"additive\", or remove soft_distance".into(),
        ));
    }
    if soft_distance > MAX_SOFT_DISTANCE {
        return Err(err(format!(
            "soft_distance must be <= {MAX_SOFT_DISTANCE} world units, got {soft_distance}"
        )));
    }

    // WP8 texture + flipbook.
    let texture = match &dto.texture {
        None => None,
        Some(path) => {
            if dto.sprite.is_some() {
                return Err(err(
                    "texture and sprite are both set — sprite is the generated mask used when there is no texture; give one".into(),
                ));
            }
            if path.trim().is_empty() {
                return Err(err("texture must be a non-empty image path".into()));
            }
            let resolved = match ctx.base_dir {
                Some(b) => b.join(path),
                None => std::path::PathBuf::from(path),
            };
            let pixels = crate::texture::decode_file(&resolved).map_err(|e| {
                err(format!(
                    "texture {path:?}: {e} (texture paths resolve relative to the directory of the file that declares them)"
                ))
            })?;
            Some(SimTexture { path: path.clone(), resolved, pixels: std::sync::Arc::new(pixels) })
        }
    };
    let flipbook_keys = dto.flipbook_fps.is_some() || dto.flipbook_mode.is_some();
    let flipbook = match dto.flipbook {
        None => {
            if flipbook_keys {
                return Err(err(
                    "flipbook_fps / flipbook_mode are set without flipbook = [columns, rows] — add flipbook or remove them".into(),
                ));
            }
            None
        }
        Some([columns, rows]) => {
            let Some(tex) = &texture else {
                return Err(err(
                    "flipbook = [columns, rows] cuts a sprite sheet into cells, and there is no texture — set texture = \"<image path>\"".into(),
                ));
            };
            if !(1..=MAX_FLIPBOOK_EDGE).contains(&columns) || !(1..=MAX_FLIPBOOK_EDGE).contains(&rows) {
                return Err(err(format!(
                    "flipbook = [columns, rows] needs both in 1..={MAX_FLIPBOOK_EDGE}, got [{columns}, {rows}]"
                )));
            }
            if columns * rows < 2 {
                return Err(err(
                    "flipbook = [1, 1] has a single cell (nothing to animate) — remove flipbook or give more cells".into(),
                ));
            }
            let (w, h) = (tex.pixels.width, tex.pixels.height);
            if w % columns != 0 || h % rows != 0 {
                return Err(err(format!(
                    "flipbook = [{columns}, {rows}] does not divide the {w}x{h} texture into whole-pixel cells — the width must be a multiple of columns and the height of rows"
                )));
            }
            if matches!(render, RenderMode::Ribbon(_)) {
                return Err(err(
                    "flipbook animates billboard quads; a ribbon's UVs run along the strip — use render = \"billboard\" or remove flipbook".into(),
                ));
            }
            let mode = match dto.flipbook_mode.as_deref().unwrap_or("loop") {
                "loop" => FlipbookMode::Loop,
                "once" => FlipbookMode::Once,
                "lifetime" => FlipbookMode::Lifetime,
                other => {
                    return Err(err(format!(
                        "unknown flipbook_mode {other:?}; valid: {VALID_FLIPBOOK_MODES}"
                    )))
                }
            };
            let fps = match (mode, dto.flipbook_fps) {
                (FlipbookMode::Lifetime, Some(_)) => {
                    return Err(err(
                        "flipbook_fps has no effect with flipbook_mode = \"lifetime\" (the sheet is stretched over each particle's life) — remove flipbook_fps or use loop / once".into(),
                    ))
                }
                (FlipbookMode::Lifetime, None) => 0.0,
                (_, None) => {
                    return Err(err(
                        "flipbook_mode loop / once needs flipbook_fps (sheet cells per second, > 0)".into(),
                    ))
                }
                (_, Some(f)) => {
                    let f = f.0;
                    if !f.is_finite() || f <= 0.0 || f > 1000.0 {
                        return Err(err(format!(
                            "flipbook_fps (sheet cells per second) must be finite and in (0, 1000], got {f}"
                        )));
                    }
                    f
                }
            };
            // Cell rectangles: Bevy's own grid atlas layout.
            let layout = bevy::image::TextureAtlasLayout::from_grid(
                UVec2::new(w / columns, h / rows),
                columns,
                rows,
                None,
                None,
            );
            let size = layout.size.as_vec2();
            let cells = layout
                .textures
                .iter()
                .map(|r| {
                    let (a, b) = (r.min.as_vec2() / size, r.max.as_vec2() / size);
                    [a.x, a.y, b.x, b.y]
                })
                .collect();
            Some(Flipbook { columns, rows, fps, mode, cells })
        }
    };

    if rate == 0.0 && bursts.is_empty() && event_bursts.is_empty() {
        // A child-only emitter (fed by another emitter's
        // sub_emitter) is legal; resolve_links proves something feeds
        // it, otherwise the emitter would never emit.
    }

    let lights = resolve_particle_lights(dto, max_particles, path_ribbon).map_err(err)?;

    let r = ctx.rotation_deg;
    let rotation = Quat::from_euler(
        EulerRot::XYZ,
        r[0].to_radians(),
        r[1].to_radians(),
        r[2].to_radians(),
    );
    Ok(SimEmitter {
        name: name.to_string(),
        origin: Vec3::from_array(ctx.position),
        rotation,
        follow: None,
        follow_name: dto.follow.clone(),
        follow_rotation,
        follow_scale,
        follow_local,
        soft_distance,
        texture,
        flipbook,
        fps: (24, 1),
        seed: ctx.seed,
        max_particles,
        rate,
        rate_frames,
        bursts,
        event_bursts,
        prewarm_frames,
        substeps,
        shape,
        direction,
        spread_deg,
        speed,
        gravity,
        drag,
        lifetime,
        base_size,
        size_curve,
        color_curve,
        alpha_curve,
        emissive,
        lit,
        blend,
        sprite,
        render,
        collision,
        sub_emitters: Vec::new(),
        sub_emitter_names,
        collide_with_names,
        frame_dt: FRAME_DT,
        lights,
    })
}

/// WP-H3: validate the `light_*` keys (all absent = no lights).
fn resolve_particle_lights(
    dto: &EmitterDto,
    max_particles: u32,
    path_ribbon: bool,
) -> Result<Option<ParticleLights>, String> {
    let Some(count) = dto.light_count else {
        for (k, set) in [
            ("light_intensity", dto.light_intensity.is_some()),
            ("light_range", dto.light_range.is_some()),
            ("light_radius", dto.light_radius.is_some()),
            ("light_color", dto.light_color.is_some()),
            ("light_select", dto.light_select.is_some()),
        ] {
            if set {
                return Err(format!("{k} is set without light_count — it describes the particle lights; set light_count or remove {k}"));
            }
        }
        return Ok(None);
    };
    if path_ribbon {
        return Err("light_count lights particles, and ribbon_source = \"emitter\" emits none — remove the light_* keys or use ribbon_source = \"particles\"".into());
    }
    if !(1..=MAX_PARTICLE_LIGHTS).contains(&count) {
        return Err(format!("light_count must be in 1..={MAX_PARTICLE_LIGHTS}, got {count}"));
    }
    if count > max_particles {
        return Err(format!(
            "light_count = {count} is more than max_particles = {max_particles}: the extra lights could never carry a particle — lower light_count"
        ));
    }
    let Some(intensity) = dto.light_intensity.map(|v| v.0) else {
        return Err("light_count needs light_intensity (lumens per light at particle alpha 1)".into());
    };
    if !intensity.is_finite() || intensity < 0.0 {
        return Err(format!("light_intensity must be finite and >= 0 (lumens), got {intensity}"));
    }
    let Some(range) = dto.light_range.map(|v| v.0) else {
        return Err("light_count needs light_range (metres; Bevy's 20 m default would put every spark light in most clusters)".into());
    };
    if !range.is_finite() || range <= 0.0 {
        return Err(format!("light_range must be finite and > 0 metres, got {range}"));
    }
    let radius = dto.light_radius.map(|v| v.0).unwrap_or(0.0);
    if !radius.is_finite() || radius < 0.0 {
        return Err(format!("light_radius must be finite and >= 0 metres, got {radius}"));
    }
    let color = dto.light_color.map(|c| {
        [
            srgb_to_linear(c[0] as f32),
            srgb_to_linear(c[1] as f32),
            srgb_to_linear(c[2] as f32),
        ]
    });
    let select = match dto.light_select.as_deref() {
        None | Some("oldest") => LightSelect::Oldest,
        Some("brightest") => LightSelect::Brightest,
        Some(other) => {
            return Err(format!("unknown light_select {other:?}; valid: {VALID_LIGHT_SELECTS}"))
        }
    };
    Ok(Some(ParticleLights { count, intensity, range, radius, color, select }))
}

/// WP-H3 selection, a pure function of the pool at `frame`: the lit
/// particles of one emitter as (world position, linear colour, alpha)
/// in slot order. Rule: sort the living particles by the
/// `light_select` key, largest first (`oldest`: age; `brightest`:
/// alpha x Rec. 709 luminance of the light colour), ties by pool index
/// (spawn order among the living), and keep the first `light_count`.
pub fn particle_light_slots(e: &SimEmitter, st: &EmitterState, frame: u32) -> Vec<(Vec3, [f32; 3], f32)> {
    let Some(l) = &e.lights else {
        return Vec::new();
    };
    let map = if e.follow_local { emitter_frame(e, frame as f32) } else { None };
    let mut cands: Vec<(usize, f32, Vec3, [f32; 3], f32)> = st
        .particles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            let c = life_color(e, t);
            let rgb = l.color.unwrap_or([c[0], c[1], c[2]]);
            let alpha = c[3].clamp(0.0, 1.0);
            let key = match l.select {
                LightSelect::Oldest => p.age,
                LightSelect::Brightest => {
                    alpha * (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2])
                }
            };
            let pos = match map {
                Some((tr, r, s)) => tr + r * (s * p.pos),
                None => p.pos,
            };
            (i, key, pos, rgb, alpha)
        })
        .collect();
    cands.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    cands.truncate(l.count as usize);
    cands.into_iter().map(|(_, _, p, c, a)| (p, c, a)).collect()
}

/// Resolve sub-emitter names to indices, and prove every emitter has
/// a way to emit (rate, a burst, or a parent feeding it). Cycles are
/// legal only if bounded — they are not (each child spawn can spawn
/// again), so any cycle is a hard error.
pub fn resolve_links(emitters: &mut [SimEmitter], source: &str) -> Result<(), String> {
    let names: Vec<String> = emitters.iter().map(|e| e.name.clone()).collect();
    for e in emitters.iter_mut() {
        let mut subs = Vec::new();
        for (on, child, count, inherit) in &e.sub_emitter_names {
            let Some(idx) = names.iter().position(|n| n == child) else {
                return Err(format!(
                    "{source}: entity {:?} [entity.emitter] sub_emitter: emitter {child:?} is not a simulated emitter (an [[entity]] kind = \"particles\" with an [entity.emitter] table); simulated emitters: {}",
                    e.name,
                    if names.is_empty() { "(none)".into() } else { names.join(", ") }
                ));
            };
            subs.push(SubEmitter { on: *on, child: idx, count: *count, inherit_velocity: *inherit });
        }
        e.sub_emitters = subs;
    }
    // Cycle check (DFS over the child graph, deterministic order).
    fn visit(i: usize, e: &[SimEmitter], state: &mut [u8]) -> Option<usize> {
        if state[i] == 1 {
            return Some(i);
        }
        if state[i] == 2 {
            return None;
        }
        state[i] = 1;
        for s in &e[i].sub_emitters {
            if let Some(c) = visit(s.child, e, state) {
                return Some(c);
            }
        }
        state[i] = 2;
        None
    }
    let mut state = vec![0u8; emitters.len()];
    for i in 0..emitters.len() {
        if let Some(c) = visit(i, emitters, &mut state) {
            return Err(format!(
                "{source}: simulated emitter {:?}: sub_emitter chain forms a cycle (through {:?}) — every child spawn would spawn again without bound",
                emitters[i].name, emitters[c].name
            ));
        }
    }
    for i in 0..emitters.len() {
        let e = &emitters[i];
        let fed = emitters.iter().any(|p| p.sub_emitters.iter().any(|s| s.child == i));
        let path_ribbon =
            matches!(&e.render, RenderMode::Ribbon(r) if r.source == RibbonSource::Emitter);
        if fed && e.follow_local {
            return Err(format!(
                "{source}: entity {:?} [entity.emitter]: follow_space = \"local\" emitter cannot be a sub_emitter target (sub-emitter spawns are placed at world-space event positions) — use follow_space = \"world\" on it",
                e.name
            ));
        }
        if path_ribbon {
            if fed {
                return Err(format!(
                    "{source}: entity {:?} [entity.emitter]: an emitter-path ribbon (ribbon_source = \"emitter\") emits no particles, so it cannot be a sub_emitter target",
                    e.name
                ));
            }
            continue;
        }
        if e.rate == 0.0 && e.bursts.is_empty() && e.event_bursts.is_empty() && !fed {
            return Err(format!(
                "{source}: entity {:?} [entity.emitter]: the emitter never emits (rate is 0, no [[entity.emitter.burst]], and no other emitter names it as a sub_emitter) — it would be a silent no-op",
                e.name
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Simulation (pure)
// ---------------------------------------------------------------------------

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn rng01(state: &mut u64) -> f32 {
    (splitmix64(state) >> 40) as f32 / 16_777_216.0
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimParticle {
    pub pos: Vec3,
    pub vel: Vec3,
    pub age: f32,
    pub life: f32,
    /// Birth time in frames (fractional for rate spawns spread across
    /// a step). The flipbook reads the exact age `frame - born` from
    /// it; the simulation itself keeps integrating `age`.
    pub born: f64,
    /// Ribbon history (oldest first), with the step each sample was
    /// taken at. Empty unless the emitter renders particle ribbons.
    pub history: Vec<(i64, Vec3)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmitterState {
    pub particles: Vec<SimParticle>,
    /// Spawn serial: every spawn (kept or dropped) consumes one, so the
    /// random stream of a particle never depends on pool occupancy.
    pub serial: u64,
}

/// One gameplay event, as the simulation sees it.
#[derive(Clone, Debug)]
pub struct SimEvent {
    pub tick: u32,
    pub kind: String,
    pub target: String,
}

/// The whole simulated-particle world: every emitter's pool, stepped
/// together (sub-emitters cross emitters).
#[derive(Clone, Debug, PartialEq)]
pub struct SimWorld {
    /// The last step processed; `None` = nothing processed yet.
    pub step: Option<i64>,
    pub emitters: Vec<EmitterState>,
}

impl SimWorld {
    pub fn new(n: usize) -> Self {
        SimWorld {
            step: None,
            emitters: vec![EmitterState::default(); n],
        }
    }
}

/// The emitter position at (possibly fractional, possibly negative)
/// frame `t`.
pub fn emitter_position(e: &SimEmitter, t: f32) -> Vec3 {
    match &e.follow {
        None => e.origin,
        Some(f) if !f.chain.is_empty() => {
            let (tr, r, s) = follow_trs(&f.chain, t);
            if e.follow_rotation || e.follow_scale {
                let r = if e.follow_rotation { r } else { Quat::IDENTITY };
                let s = if e.follow_scale { s } else { Vec3::ONE };
                tr + r * (s * e.origin)
            } else {
                tr + e.origin
            }
        }
        Some(f) => {
            let base = match &f.track {
                None => f.base,
                Some(track) => {
                    let t = t.max(0.0);
                    let a = t.floor();
                    let u = t - a;
                    let pa = track.sample_vec3(a as u32).unwrap_or(f.base);
                    if u == 0.0 {
                        pa
                    } else {
                        let pb = track.sample_vec3(a as u32 + 1).unwrap_or(f.base);
                        pa.lerp(pb, u)
                    }
                }
            };
            base + e.origin
        }
    }
}

/// Local transform of one follow-chain entity at integer frame `f`:
/// the spawn transform with each animated channel replaced by its
/// track sample, exactly as `apply_timeline` (translation,
/// rotation_euler: absolute XYZ Euler radians) and the param system
/// (`entity.<name>.scale`) write them.
fn node_local(n: &FollowNode, f: u32) -> Transform {
    let translation = n
        .translation
        .as_ref()
        .and_then(|t| t.sample_vec3(f))
        .unwrap_or(n.position);
    let rotation = n
        .rotation_euler
        .as_ref()
        .and_then(|t| t.sample_vec3(f))
        .map(|e| Quat::from_euler(EulerRot::XYZ, e.x, e.y, e.z))
        .unwrap_or(n.rotation);
    let scale = n
        .scale_track
        .as_ref()
        .and_then(|t| t.sample_vec3(f))
        .unwrap_or(n.scale);
    Transform { translation, rotation, scale }
}

/// World transform of the followed entity at integer frame `f`,
/// composed root to target with Bevy's `GlobalTransform` exactly as
/// Bevy's transform propagation does (`GlobalTransform::from(root)`,
/// then `parent.mul_transform(child_local)` down the chain). A pure
/// function of the frame, so a re-stepped or sharded simulation sees
/// the same transform the full render's `GlobalTransform` had — the
/// runtime `GlobalTransform` component itself only exists for the
/// frame being rendered, not for the past steps a shard re-simulates.
pub fn follow_global(chain: &[FollowNode], f: u32) -> GlobalTransform {
    let mut it = chain.iter().rev();
    let root = it.next().expect("follow chain is non-empty");
    let mut g = GlobalTransform::from(node_local(root, f));
    for n in it {
        g = g.mul_transform(node_local(n, f));
    }
    g
}

/// (translation, rotation, scale) of the followed entity at frame `t`
/// (fractional between frames, clamped at 0 like the position-only
/// path): integer frames are exact; in between, translation and scale
/// are lerped and rotation slerped between the two neighbouring
/// frames' world transforms.
pub fn follow_trs(chain: &[FollowNode], t: f32) -> (Vec3, Quat, Vec3) {
    let t = t.max(0.0);
    let a = t.floor();
    let u = t - a;
    let (sa, ra, ta) = follow_global(chain, a as u32).to_scale_rotation_translation();
    if u == 0.0 {
        return (ta, ra, sa);
    }
    let (sb, rb, tb) = follow_global(chain, a as u32 + 1).to_scale_rotation_translation();
    (ta.lerp(tb, u), ra.slerp(rb, u), sa.lerp(sb, u))
}

/// The emitter frame at frame `t` for `follow_rotation` /
/// `follow_scale` / `follow_space = "local"`: translation = the
/// followed entity's world translation, rotation / scale = its world
/// rotation / scale when the matching flag is on (identity / one
/// otherwise). `None` for an emitter that uses none of the three.
pub fn emitter_frame(e: &SimEmitter, t: f32) -> Option<(Vec3, Quat, Vec3)> {
    if !(e.follow_rotation || e.follow_scale || e.follow_local) {
        return None;
    }
    let f = e.follow.as_ref()?;
    let (tr, r, s) = follow_trs(&f.chain, t);
    Some((
        tr,
        if e.follow_rotation { r } else { Quat::IDENTITY },
        if e.follow_scale { s } else { Vec3::ONE },
    ))
}

/// Where a spawn is placed.
#[derive(Clone, Copy, Debug)]
enum Placement {
    /// World point the emitter shape is centred on (the pre-WP8 path:
    /// shape offset and velocity rotated by the emitter rotation only).
    At(Vec3),
    /// WP8 world-space follow with rotation / scale: the emitter's
    /// local placement (origin offset + entity rotation + shape) is
    /// mapped through the followed entity's frame.
    Frame(Vec3, Quat, Vec3),
    /// WP8 `follow_space = "local"`: the particle lives in the emitter
    /// frame; it is mapped to world only when the mesh is built.
    Local,
}

fn placement_at(e: &SimEmitter, t: f32) -> Placement {
    if e.follow_local {
        return Placement::Local;
    }
    match emitter_frame(e, t) {
        Some((tr, r, s)) => Placement::Frame(tr, r, s),
        None => Placement::At(emitter_position(e, t)),
    }
}

fn spawn_one(
    e: &SimEmitter,
    emitter_idx: usize,
    serial: u64,
    place: Placement,
    extra_vel: Vec3,
    born: f64,
) -> SimParticle {
    let mut st = e.seed
        ^ (emitter_idx as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (serial + 1).wrapping_mul(0xD1B5_4A32_D192_ED03);
    // Shape offset (local), three draws always consumed.
    let (r0, r1, r2) = (rng01(&mut st), rng01(&mut st), rng01(&mut st));
    let local = match e.shape {
        EmitShape::Point => Vec3::ZERO,
        EmitShape::Box(s) => Vec3::new((r0 - 0.5) * s[0], (r1 - 0.5) * s[1], (r2 - 0.5) * s[2]),
        EmitShape::Sphere(r) => {
            // Uniform in the ball: direction from (r0, r1), radius cbrt(r2).
            let z = 1.0 - 2.0 * r0;
            let phi = std::f32::consts::TAU * r1;
            let s = (1.0 - z * z).max(0.0).sqrt();
            Vec3::new(s * phi.cos(), z, s * phi.sin()) * (r * r2.cbrt())
        }
        EmitShape::Cone(r) => {
            // Uniform on the base disc perpendicular to `direction`.
            let (t1, t2) = e.direction.any_orthonormal_pair();
            let rad = r * r0.sqrt();
            let phi = std::f32::consts::TAU * r1;
            (t1 * phi.cos() + t2 * phi.sin()) * rad
        }
    };
    // Direction inside the cone of half-angle `spread` around
    // `direction`: uniform over the spherical cap.
    let (d0, d1) = (rng01(&mut st), rng01(&mut st));
    let cos_max = e.spread_deg.to_radians().cos();
    let cos_t = 1.0 - d0 * (1.0 - cos_max);
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    let phi = std::f32::consts::TAU * d1;
    let (t1, t2) = e.direction.any_orthonormal_pair();
    let dir_local = e.direction * cos_t + (t1 * phi.cos() + t2 * phi.sin()) * sin_t;
    let sp = e.speed.0 + (e.speed.1 - e.speed.0) * rng01(&mut st);
    let life = e.lifetime.0 + (e.lifetime.1 - e.lifetime.0) * rng01(&mut st);
    let (pos, vel) = match place {
        Placement::At(at) => (at + e.rotation * local, e.rotation * dir_local * sp + extra_vel),
        Placement::Frame(tr, r, s) => {
            let lp = e.origin + e.rotation * local;
            (tr + r * (s * lp), r * (e.rotation * dir_local) * sp + extra_vel)
        }
        Placement::Local => (e.origin + e.rotation * local, e.rotation * dir_local * sp + extra_vel),
    };
    let mut p = SimParticle { pos, vel, age: 0.0, life, born, history: Vec::new() };
    if matches!(&e.render, RenderMode::Ribbon(r) if r.source == RibbonSource::Particles) {
        p.history.push((i64::MIN, pos));
    }
    p
}

/// Signed distance + outward normal of `p` against a collider
/// (negative = inside / below).
fn collider_sdf(c: &SimCollider, p: Vec3) -> (f32, Vec3) {
    match *c {
        SimCollider::Plane { point, normal } => ((p - point).dot(normal), normal),
        SimCollider::Sphere { center, radius } => {
            let d = p - center;
            let len = d.length();
            let n = if len > 0.0 { d / len } else { Vec3::Y };
            (len - radius, n)
        }
        SimCollider::Box { center, half, rotation } => {
            // Rotate the point into the box's local space; the AABB
            // SDF below is unchanged, and the normal rotates back.
            let d = rotation.inverse() * (p - center);
            let q = d.abs() - half;
            if q.max_element() > 0.0 {
                // Outside: distance to the box, normal along the
                // largest penetrating axis (enough for a push-out).
                let outside = q.max(Vec3::ZERO);
                let len = outside.length();
                let n = if len > 0.0 {
                    (outside * d.signum()) / len
                } else {
                    Vec3::Y
                };
                (len, rotation * n)
            } else {
                // Inside: exit through the nearest face.
                let (axis, depth) = if q.x >= q.y && q.x >= q.z {
                    (Vec3::X * d.x.signum(), q.x)
                } else if q.y >= q.z {
                    (Vec3::Y * d.y.signum(), q.y)
                } else {
                    (Vec3::Z * d.z.signum(), q.z)
                };
                let axis = if axis == Vec3::ZERO { Vec3::Y } else { axis };
                (depth, rotation * axis)
            }
        }
    }
}

/// Convert one expanded shape entity into a `SimCollider` (step 1).
/// Cube -> box (rotation from the entity), sphere -> sphere (uniform
/// scale only). Disc/plane have no volume: same rule as physics
/// (`resolve_entity_physics`) — the caller names the workaround.
pub fn collider_for_entity(
    shape: &str,
    size: &[f32],
    position: [f32; 3],
    scale: [f32; 3],
    rotation_deg: [f32; 3],
) -> Result<SimCollider, String> {
    let center = Vec3::from_array(position);
    if !position.iter().all(|v| v.is_finite()) {
        return Err("entity position must be finite on every axis".into());
    }
    match shape {
        "cube" => {
            if size.len() != 3 {
                return Err(format!("cube: size needs 3 values [x, y, z], got {size:?}"));
            }
            if size.iter().any(|v| !v.is_finite() || *v <= 0.0)
                || scale.iter().any(|v| !v.is_finite() || *v <= 0.0)
            {
                return Err("cube: size and scale must be finite and > 0 on every axis".into());
            }
            if rotation_deg.iter().any(|v| !v.is_finite()) {
                return Err("cube: rotation must be finite on every axis".into());
            }
            let half = Vec3::new(size[0] * scale[0], size[1] * scale[1], size[2] * scale[2]) * 0.5;
            let rotation = Quat::from_euler(
                EulerRot::XYZ,
                rotation_deg[0].to_radians(),
                rotation_deg[1].to_radians(),
                rotation_deg[2].to_radians(),
            );
            Ok(SimCollider::Box { center, half, rotation })
        }
        "sphere" => {
            if size.len() != 1 {
                return Err(format!("sphere: size needs 1 value [radius], got {size:?}"));
            }
            if scale[0] != scale[1] || scale[1] != scale[2] {
                return Err("sphere: scale must be uniform (a non-uniform scale is an ellipsoid, which SimCollider cannot represent)".into());
            }
            if !scale[0].is_finite() {
                return Err("sphere: scale must be finite".into());
            }
            let radius = size[0] * scale[0];
            if !radius.is_finite() || radius <= 0.0 {
                return Err(format!("sphere: radius must be finite and > 0, got {radius}"));
            }
            Ok(SimCollider::Sphere { center, radius })
        }
        "disc" | "plane" => Err(format!(
            "{shape} entity: no collider can be derived — a disc/plane has no volume (same rule as [entity.collider]); use a [[entity.emitter.collider]] plane, a cube entity, or an [entity.collider] cuboid/ball on the disc/plane itself"
        )),
        other => Err(format!("unknown shape {other:?}; valid shapes: cube, sphere, disc, plane")),
    }
}

/// One integration substep for one particle. Returns `Some(pos)` when
/// the particle hit a collider this substep (the contact position).
fn integrate(e: &SimEmitter, p: &mut SimParticle, dt: f32) -> Option<Vec3> {
    p.vel += e.gravity * dt;
    if e.drag > 0.0 {
        p.vel *= (-e.drag * dt).exp();
    }
    p.pos += p.vel * dt;
    p.age += dt;
    let Some(col) = &e.collision else {
        return None;
    };
    let mut hit = None;
    for c in &col.colliders {
        let (d, n) = collider_sdf(c, p.pos);
        if d < 0.0 {
            p.pos -= n * d;
            let vn = p.vel.dot(n);
            if vn < 0.0 {
                let normal_v = n * vn;
                let tangent_v = p.vel - normal_v;
                p.vel = tangent_v * (1.0 - col.friction) - normal_v * col.bounce;
                if hit.is_none() {
                    hit = Some(p.pos);
                }
            }
        }
    }
    hit
}

struct PendingSpawn {
    child: usize,
    pos: Vec3,
    vel: Vec3,
    count: u32,
}

fn push_history(e: &SimEmitter, p: &mut SimParticle, step: i64) {
    let RenderMode::Ribbon(r) = &e.render else {
        return;
    };
    if r.source != RibbonSource::Particles {
        return;
    }
    let last = p.history.last().map(|h| h.1).unwrap_or(p.pos);
    if p.history.is_empty() || p.pos.distance(last) >= r.min_distance {
        p.history.push((step, p.pos));
    }
    let oldest_allowed = step - r.history as i64;
    p.history.retain(|h| h.0 == i64::MIN || h.0 >= oldest_allowed);
    // The spawn sample (i64::MIN) also ages out once the strip has a
    // full history window behind it.
    if p.history.len() > 1 && p.history[0].0 == i64::MIN && p.age > r.history as f32 * e.frame_dt {
        p.history.remove(0);
    }
    while p.history.len() > r.segments as usize {
        p.history.remove(0);
    }
}

/// Process one frame step (`step`, the frame index; negative during
/// prewarm). Pure: same inputs, same output.
pub fn step_world(world: &mut SimWorld, emitters: &[SimEmitter], step: i64, events: &[SimEvent]) {
    let mut pending: Vec<PendingSpawn> = Vec::new();
    // 1. Integrate every live particle; collect collision / death
    //    events in (emitter, particle) order.
    for (ei, e) in emitters.iter().enumerate() {
        let sub_dt = e.frame_dt / e.substeps as f32;
        let st = &mut world.emitters[ei];
        let mut i = 0;
        while i < st.particles.len() {
            let p = &mut st.particles[i];
            let mut dead = false;
            for _ in 0..e.substeps {
                if let Some(hit) = integrate(e, p, sub_dt) {
                    for s in e.sub_emitters.iter().filter(|s| s.on == SubOn::Collision) {
                        pending.push(PendingSpawn {
                            child: s.child,
                            pos: hit,
                            vel: p.vel * s.inherit_velocity,
                            count: s.count,
                        });
                    }
                    if e.collision.as_ref().is_some_and(|c| c.kill_on_hit) {
                        dead = true;
                        break;
                    }
                }
                if p.age >= p.life {
                    dead = true;
                    break;
                }
            }
            push_history(e, p, step);
            if dead {
                for s in e.sub_emitters.iter().filter(|s| s.on == SubOn::Death) {
                    pending.push(PendingSpawn {
                        child: s.child,
                        pos: p.pos,
                        vel: p.vel * s.inherit_velocity,
                        count: s.count,
                    });
                }
                st.particles.remove(i);
            } else {
                i += 1;
            }
        }
    }
    // 2. Sub-emitter spawns, in event order.
    for ps in pending {
        let e = &emitters[ps.child];
        for k in 0..ps.count {
            let st = &mut world.emitters[ps.child];
            if st.particles.len() >= e.max_particles as usize {
                // Pool full: the rest would be dropped. Advance the
                // serial past them exactly as the per-spawn loop did,
                // so later spawns keep their RNG keys (WP8 bound).
                st.serial += (ps.count - k) as u64;
                break;
            }
            let serial = st.serial;
            st.serial += 1;
            let p = spawn_one(e, ps.child, serial, Placement::At(ps.pos), ps.vel, step as f64);
            st.particles.push(p);
        }
    }
    // 3. Own emission: continuous rate over (step-1, step], frame
    //    bursts at `step`, gameplay-event bursts at `step`.
    for (ei, e) in emitters.iter().enumerate() {
        if step < -(e.prewarm_frames as i64) {
            continue;
        }
        let in_window = match e.rate_frames {
            None => true,
            Some((a, b)) => step >= a as i64 && step < b as i64,
        };
        if e.rate > 0.0 && in_window {
            let t1 = (step as f64 + 1.0) * e.frame_dt as f64;
            let t0 = step as f64 * e.frame_dt as f64;
            let n = ((e.rate as f64 * t1).floor() - (e.rate as f64 * t0).floor()) as i64;
            let n = n.max(0) as u32;
            for k in 0..n {
                // Spread the spawns over the step: the k-th spawn is
                // born at fraction s of the interval, at the emitter's
                // position then, and integrated for the rest of it.
                let st = &mut world.emitters[ei];
                if st.particles.len() >= e.max_particles as usize {
                    // Pool full (see the sub-emitter loop above).
                    st.serial += (n - k) as u64;
                    break;
                }
                let s = (k as f32 + 1.0) / n as f32;
                let at = placement_at(e, step as f32 - 1.0 + s);
                let st = &mut world.emitters[ei];
                let serial = st.serial;
                st.serial += 1;
                let born = step as f64 - 1.0 + (k as f64 + 1.0) / n as f64;
                let mut p = spawn_one(e, ei, serial, at, Vec3::ZERO, born);
                let rem = (1.0 - s) * e.frame_dt;
                if rem > 0.0 {
                    integrate(e, &mut p, rem);
                }
                push_history(e, &mut p, step);
                st.particles.push(p);
            }
        }
        let mut burst_count: u32 = 0;
        if step >= 0 {
            for b in &e.bursts {
                if b.frame as i64 == step {
                    burst_count += b.count;
                }
            }
            for b in &e.event_bursts {
                for ev in events {
                    if ev.tick as i64 == step
                        && ev.kind == b.kind
                        && b.target.as_ref().is_none_or(|t| *t == ev.target)
                    {
                        burst_count += b.count;
                    }
                }
            }
        }
        if burst_count > 0 {
            let at = placement_at(e, step as f32);
            for k in 0..burst_count {
                let st = &mut world.emitters[ei];
                if st.particles.len() >= e.max_particles as usize {
                    // Pool full (see the sub-emitter loop above).
                    st.serial += (burst_count - k) as u64;
                    break;
                }
                let serial = st.serial;
                st.serial += 1;
                let p = spawn_one(e, ei, serial, at, Vec3::ZERO, step as f64);
                st.particles.push(p);
            }
        }
    }
    world.step = Some(step);
}

/// The first step a world over `emitters` processes.
pub fn first_step(emitters: &[SimEmitter]) -> i64 {
    -(emitters.iter().map(|e| e.prewarm_frames).max().unwrap_or(0) as i64)
}

/// Advance (or rebuild and advance) `world` so it shows `frame`.
pub fn advance_to(world: &mut SimWorld, emitters: &[SimEmitter], frame: u32, events: &[SimEvent]) {
    let target = frame as i64;
    if let Some(s) = world.step {
        if s > target {
            *world = SimWorld::new(emitters.len());
        }
    }
    let mut next = match world.step {
        None => first_step(emitters),
        Some(s) => s + 1,
    };
    while next <= target {
        step_world(world, emitters, next, events);
        next += 1;
    }
}

// ---------------------------------------------------------------------------
// Mesh build (pure)
// ---------------------------------------------------------------------------

/// CPU-side mesh data for one emitter at one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmitterMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

fn life_color(e: &SimEmitter, t: f32) -> [f32; 4] {
    let c = e.color_curve.eval(t);
    let a = e.alpha_curve.eval(t);
    [c[0], c[1], c[2], a]
}

/// Ribbon points for the emitter-path source at `frame`: head first,
/// walking back in substep increments.
pub fn emitter_ribbon_points(e: &SimEmitter, r: &RibbonSettings, frame: u32) -> Vec<Vec3> {
    let mut pts = vec![emitter_position(e, frame as f32)];
    let per = e.substeps.max(1);
    let max_samples = r.history * per;
    for j in 1..=max_samples {
        let t = frame as f32 - j as f32 / per as f32;
        if t < 0.0 {
            break;
        }
        let p = emitter_position(e, t);
        if p.distance(*pts.last().unwrap()) >= r.min_distance.max(1e-6) || j == max_samples {
            if p.distance(*pts.last().unwrap()) > 0.0 {
                pts.push(p);
            }
        }
        if pts.len() >= r.segments as usize {
            break;
        }
    }
    pts
}

/// Where the viewer is, for camera-facing geometry: a point (a
/// perspective camera — facing and depth order use the direction to
/// it) or a direction (an orthographic camera — every point sees the
/// camera along the same view axis, `cam_rot * Z`).
#[derive(Clone, Copy, Debug)]
pub enum Eye {
    Point(Vec3),
    Direction(Vec3),
}

impl Eye {
    /// The (unnormalised) direction from `p` toward the viewer.
    fn from(self, p: Vec3) -> Vec3 {
        match self {
            Eye::Point(c) => c - p,
            Eye::Direction(d) => d,
        }
    }
}

fn push_strip(
    out: &mut EmitterMesh,
    pts: &[Vec3],
    width_scale: f32,
    r: &RibbonSettings,
    color_at: &dyn Fn(f32) -> [f32; 4],
    eye: Eye,
) {
    if pts.len() < 2 {
        return;
    }
    let n = pts.len();
    let base = out.positions.len() as u32;
    for (i, &p) in pts.iter().enumerate() {
        let t = i as f32 / (n - 1) as f32;
        let tangent = if i + 1 < n {
            pts[i + 1] - p
        } else {
            p - pts[i - 1]
        }
        .normalize_or_zero();
        let side = match r.facing {
            RibbonFacing::Camera => tangent.cross(eye.from(p)).normalize_or_zero(),
            RibbonFacing::Axis(a) => (a - tangent * a.dot(tangent)).normalize_or_zero(),
        };
        let half = 0.5 * width_scale * r.width.eval(t);
        let mut normal = side.cross(tangent).normalize_or_zero();
        if normal.dot(eye.from(p)) < 0.0 {
            normal = -normal;
        }
        let mut c = color_at(t);
        c[3] *= r.fade.eval(t);
        for (sgn, v) in [(-1.0f32, 0.0f32), (1.0, 1.0)] {
            let q = p + side * (half * sgn);
            out.positions.push(q.to_array());
            out.normals.push(normal.to_array());
            out.uvs.push([0.5, v]);
            out.colors.push(c);
        }
    }
    for i in 0..(n as u32 - 1) {
        let a = base + 2 * i;
        out.indices.extend_from_slice(&[a, a + 1, a + 2, a + 1, a + 3, a + 2]);
    }
}

/// Build the emitter's mesh for the current state. `cam_pos` /
/// `cam_rot` are the camera transform (billboards face it).
pub fn build_mesh(
    e: &SimEmitter,
    st: &EmitterState,
    frame: u32,
    cam_pos: Vec3,
    cam_rot: Quat,
) -> EmitterMesh {
    build_mesh_for(e, st, frame, Eye::Point(cam_pos), cam_rot)
}

/// [`build_mesh`] for either projection: `eye` is the camera position
/// (perspective) or its view axis `cam_rot * Z` (orthographic, where
/// depth order is along that axis and ribbons face it).
pub fn build_mesh_for(
    e: &SimEmitter,
    st: &EmitterState,
    frame: u32,
    eye: Eye,
    cam_rot: Quat,
) -> EmitterMesh {
    // WP8 `follow_space = "local"`: the pool lives in the emitter
    // frame; map every position (and ribbon history point) through the
    // frame's transform at THIS frame, so the particles move with the
    // followed entity. Pure: the frame transform is a function of
    // `frame`.
    if e.follow_local {
        if let Some((tr, r, s)) = emitter_frame(e, frame as f32) {
            let map = |p: Vec3| tr + r * (s * p);
            let mut world = st.clone();
            for p in &mut world.particles {
                p.pos = map(p.pos);
                for h in &mut p.history {
                    h.1 = map(h.1);
                }
            }
            return build_mesh_world(e, &world, frame, eye, cam_rot);
        }
    }
    build_mesh_world(e, st, frame, eye, cam_rot)
}

/// [`build_mesh_for`] over a pool whose positions are world space.
fn build_mesh_world(
    e: &SimEmitter,
    st: &EmitterState,
    frame: u32,
    eye: Eye,
    cam_rot: Quat,
) -> EmitterMesh {
    let mut out = EmitterMesh::default();
    match &e.render {
        RenderMode::Billboard => {
            let right = cam_rot * Vec3::X;
            let up = cam_rot * Vec3::Y;
            let normal = cam_rot * Vec3::Z;
            // Order: back to front for alpha blending (stable, index
            // tie-break); spawn order otherwise.
            let mut order: Vec<usize> = (0..st.particles.len()).collect();
            if e.blend == Blend::Alpha {
                let d: Vec<f32> = st
                    .particles
                    .iter()
                    .map(|p| match eye {
                        Eye::Point(c) => p.pos.distance_squared(c),
                        // Farther along the view axis = smaller dot.
                        Eye::Direction(d) => -p.pos.dot(d),
                    })
                    .collect();
                order.sort_by(|&a, &b| d[b].total_cmp(&d[a]).then(a.cmp(&b)));
            }
            for &i in &order {
                let p = &st.particles[i];
                let t = (p.age / p.life).clamp(0.0, 1.0);
                let half = 0.5 * e.base_size * e.size_curve.eval(t);
                if half <= 0.0 {
                    continue;
                }
                let c = life_color(e, t);
                let base = out.positions.len() as u32;
                // WP8 flipbook: the quad's UVs span the particle's
                // current cell instead of the whole texture.
                let [u0, v0, u1, v1] = match &e.flipbook {
                    None => [0.0, 0.0, 1.0, 1.0],
                    Some(fb) => {
                        let cell = flipbook_cell(
                            fb.mode,
                            fb.cells.len() as u32,
                            fb.fps,
                            frame as f64 - p.born,
                            e.fps.0,
                            e.fps.1,
                            p.life,
                        );
                        fb.cells[cell as usize]
                    }
                };
                for (dx, dy, u, v) in [
                    (-1.0f32, -1.0f32, u0, v1),
                    (1.0, -1.0, u1, v1),
                    (1.0, 1.0, u1, v0),
                    (-1.0, 1.0, u0, v0),
                ] {
                    let q = p.pos + right * (dx * half) + up * (dy * half);
                    out.positions.push(q.to_array());
                    out.normals.push(normal.to_array());
                    out.uvs.push([u, v]);
                    out.colors.push(c);
                }
                out.indices
                    .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
        RenderMode::Ribbon(r) => match r.source {
            RibbonSource::Particles => {
                for p in &st.particles {
                    // Head first: current position, then history newest
                    // to oldest (the head is always the live position).
                    let mut pts: Vec<Vec3> = vec![p.pos];
                    for h in p.history.iter().rev() {
                        if h.1.distance(*pts.last().unwrap()) > 0.0 {
                            pts.push(h.1);
                        }
                        if pts.len() >= r.segments as usize {
                            break;
                        }
                    }
                    let tl = (p.age / p.life).clamp(0.0, 1.0);
                    let size = e.base_size * e.size_curve.eval(tl);
                    let c = life_color(e, tl);
                    push_strip(&mut out, &pts, size, r, &|_| c, eye);
                }
            }
            RibbonSource::Emitter => {
                let pts = emitter_ribbon_points(e, r, frame);
                // Along an emitter ribbon the "life" channel is the
                // position along the strip: head = 0, tail = 1.
                push_strip(&mut out, &pts, e.base_size, r, &|t| life_color(e, t), eye);
            }
        },
    }
    if out.indices.is_empty() {
        // An empty mesh cannot be uploaded; one degenerate, fully
        // transparent triangle stands in (zero area — no pixels).
        for _ in 0..3 {
            out.positions.push([0.0, -1.0e4, 0.0]);
            out.normals.push([0.0, 1.0, 0.0]);
            out.uvs.push([0.0, 0.0]);
            out.colors.push([0.0, 0.0, 0.0, 0.0]);
        }
        out.indices.extend_from_slice(&[0, 1, 2]);
    }
    out
}

// ---------------------------------------------------------------------------
// Bevy glue
// ---------------------------------------------------------------------------

/// All simulated emitters + the shared world state.
#[derive(Resource)]
pub struct SimParticles {
    pub emitters: Vec<SimEmitter>,
    pub world: SimWorld,
    pub meshes: Vec<Handle<Mesh>>,
}

/// Marker on an emitter's mesh entity.
#[derive(Component, Clone, Copy, Debug)]
pub struct SimEmitterMesh(pub usize);

/// WP-H3: one of an emitter's particle lights (`slot` in selection
/// order). Spawned once by [`spawn_sim_emitters`]; moved every frame by
/// [`simulate_particles`].
#[derive(Component, Clone, Copy, Debug)]
pub struct ParticleLightSlot {
    pub emitter: usize,
    pub slot: u32,
}

fn sprite_image(sprite: Sprite) -> Image {
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let n = 64u32;
    let mut data = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r2 = u * u + v * v;
            let a = match sprite {
                Sprite::Square => 1.0,
                Sprite::Disc => {
                    if r2 <= 1.0 {
                        1.0
                    } else {
                        0.0
                    }
                }
                Sprite::Soft => {
                    let k = (1.0 - r2).max(0.0);
                    k * k
                }
            };
            data.extend_from_slice(&[255, 255, 255, (a * 255.0).round() as u8]);
        }
    }
    Image::new(
        Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// WP8: the particle texture from a decoded image file — sRGB colour,
/// the image's own alpha, 16 -> 8 bit with rounding.
fn file_texture_image(p: &crate::texture::Pixels) -> Image {
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let data: Vec<u8> = p
        .data
        .iter()
        .map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8)
        .collect();
    Image::new(
        Extent3d { width: p.width, height: p.height, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

fn mesh_from(m: &EmitterMesh) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    write_mesh(&mut mesh, m);
    mesh
}

fn write_mesh(mesh: &mut Mesh, m: &EmitterMesh) {
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, m.positions.clone());
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, m.normals.clone());
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, m.uvs.clone());
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, m.colors.clone());
    mesh.insert_indices(Indices::U32(m.indices.clone()));
}

/// Spawn one mesh entity per simulated emitter and insert the
/// [`SimParticles`] resource. Called from `setup_scene_file`; a scene
/// without simulated emitters spawns nothing.
pub fn spawn_sim_emitters(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    mut soft_materials: Option<&mut Assets<SoftParticleMaterial>>,
    images: &mut Assets<Image>,
    emitters: &[SimEmitter],
) {
    if emitters.is_empty() {
        return;
    }
    let mut handles = Vec::with_capacity(emitters.len());
    for (i, e) in emitters.iter().enumerate() {
        let mesh = meshes.add(mesh_from(&build_mesh(
            e,
            &EmitterState::default(),
            0,
            Vec3::Z,
            Quat::IDENTITY,
        )));
        let texture = match (&e.texture, e.sprite) {
            (Some(t), _) => Some(images.add(file_texture_image(&t.pixels))),
            (None, Sprite::Square) => None,
            (None, s) => Some(images.add(sprite_image(s))),
        };
        let alpha_mode = match (e.blend, e.sprite) {
            (Blend::Opaque, Sprite::Square) if e.texture.is_none() => AlphaMode::Opaque,
            (Blend::Opaque, _) => AlphaMode::Mask(0.5),
            (Blend::Alpha, _) => AlphaMode::Blend,
            (Blend::Additive, _) => AlphaMode::Add,
        };
        let base_color = if e.lit {
            Color::WHITE
        } else {
            Color::LinearRgba(LinearRgba::new(e.emissive, e.emissive, e.emissive, 1.0))
        };
        let standard = StandardMaterial {
            base_color,
            base_color_texture: texture,
            unlit: !e.lit,
            alpha_mode,
            double_sided: true,
            cull_mode: None,
            ..default()
        };
        let mut entity = commands.spawn((
            Mesh3d(mesh.clone()),
            Transform::IDENTITY,
            NoFrustumCulling,
            NotShadowCaster,
            SimEmitterMesh(i),
        ));
        if e.soft_distance > 0.0 {
            // WP8 soft particles: the same StandardMaterial, extended
            // with the depth-prepass fade (the camera gets its
            // DepthPrepass in `setup_scene_file`).
            let soft = soft_materials
                .as_deref_mut()
                .expect("soft_distance needs the SoftParticlePlugin (registered by every App that runs setup_scene_file)");
            entity.insert(MeshMaterial3d(soft.add(SoftParticleMaterial {
                base: standard,
                extension: SoftParticleExt::new(e.soft_distance),
            })));
        } else {
            entity.insert(MeshMaterial3d(materials.add(standard)));
        }
        handles.push(mesh);
        // WP-H3: the emitter's particle lights, spawned in slot order
        // (emitter order, then slot): never shadowed, dark until a
        // particle takes the slot.
        if let Some(l) = &e.lights {
            for slot in 0..l.count {
                commands.spawn((
                    PointLight {
                        intensity: 0.0,
                        range: l.range,
                        radius: l.radius,
                        shadow_maps_enabled: false,
                        ..default()
                    },
                    Transform::from_translation(e.origin),
                    ParticleLightSlot { emitter: i, slot },
                ));
            }
        }
    }
    commands.insert_resource(SimParticles {
        emitters: emitters.to_vec(),
        world: SimWorld::new(emitters.len()),
        meshes: handles,
    });
}

// ---------------------------------------------------------------------------
// Soft particles (WP8): the depth-fade material extension
// ---------------------------------------------------------------------------

/// `StandardMaterial` extension for `soft_distance` emitters: the
/// fragment shader (`assets/shaders/director_soft_particle.wesl`) is
/// Bevy's forward PBR fragment with the alpha multiplied by a proximity
/// fade against the depth prepass. Modelled on Bevy's
/// `ForwardDecalMaterialExt` (same prepass read, same `enable_*`
/// switches); the fade curve is Godot's proximity fade.
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct SoftParticleExt {
    /// x = 1 / soft_distance; y, z, w are padding (16-byte uniform).
    #[uniform(100)]
    pub params: Vec4,
}

impl SoftParticleExt {
    pub fn new(soft_distance: f32) -> Self {
        SoftParticleExt { params: Vec4::new(1.0 / soft_distance, 0.0, 0.0, 0.0) }
    }
}

impl bevy::pbr::MaterialExtension for SoftParticleExt {
    fn fragment_shader() -> bevy::shader::ShaderRef {
        "shaders/director_soft_particle.wesl".into()
    }

    // A particle never writes the depth prepass it reads (and the
    // shader has no prepass branch).
    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }
}

/// True when some emitter sets `soft_distance`: the Apps register
/// [`SoftParticlePlugin`] only then (registering it unconditionally
/// changed an equal-depth draw-order tie in an unrelated scene).
pub fn scene_uses_soft_particles(emitters: &[SimEmitter]) -> bool {
    emitters.iter().any(|e| e.soft_distance > 0.0)
}

/// The soft-particle material type.
pub type SoftParticleMaterial = bevy::pbr::ExtendedMaterial<StandardMaterial, SoftParticleExt>;

/// Registers [`SoftParticleMaterial`] (and its canonical GPU
/// preparation order, see `asset_order`). Inert when no emitter sets
/// `soft_distance`: no material of this type is ever created then.
pub struct SoftParticlePlugin;

impl Plugin for SoftParticlePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(bevy::pbr::MaterialPlugin::<SoftParticleMaterial>::default())
            .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<SoftParticleMaterial>::default());
    }
}

/// Runtime system: advance the simulation to the current frame and
/// rebuild every emitter mesh. Runs after `apply_timeline` (the
/// camera pose for billboards is the frame's) and after
/// `step_gameplay` (the frame's gameplay events are logged). A no-op
/// without simulated emitters.
pub fn simulate_particles(
    tick: Res<FrameTick>,
    sim: Option<ResMut<SimParticles>>,
    log: Option<Res<crate::gameplay::GameEventLog>>,
    camera: Query<(&Transform, Option<&bevy::camera::Projection>), With<TimelineCamera>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut lights: Query<(&ParticleLightSlot, &mut Transform, &mut PointLight), Without<TimelineCamera>>,
) {
    let Some(mut sim) = sim else {
        return;
    };
    let events: Vec<SimEvent> = log
        .map(|l| {
            l.events
                .iter()
                .map(|e| SimEvent { tick: e.tick, kind: e.kind.clone(), target: e.target.clone() })
                .collect()
        })
        .unwrap_or_default();
    let sim = &mut *sim;
    advance_to(&mut sim.world, &sim.emitters, tick.0, &events);
    let (eye, cam_rot) = camera
        .iter()
        .next()
        .map(|(t, p)| match p {
            Some(bevy::camera::Projection::Orthographic(_)) => (Eye::Direction(t.rotation * Vec3::Z), t.rotation),
            _ => (Eye::Point(t.translation), t.rotation),
        })
        .unwrap_or((Eye::Point(Vec3::new(0.0, 0.0, 10.0)), Quat::IDENTITY));
    for (i, e) in sim.emitters.iter().enumerate() {
        let data = build_mesh_for(e, &sim.world.emitters[i], tick.0, eye, cam_rot);
        if let Some(mut mesh) = meshes.get_mut(&sim.meshes[i]) {
            write_mesh(&mut mesh, &data);
        }
    }
    // WP-H3: particle lights (no slot entities = nothing to do). Each
    // slot reads its emitter's selection for this frame, so the query
    // order does not matter.
    if !lights.is_empty() {
        let picks: Vec<Vec<(Vec3, [f32; 3], f32)>> = sim
            .emitters
            .iter()
            .enumerate()
            .map(|(i, e)| particle_light_slots(e, &sim.world.emitters[i], tick.0))
            .collect();
        for (slot, mut transform, mut light) in &mut lights {
            let e = &sim.emitters[slot.emitter];
            let Some(l) = &e.lights else { continue };
            match picks[slot.emitter].get(slot.slot as usize) {
                Some((pos, rgb, alpha)) => {
                    transform.translation = *pos;
                    light.intensity = l.intensity * alpha;
                    light.color = Color::LinearRgba(LinearRgba::rgb(rgb[0], rgb[1], rgb[2]));
                }
                None => {
                    transform.translation = e.origin;
                    light.intensity = 0.0;
                }
            }
        }
    }
}

/// MCP / describe_scene summary of one emitter.
pub fn describe(e: &SimEmitter) -> serde_json::Value {
    let mut v = serde_json::json!({
        "name": e.name,
        "origin": e.origin.to_array(),
        "follow": e.follow.as_ref().map(|f| f.target.clone()),
        "seed": e.seed,
        "max_particles": e.max_particles,
        "rate": e.rate,
        "bursts": e.bursts.iter().map(|b| serde_json::json!({"frame": b.frame, "count": b.count})).collect::<Vec<_>>(),
        "event_bursts": e.event_bursts.iter().map(|b| serde_json::json!({"on_event": b.kind, "event_target": b.target, "count": b.count})).collect::<Vec<_>>(),
        "render": match &e.render { RenderMode::Billboard => "billboard", RenderMode::Ribbon(_) => "ribbon" },
        "blend": match e.blend { Blend::Opaque => "opaque", Blend::Alpha => "alpha", Blend::Additive => "additive" },
        "lit": e.lit,
        "collides": e.collision.is_some(),
        "collide_with": &e.collide_with_names,
        "colliders": e.collision.as_ref().map(|c| c.colliders.iter().map(|col| match *col {
            SimCollider::Plane { point, normal } => serde_json::json!({"shape": "plane", "point": point.to_array(), "normal": normal.to_array()}),
            SimCollider::Box { center, half, rotation } => {
                let (rx, ry, rz) = rotation.to_euler(EulerRot::XYZ);
                serde_json::json!({"shape": "box", "center": center.to_array(), "size": (half * 2.0).to_array(), "rotation_deg": [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()]})
            }
            SimCollider::Sphere { center, radius } => serde_json::json!({"shape": "sphere", "center": center.to_array(), "radius": radius}),
        }).collect::<Vec<_>>()).unwrap_or_default(),
        "sub_emitters": e.sub_emitters.len(),
    });
    if e.soft_distance > 0.0 {
        v["soft_distance"] = serde_json::json!(e.soft_distance);
    }
    if let Some(t) = &e.texture {
        v["texture"] = serde_json::json!(t.path);
    }
    if let Some(fb) = &e.flipbook {
        v["flipbook"] = serde_json::json!({
            "grid": [fb.columns, fb.rows],
            "fps": fb.fps,
            "mode": match fb.mode { FlipbookMode::Loop => "loop", FlipbookMode::Once => "once", FlipbookMode::Lifetime => "lifetime" },
        });
    }
    // WP8 keys appear only when set, so existing describe output is
    // unchanged.
    if let Some(f) = e.follow.as_ref().filter(|f| !f.chain.is_empty()) {
        // The entities whose transforms compose the followed world
        // transform (target first); only for chain follows, which no
        // pre-WP8 scene could declare.
        v["follow_chain"] = serde_json::json!(f.chain.iter().map(|n| n.name.as_str()).collect::<Vec<_>>());
    }
    if e.follow_rotation || e.follow_scale || e.follow_local {
        v["follow_rotation"] = serde_json::json!(e.follow_rotation);
        v["follow_scale"] = serde_json::json!(e.follow_scale);
        v["follow_space"] = serde_json::json!(if e.follow_local { "local" } else { "world" });
    }
    // WP-H3: only when set.
    if let Some(l) = &e.lights {
        v["lights"] = serde_json::json!({
            "count": l.count,
            "intensity": l.intensity,
            "range": l.range,
            "radius": l.radius,
            "color": l.color.map(|c| serde_json::json!(c)).unwrap_or(serde_json::json!("particle")),
            "select": match l.select { LightSelect::Oldest => "oldest", LightSelect::Brightest => "brightest" },
            "shadows": false,
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_dto() -> EmitterDto {
        EmitterDto { rate: Some(FlexF32(24.0)), ..Default::default() }
    }

    fn ctx<'a>() -> EntityContext<'a> {
        EntityContext {
            source: "t.toml",
            name: "e",
            position: [0.0, 1.0, 0.0],
            rotation_deg: [0.0, 0.0, 0.0],
            uniform_scale: 1.0,
            size: None,
            color: None,
            seed: 7,
            style: "pbr",
            has_gameplay: false,
            base_dir: None,
        }
    }

    fn emitter(dto: &EmitterDto) -> SimEmitter {
        resolve_emitter(dto, &ctx()).expect("valid emitter")
    }

    #[test]
    fn curve_eval_clamps_and_interpolates() {
        let c = Curve1(vec![(0.0, 1.0), (0.5, 3.0), (1.0, 0.0)]);
        assert_eq!(c.eval(-1.0), 1.0);
        assert_eq!(c.eval(0.25), 2.0);
        assert_eq!(c.eval(0.75), 1.5);
        assert_eq!(c.eval(2.0), 0.0);
    }

    #[test]
    fn validation_rejects_bad_knobs() {
        let bad = |f: &dyn Fn(&mut EmitterDto)| {
            let mut d = base_dto();
            f(&mut d);
            resolve_emitter(&d, &ctx()).unwrap_err()
        };
        assert!(bad(&|d| d.shape = Some("torus".into())).contains("unknown shape"));
        assert!(bad(&|d| d.shape = Some("box".into())).contains("shape_size"));
        assert!(bad(&|d| d.spread = Some(FlexF32(200.0))).contains("spread"));
        assert!(bad(&|d| d.speed = Some([FlexF32(3.0), FlexF32(1.0)])).contains("speed"));
        assert!(bad(&|d| d.lifetime = Some([FlexF32(0.0), FlexF32(1.0)])).contains("lifetime"));
        assert!(bad(&|d| d.bounce = Some(FlexF32(0.5))).contains("nothing collides"));
        assert!(bad(&|d| d.ribbon_segments = Some(8)).contains("render = \"ribbon\""));
        assert!(bad(&|d| d.blend = Some("screen".into())).contains("unknown blend"));
        assert!(bad(&|d| d.size_over_life = Some(vec![[FlexF32(0.5), FlexF32(1.0)], [FlexF32(0.2), FlexF32(1.0)]])).contains("strictly increasing"));
        assert!(bad(&|d| { d.render = Some("ribbon".into()); d.ribbon_source = Some("emitter".into()); }).contains("follow"));
        assert!(bad(&|d| d.burst = vec![BurstDto { count: 3, frame: None, on_event: None, event_target: None }]).contains("exactly one"));
        assert!(bad(&|d| d.burst = vec![BurstDto { count: 3, frame: None, on_event: Some("died".into()), event_target: None }]).contains("[gameplay]"));
        assert!(bad(&|d| { d.lit = Some(true); d.emissive = Some(FlexF32(2.0)); }).contains("emissive"));
        assert!(bad(&|d| { d.blend = Some("opaque".into()); d.alpha_over_life = Some(vec![[FlexF32(0.0), FlexF32(1.0)]]); }).contains("opaque"));
        // Style gates.
        let mut c = ctx();
        c.style = "toon";
        let mut d = base_dto();
        d.lit = Some(true);
        assert!(resolve_emitter(&d, &c).unwrap_err().contains("pbr"));
        c.style = "wire";
        assert!(resolve_emitter(&base_dto(), &c).unwrap_err().contains("wire"));
    }

    #[test]
    fn rate_is_bounded_and_full_pool_stops_the_spawn_loop() {
        let mut d = base_dto();
        d.rate = Some(FlexF32(2.0e6));
        assert!(resolve_emitter(&d, &ctx()).unwrap_err().contains("rate must be <="));
        // At the cap with a tiny pool: the loop stops at the pool size but
        // still consumes one serial per would-be spawn, so the RNG keys of
        // later spawns are the same as with the per-spawn loop.
        d.rate = Some(FlexF32(MAX_SIM_RATE));
        d.max_particles = Some(8);
        d.lifetime = Some([FlexF32(100.0), FlexF32(100.0)]);
        let e = vec![emitter(&d)];
        let mut w = SimWorld::new(1);
        step_world(&mut w, &e, 0, &[]);
        let n = ((MAX_SIM_RATE as f64 * e[0].frame_dt as f64).floor()) as u64;
        assert_eq!(w.emitters[0].particles.len(), 8);
        assert_eq!(w.emitters[0].serial, n);
    }

    #[test]
    fn links_reject_cycles_and_silent_emitters() {
        let mut a = base_dto();
        a.collide_ground = Some(true);
        a.sub_emitter = vec![SubEmitterDto { on: "collision".into(), emitter: "b".into(), count: 2, inherit_velocity: None }];
        let mut b = EmitterDto::default();
        b.sub_emitter = vec![SubEmitterDto { on: "death".into(), emitter: "a".into(), count: 1, inherit_velocity: None }];
        let mut ca = ctx();
        ca.name = "a";
        let mut cb = ctx();
        cb.name = "b";
        let mut list = vec![resolve_emitter(&a, &ca).unwrap(), resolve_emitter(&b, &cb).unwrap()];
        assert!(resolve_links(&mut list, "t").unwrap_err().contains("cycle"));
        // A rate-0 emitter nothing feeds is a silent no-op -> error.
        let mut list = vec![resolve_emitter(&EmitterDto::default(), &ca).unwrap()];
        assert!(resolve_links(&mut list, "t").unwrap_err().contains("never emits"));
        // Unknown child.
        let mut list = vec![resolve_emitter(&a, &ca).unwrap()];
        assert!(resolve_links(&mut list, "t").unwrap_err().contains("not a simulated emitter"));
    }

    #[test]
    fn simulation_is_a_pure_function_of_frame() {
        let mut d = base_dto();
        d.spread = Some(FlexF32(30.0));
        d.speed = Some([FlexF32(1.0), FlexF32(3.0)]);
        d.gravity = Some([FlexF32(0.0), FlexF32(-9.81), FlexF32(0.0)]);
        d.lifetime = Some([FlexF32(0.5), FlexF32(1.5)]);
        d.collide_ground = Some(true);
        d.prewarm_frames = Some(10);
        let e = vec![emitter(&d)];
        // Sequential vs jump: identical state at frame 30.
        let mut seq = SimWorld::new(1);
        for f in 0..=30 {
            advance_to(&mut seq, &e, f, &[]);
        }
        let mut jump = SimWorld::new(1);
        advance_to(&mut jump, &e, 30, &[]);
        assert_eq!(seq, jump);
        // Going backwards rebuilds: frame 12 after 30 == fresh frame 12.
        advance_to(&mut seq, &e, 12, &[]);
        let mut fresh = SimWorld::new(1);
        advance_to(&mut fresh, &e, 12, &[]);
        assert_eq!(seq, fresh);
        assert!(!fresh.emitters[0].particles.is_empty());
    }

    #[test]
    fn rate_emits_the_declared_count() {
        // 24 particles/s for 48 frames (2 s) with infinite-ish life
        // emits exactly 48 particles.
        let mut d = base_dto();
        d.lifetime = Some([FlexF32(100.0), FlexF32(100.0)]);
        let e = vec![emitter(&d)];
        let mut w = SimWorld::new(1);
        advance_to(&mut w, &e, 47, &[]);
        assert_eq!(w.emitters[0].particles.len(), 48);
    }

    #[test]
    fn particles_bounce_on_the_ground_and_stay_above_it() {
        let mut d = EmitterDto::default();
        d.burst = vec![BurstDto { count: 20, frame: Some(0), on_event: None, event_target: None }];
        d.direction = Some([FlexF32(0.0), FlexF32(-1.0), FlexF32(0.0)]);
        d.speed = Some([FlexF32(4.0), FlexF32(4.0)]);
        d.gravity = Some([FlexF32(0.0), FlexF32(-9.81), FlexF32(0.0)]);
        d.lifetime = Some([FlexF32(10.0), FlexF32(10.0)]);
        d.collide_ground = Some(true);
        d.bounce = Some(FlexF32(0.8));
        let e = vec![emitter(&d)];
        let mut w = SimWorld::new(1);
        let mut saw_upward = false;
        for f in 0..48 {
            advance_to(&mut w, &e, f, &[]);
            for p in &w.emitters[0].particles {
                assert!(p.pos.y >= -1e-5, "frame {f}: below ground {}", p.pos.y);
                if p.vel.y > 0.5 {
                    saw_upward = true;
                }
            }
        }
        assert!(saw_upward, "no particle bounced");
    }

    #[test]
    fn collision_spawns_sub_emitter_children() {
        let mut parent = EmitterDto::default();
        parent.burst = vec![BurstDto { count: 5, frame: Some(0), on_event: None, event_target: None }];
        parent.direction = Some([FlexF32(0.0), FlexF32(-1.0), FlexF32(0.0)]);
        parent.speed = Some([FlexF32(5.0), FlexF32(5.0)]);
        parent.lifetime = Some([FlexF32(10.0), FlexF32(10.0)]);
        parent.collide_ground = Some(true);
        parent.kill_on_hit = Some(true);
        parent.sub_emitter = vec![SubEmitterDto { on: "collision".into(), emitter: "child".into(), count: 3, inherit_velocity: None }];
        let mut child = EmitterDto::default();
        child.lifetime = Some([FlexF32(10.0), FlexF32(10.0)]);
        let mut cp = ctx();
        cp.name = "parent";
        let mut cc = ctx();
        cc.name = "child";
        let mut list = vec![resolve_emitter(&parent, &cp).unwrap(), resolve_emitter(&child, &cc).unwrap()];
        resolve_links(&mut list, "t").unwrap();
        let mut w = SimWorld::new(2);
        // On the first frame with children, they sit at the contact
        // point (born after the integration pass of that step).
        let mut f = 0;
        while w.emitters[1].particles.is_empty() {
            advance_to(&mut w, &list, f, &[]);
            f += 1;
            assert!(f < 24, "no collision within a second");
        }
        for p in &w.emitters[1].particles {
            assert!(p.pos.y.abs() < 1e-4, "child born at the contact point, got {:?}", p.pos);
        }
        advance_to(&mut w, &list, 24, &[]);
        assert_eq!(w.emitters[0].particles.len(), 0, "parents die on hit");
        assert_eq!(w.emitters[1].particles.len(), 15, "3 children per parent hit");
    }

    #[test]
    fn death_and_event_bursts() {
        let mut d = EmitterDto::default();
        d.burst = vec![
            BurstDto { count: 4, frame: Some(2), on_event: None, event_target: None },
            BurstDto { count: 2, frame: None, on_event: Some("died".into()), event_target: Some("boss".into()) },
        ];
        d.lifetime = Some([FlexF32(0.25), FlexF32(0.25)]);
        let mut c = ctx();
        c.has_gameplay = true;
        let e = vec![resolve_emitter(&d, &c).unwrap()];
        let events = vec![
            SimEvent { tick: 5, kind: "died".into(), target: "boss".into() },
            SimEvent { tick: 5, kind: "died".into(), target: "minion".into() },
        ];
        let mut w = SimWorld::new(1);
        advance_to(&mut w, &e, 2, &events);
        assert_eq!(w.emitters[0].particles.len(), 4);
        advance_to(&mut w, &e, 5, &events);
        // The frame-2 burst lived 0.25 s = 6 frames: still alive at 5,
        // plus the 2 from the matching event (the minion one is filtered).
        assert_eq!(w.emitters[0].particles.len(), 6);
        advance_to(&mut w, &e, 9, &events);
        assert_eq!(w.emitters[0].particles.len(), 2);
    }

    #[test]
    fn ribbon_history_and_mesh() {
        let mut d = base_dto();
        d.render = Some("ribbon".into());
        d.ribbon_segments = Some(6);
        d.speed = Some([FlexF32(2.0), FlexF32(2.0)]);
        d.lifetime = Some([FlexF32(5.0), FlexF32(5.0)]);
        let e = vec![emitter(&d)];
        let mut w = SimWorld::new(1);
        advance_to(&mut w, &e, 20, &[]);
        for p in &w.emitters[0].particles {
            assert!(p.history.len() <= 6);
        }
        let m = build_mesh(&e[0], &w.emitters[0], 20, Vec3::new(0.0, 1.0, 10.0), Quat::IDENTITY);
        assert_eq!(m.positions.len(), m.colors.len());
        assert!(m.indices.len() > 3);
        assert!(m.indices.iter().all(|&i| (i as usize) < m.positions.len()));
    }

    #[test]
    fn emitter_ribbon_follows_track() {
        use crate::timeline::{Easing, Keyframe, TrackKind};
        let mut d = base_dto();
        d.rate = None;
        d.render = Some("ribbon".into());
        d.ribbon_source = Some("emitter".into());
        d.ribbon_segments = Some(10);
        d.follow = Some("mover".into());
        let mut e = emitter(&d);
        e.origin = Vec3::ZERO;
        e.follow = Some(FollowPath {
            target: "mover".into(),
            base: Vec3::ZERO,
            track: Some(Track::new(
                "mover_translation",
                TrackKind::Translation,
                "mover",
                vec![
                    Keyframe::vec3(0, Vec3::ZERO, Easing::Linear),
                    Keyframe::vec3(24, Vec3::new(24.0, 0.0, 0.0), Easing::Linear),
                ],
            )),
            chain: Vec::new(),
        });
        let r = match &e.render {
            RenderMode::Ribbon(r) => r.clone(),
            _ => unreachable!(),
        };
        let pts = emitter_ribbon_points(&e, &r, 12);
        assert_eq!(pts[0], Vec3::new(12.0, 0.0, 0.0));
        assert_eq!(pts.len(), 10);
        assert!(pts.windows(2).all(|w| w[1].x < w[0].x), "points walk back along the path");
    }

    const SCENE_HEAD: &str = "name = \"t\"\nstyle = \"pbr\"\nduration_frames = 4\n";

    fn parse(body: &str) -> Result<crate::scene_file::ParsedScene, String> {
        crate::scene_file::parse_scene_text(&format!("{SCENE_HEAD}{body}"), "t.toml")
    }

    #[test]
    fn scene_files_parse_and_reject() {
        // The example scenes parse.
        for f in ["scenes/particles-burst-bounce.toml", "scenes/particles-ribbon-follow.toml"] {
            let text = std::fs::read_to_string(f).unwrap();
            let p = crate::scene_file::parse_scene_text(&text, f).unwrap();
            assert!(!p.sim_emitters.is_empty(), "{f}");
        }
        let ok = "[[entity]]\nname = \"e\"\nkind = \"particles\"\nposition = [0, 0, 0]\n[entity.emitter]\nrate = 10\n";
        let p = parse(ok).unwrap();
        assert_eq!(p.sim_emitters.len(), 1);
        assert!(p.particles.is_empty() && p.entities.is_empty());
        // Unknown key.
        let e = parse(&format!("{ok}colour = 3\n")).unwrap_err();
        assert!(e.contains("colour"), "{e}");
        // [entity.emitter] on a shape.
        let e = parse("[[entity]]\nname = \"c\"\nshape = \"cube\"\nsize = [1, 1, 1]\ncolor = [1, 2, 3]\nposition = [0, 0, 0]\n[entity.emitter]\nrate = 1\n").unwrap_err();
        assert!(e.contains("only valid on `kind = \"particles\"`"), "{e}");
        // Instancing on a simulated emitter.
        let e = parse(&ok.replace("position", "count = 3\nposition")).unwrap_err();
        assert!(e.contains("instancing"), "{e}");
        // Preset + simulated together.
        let e = parse(&format!("{ok}[entity.particles]\neffect = \"rain\"\n")).unwrap_err();
        assert!(e.contains("two different emitters"), "{e}");
        // follow names a missing entity.
        let e = parse(&format!("{ok}follow = \"ghost\"\n")).unwrap_err();
        assert!(e.contains("ghost"), "{e}");
    }

    #[test]
    fn alpha_blend_sorts_back_to_front() {
        let mut d = base_dto();
        d.speed = Some([FlexF32(0.0), FlexF32(0.0)]);
        d.shape = Some("box".into());
        d.shape_size = Some(vec![FlexF32(4.0), FlexF32(4.0), FlexF32(4.0)]);
        d.lifetime = Some([FlexF32(9.0), FlexF32(9.0)]);
        let e = emitter(&d);
        let mut w = SimWorld::new(1);
        advance_to(&mut w, std::slice::from_ref(&e), 10, &[]);
        let cam = Vec3::new(0.0, 1.0, 10.0);
        let m = build_mesh(&e, &w.emitters[0], 10, cam, Quat::IDENTITY);
        let quads: Vec<f32> = m
            .positions
            .chunks(4)
            .map(|q| {
                let c = (Vec3::from_array(q[0]) + Vec3::from_array(q[2])) * 0.5;
                c.distance_squared(cam)
            })
            .collect();
        assert!(quads.windows(2).all(|w| w[0] >= w[1]), "quads not back-to-front");
    }

    // -- Particle collision with scene entities, steps 1-2 --

    fn assert_vec3_close(got: Vec3, want: [f32; 3]) {
        assert!(
            (got.x - want[0]).abs() < 1e-4 && (got.y - want[1]).abs() < 1e-4 && (got.z - want[2]).abs() < 1e-4,
            "got {got:?}, want {want:?}"
        );
    }

    fn box_collider_dto(center: [f32; 3], size: [f32; 3], rotation: Option<[f32; 3]>) -> ColliderDto {
        ColliderDto {
            shape: "box".into(),
            center: Some([FlexF32(center[0]), FlexF32(center[1]), FlexF32(center[2])]),
            size: Some([FlexF32(size[0]), FlexF32(size[1]), FlexF32(size[2])]),
            radius: None,
            normal: None,
            rotation: rotation.map(|r| [FlexF32(r[0]), FlexF32(r[1]), FlexF32(r[2])]),
        }
    }

    fn box_emitter(center: [f32; 3], size: [f32; 3], rotation: [f32; 3]) -> SimEmitter {
        let mut d = base_dto();
        d.collider = vec![box_collider_dto(center, size, Some(rotation))];
        d.bounce = Some(FlexF32(1.0));
        d.friction = Some(FlexF32(0.0));
        d.gravity = Some([FlexF32(0.0), FlexF32(0.0), FlexF32(0.0)]);
        d.drag = Some(FlexF32(0.0));
        emitter(&d)
    }

    #[test]
    fn t1_box_sdf_identity_regression() {
        let b = SimCollider::Box { center: Vec3::ZERO, half: Vec3::ONE, rotation: Quat::IDENTITY };
        let (d, n) = collider_sdf(&b, Vec3::new(2.0, 0.0, 0.0));
        assert!((d - 1.0).abs() < 1e-4, "outside distance {d}");
        assert_vec3_close(n, [1.0, 0.0, 0.0]);
        let (d, n) = collider_sdf(&b, Vec3::new(0.0, 0.5, 0.0));
        assert!((d - (-0.5)).abs() < 1e-4, "inside depth {d}");
        assert_vec3_close(n, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn t2_box_sdf_z90_outside() {
        let rot = Quat::from_euler(EulerRot::XYZ, 0.0, 0.0, 90.0f32.to_radians());
        let b = SimCollider::Box { center: Vec3::ZERO, half: Vec3::ONE, rotation: rot };
        let (d, n) = collider_sdf(&b, Vec3::new(0.0, 2.0, 0.0));
        assert!((d - 1.0).abs() < 1e-4, "distance {d}");
        assert_vec3_close(n, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn t3_box_sdf_z90_inside() {
        let rot = Quat::from_euler(EulerRot::XYZ, 0.0, 0.0, 90.0f32.to_radians());
        let b = SimCollider::Box { center: Vec3::ZERO, half: Vec3::ONE, rotation: rot };
        let (d, n) = collider_sdf(&b, Vec3::new(0.0, 0.5, 0.0));
        assert!((d - (-0.5)).abs() < 1e-4, "depth {d}");
        assert_vec3_close(n, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn t_multi_box_sdf_euler_xyz() {
        // Intrinsic XYZ: Rz(60) then Ry(45) then Rx(30) on [1, 0, 0].
        let rot = Quat::from_euler(
            EulerRot::XYZ,
            30.0f32.to_radians(),
            45.0f32.to_radians(),
            60.0f32.to_radians(),
        );
        let b = SimCollider::Box { center: Vec3::ZERO, half: Vec3::ONE, rotation: rot };
        let p = rot * Vec3::new(2.0, 0.0, 0.0);
        assert_vec3_close(p, [0.7071, 1.8536, 0.2537]);
        let (d, n) = collider_sdf(&b, p);
        assert!((d - 1.0).abs() < 1e-4, "distance {d}");
        assert_vec3_close(n, [0.3536, 0.9268, 0.1268]);
    }

    #[test]
    fn t4_collider_for_entity_cube_rotated_scaled() {
        let col = collider_for_entity("cube", &[2.0, 2.0, 2.0], [0.0, 0.0, 0.0], [2.0, 1.0, 1.0], [0.0, 30.0, 0.0]).unwrap();
        assert_eq!(
            col,
            SimCollider::Box {
                center: Vec3::ZERO,
                half: Vec3::new(2.0, 1.0, 1.0),
                rotation: Quat::from_euler(EulerRot::XYZ, 0.0, 30.0f32.to_radians(), 0.0),
            }
        );
    }

    #[test]
    fn t5_sphere_uniform_scale() {
        let col = collider_for_entity("sphere", &[1.5], [0.0, 0.0, 0.0], [2.0, 2.0, 2.0], [0.0, 0.0, 0.0]).unwrap();
        assert_eq!(col, SimCollider::Sphere { center: Vec3::ZERO, radius: 3.0 });
    }

    #[test]
    fn t6_sphere_non_uniform_scale_errors() {
        let e = collider_for_entity("sphere", &[1.5], [0.0, 0.0, 0.0], [2.0, 1.0, 2.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("uniform"), "{e}");
    }

    #[test]
    fn t7_disc_no_volume() {
        let e = collider_for_entity("disc", &[1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("has no volume"), "{e}");
    }

    #[test]
    fn t8_plane_no_volume() {
        let e = collider_for_entity("plane", &[1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("has no volume"), "{e}");
    }

    #[test]
    fn t9_cube_size_len_errors() {
        let e = collider_for_entity("cube", &[2.0, 2.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("size needs 3 values"), "{e}");
    }

    #[test]
    fn t10_collide_with_names_stored() {
        let mut d = base_dto();
        d.collide_with = vec!["a".into(), "b".into()];
        let e = emitter(&d);
        let col = e.collision.as_ref().expect("Collision exists with collide_with names");
        assert!(col.colliders.is_empty());
        assert_eq!(e.collide_with_names, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn t11_collide_with_duplicate_errors() {
        let mut d = base_dto();
        d.collide_with = vec!["a".into(), "a".into()];
        let e = resolve_emitter(&d, &ctx()).unwrap_err();
        assert!(e.contains("duplicate name"), "{e}");
    }

    #[test]
    fn t12_collide_with_blank_errors() {
        let mut d = base_dto();
        d.collide_with = vec!["".into()];
        let e = resolve_emitter(&d, &ctx()).unwrap_err();
        assert!(e.contains("non-empty"), "{e}");
    }

    #[test]
    fn t13_bounce_with_collide_with_only_ok() {
        let mut d = base_dto();
        d.collide_with = vec!["a".into()];
        d.bounce = Some(FlexF32(0.5));
        let e = emitter(&d);
        assert!(e.collision.is_some());
    }

    #[test]
    fn t14_hand_written_box_rotation() {
        let mut d = base_dto();
        d.collider = vec![box_collider_dto([0.0, 0.0, 0.0], [2.0, 2.0, 2.0], Some([0.0, 90.0, 0.0]))];
        let e = emitter(&d);
        let col = &e.collision.as_ref().unwrap().colliders[0];
        assert_eq!(
            *col,
            SimCollider::Box {
                center: Vec3::ZERO,
                half: Vec3::ONE,
                rotation: Quat::from_euler(EulerRot::XYZ, 0.0, 90.0f32.to_radians(), 0.0),
            }
        );
    }

    #[test]
    fn t15_cube_finite_and_positive() {
        // (a) NaN size.
        let e = collider_for_entity("cube", &[f32::NAN, 1.0, 1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("finite"), "{e}");
        // (b) Zero size (the <= 0 disjunct).
        let e = collider_for_entity("cube", &[0.0, 1.0, 1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("finite and > 0"), "{e}");
        // (c) NaN scale.
        let e = collider_for_entity("cube", &[2.0, 2.0, 2.0], [0.0, 0.0, 0.0], [f32::NAN, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("finite and > 0"), "{e}");
        // (d) Zero scale.
        let e = collider_for_entity("cube", &[2.0, 2.0, 2.0], [0.0, 0.0, 0.0], [0.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("finite and > 0"), "{e}");
    }

    #[test]
    fn t16_cube_rotation_finite_sphere_ignores() {
        // (a) Cube with NaN rotation errors.
        let e = collider_for_entity("cube", &[2.0, 2.0, 2.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [f32::NAN, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("rotation must be finite"), "{e}");
        // (b) Sphere never reads rotation_deg, so NaN rotation is Ok.
        let col = collider_for_entity("sphere", &[1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [f32::NAN, 0.0, 0.0]).unwrap();
        assert_eq!(col, SimCollider::Sphere { center: Vec3::ZERO, radius: 1.0 });
    }

    #[test]
    fn t17_sphere_size_scale_errors() {
        // (a) NaN radius (length check first, so a single NaN).
        let e = collider_for_entity("sphere", &[f32::NAN], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("radius must be finite"), "{e}");
        // (b) Uniform infinite scale: the scale check fires first.
        let e = collider_for_entity("sphere", &[1.0], [0.0, 0.0, 0.0], [f32::INFINITY, f32::INFINITY, f32::INFINITY], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("sphere: scale must be finite"), "{e}");
        // (c) Zero radius (the <= 0 disjunct).
        let e = collider_for_entity("sphere", &[0.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("radius must be finite and > 0"), "{e}");
        // (d) Wrong length pins the length check.
        let e = collider_for_entity("sphere", &[1.0, 1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("size needs 1 value"), "{e}");
    }

    #[test]
    fn t18_cube_position_finite() {
        let e = collider_for_entity("cube", &[2.0, 2.0, 2.0], [f32::NAN, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]).unwrap_err();
        assert!(e.contains("position must be finite"), "{e}");
    }

    #[test]
    fn t_sim1_rotated_face_bounce() {
        let e = box_emitter([0.0, 1.0, 0.0], [3.0, 1.5, 2.0], [30.0, 0.0, 0.0]);
        let mut p = SimParticle {
            pos: Vec3::new(0.0, 1.7361, 0.425),
            vel: Vec3::new(0.0, -0.8660, -0.5),
            age: 0.0,
            life: 10.0,
            born: 0.0,
            history: vec![],
        };
        integrate(&e, &mut p, 0.2);
        assert_vec3_close(p.pos, [0.0, 1.6495, 0.375]);
        assert_vec3_close(p.vel, [0.0, 0.8660, 0.5]);
    }

    #[test]
    fn t_sim2_identity_face_control() {
        let e = box_emitter([0.0, 1.0, 0.0], [3.0, 1.5, 2.0], [0.0, 0.0, 0.0]);
        let mut p = SimParticle {
            pos: Vec3::new(0.0, 1.85, 0.0),
            vel: Vec3::new(0.0, -1.0, 0.0),
            age: 0.0,
            life: 10.0,
            born: 0.0,
            history: vec![],
        };
        integrate(&e, &mut p, 0.2);
        assert_vec3_close(p.pos, [0.0, 1.75, 0.0]);
        assert_vec3_close(p.vel, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn t_sim3_collide_with_join() {
        let mut e = box_emitter([0.0, 1.0, 0.0], [3.0, 1.5, 2.0], [30.0, 0.0, 0.0]);
        let col = collider_for_entity("cube", &[3.0, 1.5, 2.0], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0], [30.0, 0.0, 0.0]).unwrap();
        e.collision.as_mut().unwrap().colliders = vec![col];
        let mut p = SimParticle {
            pos: Vec3::new(0.0, 1.7361, 0.425),
            vel: Vec3::new(0.0, -0.8660, -0.5),
            age: 0.0,
            life: 10.0,
            born: 0.0,
            history: vec![],
        };
        integrate(&e, &mut p, 0.2);
        assert_vec3_close(p.pos, [0.0, 1.6495, 0.375]);
        assert_vec3_close(p.vel, [0.0, 0.8660, 0.5]);
    }

    #[test]
    fn t_sim4_non_uniform_scale_rotation() {
        let mut e = box_emitter([0.0, 2.0, 0.0], [3.0, 1.5, 2.0], [15.0, 30.0, 0.0]);
        let col = collider_for_entity("cube", &[3.0, 1.5, 2.0], [0.0, 2.0, 0.0], [1.0, 2.0, 1.0], [15.0, 30.0, 0.0]).unwrap();
        assert_eq!(
            col,
            SimCollider::Box {
                center: Vec3::new(0.0, 2.0, 0.0),
                half: Vec3::new(1.5, 1.5, 1.0),
                rotation: Quat::from_euler(EulerRot::XYZ, 15.0f32.to_radians(), 30.0f32.to_radians(), 0.0),
            }
        );
        e.collision.as_mut().unwrap().colliders = vec![col];
        let mut p = SimParticle {
            pos: Vec3::new(0.0, 3.5455, 0.4141),
            vel: Vec3::new(0.0, -0.9659, -0.2588),
            age: 0.0,
            life: 10.0,
            born: 0.0,
            history: vec![],
        };
        integrate(&e, &mut p, 0.2);
        assert_vec3_close(p.pos, [0.0, 3.4489, 0.3882]);
        assert_vec3_close(p.vel, [0.0, 0.9659, 0.2588]);
    }

    #[test]
    fn t19_hand_written_box_nan_rotation_errors() {
        let mut d = base_dto();
        d.collider = vec![box_collider_dto([0.0, 0.0, 0.0], [2.0, 2.0, 2.0], Some([f32::NAN, 0.0, 0.0]))];
        let e = resolve_emitter(&d, &ctx()).unwrap_err();
        assert!(e.contains("rotation must be finite"), "{e}");
    }

    #[test]
    fn t20_plane_sphere_reject_rotation() {
        // Plane with rotation set.
        let mut d = base_dto();
        d.collider = vec![ColliderDto {
            shape: "plane".into(),
            center: Some([FlexF32(0.0), FlexF32(0.0), FlexF32(0.0)]),
            size: None,
            radius: None,
            normal: Some([FlexF32(0.0), FlexF32(1.0), FlexF32(0.0)]),
            rotation: Some([FlexF32(0.0), FlexF32(90.0), FlexF32(0.0)]),
        }];
        let e = resolve_emitter(&d, &ctx()).unwrap_err();
        assert!(e.contains("only center + normal are valid"), "{e}");
        // Sphere with rotation set.
        let mut d = base_dto();
        d.collider = vec![ColliderDto {
            shape: "sphere".into(),
            center: Some([FlexF32(0.0), FlexF32(0.0), FlexF32(0.0)]),
            size: None,
            radius: Some(FlexF32(1.0)),
            normal: None,
            rotation: Some([FlexF32(0.0), FlexF32(90.0), FlexF32(0.0)]),
        }];
        let e = resolve_emitter(&d, &ctx()).unwrap_err();
        assert!(e.contains("only center + radius are valid"), "{e}");
    }

    #[test]
    fn t21_collide_with_whitespace_errors() {
        let mut d = base_dto();
        d.collide_with = vec![" block".into()];
        let e = resolve_emitter(&d, &ctx()).unwrap_err();
        assert!(e.contains("leading or trailing whitespace"), "{e}");
    }

    #[test]
    fn t22_describe_box_emitter() {
        let mut d = base_dto();
        d.collide_ground = Some(true);
        d.collide_with = vec!["block".into()];
        d.collider = vec![ColliderDto {
            shape: "box".into(),
            center: Some([FlexF32(0.0), FlexF32(2.0), FlexF32(0.0)]),
            size: Some([FlexF32(3.0), FlexF32(3.0), FlexF32(2.0)]),
            radius: None,
            normal: None,
            rotation: Some([FlexF32(15.0), FlexF32(30.0), FlexF32(0.0)]),
        }];
        let v = describe(&emitter(&d));
        assert_eq!(v["collide_with"], serde_json::json!(["block"]));
        let cols = v["colliders"].as_array().expect("colliders array");
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0]["shape"], "plane");
        let point: Vec<f64> = cols[0]["point"].as_array().expect("point array").iter().map(|x| x.as_f64().unwrap()).collect();
        assert_eq!(point, vec![0.0, 0.0, 0.0]);
        let normal: Vec<f64> = cols[0]["normal"].as_array().expect("normal array").iter().map(|x| x.as_f64().unwrap()).collect();
        assert_eq!(normal, vec![0.0, 1.0, 0.0]);
        assert_eq!(cols[1]["shape"], "box");
        let center: Vec<f64> = cols[1]["center"].as_array().expect("center array").iter().map(|x| x.as_f64().unwrap()).collect();
        assert_eq!(center, vec![0.0, 2.0, 0.0]);
        let size: Vec<f64> = cols[1]["size"].as_array().expect("size array").iter().map(|x| x.as_f64().unwrap()).collect();
        assert_eq!(size, vec![3.0, 3.0, 2.0]);
        let rot = cols[1]["rotation_deg"].as_array().expect("rotation_deg array");
        let got: Vec<f64> = rot.iter().map(|x| x.as_f64().unwrap()).collect();
        assert!((got[0] - 15.0).abs() < 1e-4 && (got[1] - 30.0).abs() < 1e-4 && (got[2] - 0.0).abs() < 1e-4, "rotation_deg {got:?}");
    }

    // -- WP8 item 1: follow with rotation / scale / local space --

    /// A two-entity chain: `nozzle` (local [1, 0, 0]) under `table`
    /// (at [0, 1, 0], spun 0 -> pi/2 about Y over frames 0..=10 by a
    /// rotation_euler track, scaled 1 -> 3 by a scale track).
    fn spin_chain() -> Vec<FollowNode> {
        use crate::timeline::{Easing, Keyframe, TrackKind};
        vec![
            FollowNode {
                name: "nozzle".into(),
                position: Vec3::new(1.0, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                translation: None,
                rotation_euler: None,
                scale_track: None,
            },
            FollowNode {
                name: "table".into(),
                position: Vec3::new(0.0, 1.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                translation: None,
                rotation_euler: Some(Track::new(
                    "spin",
                    TrackKind::RotationEuler,
                    "table",
                    vec![
                        Keyframe::vec3(0, Vec3::ZERO, Easing::Linear),
                        Keyframe::vec3(10, Vec3::new(0.0, std::f32::consts::FRAC_PI_2, 0.0), Easing::Linear),
                    ],
                )),
                scale_track: Some(Track::new(
                    "grow",
                    TrackKind::Param,
                    "entity.table.scale",
                    vec![
                        Keyframe::vec3(0, Vec3::ONE, Easing::Linear),
                        Keyframe::vec3(10, Vec3::splat(3.0), Easing::Linear),
                    ],
                )),
            },
        ]
    }

    fn follow_emitter(rot: bool, scale: bool, local: bool) -> SimEmitter {
        let mut d = base_dto();
        d.follow = Some("nozzle".into());
        d.direction = Some([FlexF32(1.0), FlexF32(0.0), FlexF32(0.0)]);
        d.lifetime = Some([FlexF32(10.0), FlexF32(10.0)]);
        d.follow_rotation = rot.then_some(true);
        d.follow_scale = scale.then_some(true);
        d.follow_space = local.then(|| "local".to_string());
        let mut c = ctx();
        c.position = [0.0, 0.0, 0.0];
        let mut e = resolve_emitter(&d, &c).unwrap();
        e.follow = Some(FollowPath { target: "nozzle".into(), base: Vec3::ZERO, track: None, chain: spin_chain() });
        e
    }

    #[test]
    fn follow_global_composes_the_chain_like_bevy_propagation() {
        let chain = spin_chain();
        // Frame 0: no rotation, scale 1 -> the nozzle is at table + [1, 0, 0].
        let g0 = follow_global(&chain, 0);
        assert_vec3_close(g0.translation(), [1.0, 1.0, 0.0]);
        // Frame 10: table turned +90 deg about Y and scaled 3x, so the
        // nozzle's local +X maps to world -Z, three metres out.
        let (s, r, t) = follow_global(&chain, 10).to_scale_rotation_translation();
        assert_vec3_close(t, [0.0, 1.0, -3.0]);
        assert_vec3_close(r * Vec3::X, [0.0, 0.0, -1.0]);
        assert_vec3_close(s, [3.0, 3.0, 3.0]);
        // Same value as a real Bevy hierarchy after transform propagation.
        let mut app = App::new();
        app.add_plugins(bevy::transform::TransformPlugin);
        let parent = app
            .world_mut()
            .spawn(Transform::from_xyz(0.0, 1.0, 0.0)
                .with_rotation(Quat::from_euler(EulerRot::XYZ, 0.0, std::f32::consts::FRAC_PI_2, 0.0))
                .with_scale(Vec3::splat(3.0)))
            .id();
        let child = app.world_mut().spawn((Transform::from_xyz(1.0, 0.0, 0.0), ChildOf(parent))).id();
        app.update();
        let bevy_g = *app.world().get::<GlobalTransform>(child).unwrap();
        assert_eq!(bevy_g, follow_global(&chain, 10), "composition must match Bevy's propagation bit for bit");
        // Between frames: translation lerped, rotation slerped.
        let (t5, _, _) = follow_trs(&chain, 4.5);
        let (a, _, _) = follow_trs(&chain, 4.0);
        let (b, _, _) = follow_trs(&chain, 5.0);
        assert_vec3_close(t5, ((a + b) * 0.5).to_array());
    }

    #[test]
    fn follow_rotation_turns_emission_and_world_space_keeps_old_particles() {
        // Position-only follow of the child: emission stays world +X.
        let off = vec![follow_emitter(false, false, false)];
        let mut w = SimWorld::new(1);
        advance_to(&mut w, &off, 10, &[]);
        let newest = w.emitters[0].particles.last().unwrap();
        assert!(newest.vel.normalize().dot(Vec3::X) > 0.999, "{:?}", newest.vel);
        // follow_rotation: at frame 10 the nozzle's +X points to world -Z.
        let on = vec![follow_emitter(true, false, false)];
        let mut w = SimWorld::new(1);
        advance_to(&mut w, &on, 10, &[]);
        let newest = w.emitters[0].particles.last().unwrap();
        assert!(newest.vel.normalize().dot(Vec3::NEG_Z) > 0.999, "{:?}", newest.vel);
        // The first particle (emitted at frame 0, direction +X) still
        // flies along +X: world space keeps already-emitted particles.
        let first = &w.emitters[0].particles[0];
        assert!(first.vel.normalize().dot(Vec3::X) > 0.999, "{:?}", first.vel);
        // Spawn point = the nozzle's world position (origin offset 0).
        let at10 = emitter_position(&on[0], 10.0);
        assert_vec3_close(at10, [0.0, 1.0, -3.0]);
    }

    #[test]
    fn follow_scale_scales_the_emitter_offset() {
        let mut e = follow_emitter(false, true, false);
        e.origin = Vec3::new(0.0, 0.5, 0.0);
        // Frame 10: scale 3 -> the 0.5 m offset becomes 1.5 m; rotation not followed.
        assert_vec3_close(emitter_position(&e, 10.0), [0.0, 2.5, -3.0]);
        e.follow_scale = false;
        assert_vec3_close(emitter_position(&e, 10.0), [0.0, 1.5, -3.0]);
    }

    #[test]
    fn follow_space_local_attaches_particles() {
        let e = vec![follow_emitter(true, false, true)];
        let mut w = SimWorld::new(1);
        advance_to(&mut w, &e, 10, &[]);
        // Particles are stored in the emitter frame...
        let first = w.emitters[0].particles[0].clone();
        assert!(first.pos.z.abs() < 1e-5 && first.pos.x > 0.0, "{:?}", first.pos);
        // ...and drawn through the frame's transform at the drawn frame:
        // at frame 10 local +X is world -Z, so the quad centre is at
        // nozzle + (0, 0, -x).
        let m = build_mesh(&e[0], &w.emitters[0], 10, Vec3::new(0.0, 20.0, 0.1), Quat::IDENTITY);
        let want = Vec3::new(0.0, 1.0, -3.0) + Vec3::new(0.0, 0.0, -first.pos.x);
        let found = m.positions.chunks(4).any(|q| {
            let c = (Vec3::from_array(q[0]) + Vec3::from_array(q[2])) * 0.5;
            c.distance(want) < 1e-4
        });
        assert!(found, "no quad at the attached position {want:?}");
    }

    #[test]
    fn follow_restep_matches_sequential_stepping() {
        // A shard or backward jump rebuilds the world from scratch; the
        // follow frame is a pure function of the frame, so both agree.
        for (rot, scale, local) in [(true, false, false), (true, true, false), (true, false, true)] {
            let e = vec![follow_emitter(rot, scale, local)];
            let mut seq = SimWorld::new(1);
            for f in 0..=12 {
                advance_to(&mut seq, &e, f, &[]);
            }
            let mut jump = SimWorld::new(1);
            advance_to(&mut jump, &e, 12, &[]);
            assert_eq!(seq, jump);
        }
    }

    #[test]
    fn follow_mode_validation() {
        let bad = |f: &dyn Fn(&mut EmitterDto)| {
            let mut d = base_dto();
            f(&mut d);
            resolve_emitter(&d, &ctx()).unwrap_err()
        };
        assert!(bad(&|d| d.follow_rotation = Some(true)).contains("follow_rotation is set without follow"));
        assert!(bad(&|d| d.follow_scale = Some(false)).contains("follow_scale is set without follow"));
        assert!(bad(&|d| d.follow_space = Some("world".into())).contains("follow_space is set without follow"));
        let with_follow = |f: &dyn Fn(&mut EmitterDto)| {
            bad(&|d| {
                d.follow = Some("x".into());
                f(d);
            })
        };
        assert!(with_follow(&|d| d.follow_space = Some("parent".into())).contains("unknown follow_space"));
        assert!(with_follow(&|d| {
            d.follow_space = Some("local".into());
            d.collide_ground = Some(true);
        })
        .contains("world space"));
        assert!(with_follow(&|d| {
            d.follow_space = Some("local".into());
            d.sub_emitter = vec![SubEmitterDto { on: "death".into(), emitter: "c".into(), count: 1, inherit_velocity: None }];
        })
        .contains("sub_emitter"));
        assert!(with_follow(&|d| {
            d.rate = None;
            d.render = Some("ribbon".into());
            d.ribbon_source = Some("emitter".into());
            d.follow_rotation = Some(true);
        })
        .contains("emits none"));
        // Valid: all three with follow.
        let mut d = base_dto();
        d.follow = Some("x".into());
        d.follow_rotation = Some(true);
        d.follow_scale = Some(true);
        d.follow_space = Some("local".into());
        assert!(resolve_emitter(&d, &ctx()).is_ok());
    }

    #[test]
    fn follow_scene_rules() {
        // The example scene parses; the spray follows a child with a
        // two-entity chain.
        let f = "scenes/particles-follow-rotation.toml";
        let p = crate::scene_file::parse_scene_text(&std::fs::read_to_string(f).unwrap(), f).unwrap();
        let spray = p.sim_emitters.iter().find(|e| e.name == "spray").unwrap();
        let chain = &spray.follow.as_ref().unwrap().chain;
        assert_eq!(chain.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["nozzle", "table"]);
        // A top-level target followed by position only keeps the
        // pre-WP8 path (empty chain).
        let f = "scenes/particles-ribbon-follow.toml";
        let p = crate::scene_file::parse_scene_text(&std::fs::read_to_string(f).unwrap(), f).unwrap();
        assert!(p.sim_emitters[0].follow.as_ref().unwrap().chain.is_empty());
        // Following an IK joint with follow_rotation is refused.
        let body = "[[entity]]\nname = \"a\"\nshape = \"sphere\"\nsize = [0.1]\ncolor = [1, 2, 3]\nposition = [0, 0, 0]\n\
[[entity]]\nname = \"b\"\nshape = \"sphere\"\nsize = [0.1]\ncolor = [1, 2, 3]\nposition = [0, 1, 0]\n\
[[entity]]\nname = \"c\"\nshape = \"sphere\"\nsize = [0.1]\ncolor = [1, 2, 3]\nposition = [0, 2, 0]\n\
[[ik]]\nname = \"arm\"\nkind = \"fabrik\"\njoints = [\"a\", \"b\", \"c\"]\ntarget = [1, 1, 0]\n\
[[entity]]\nname = \"e\"\nkind = \"particles\"\nposition = [0, 0, 0]\n[entity.emitter]\nrate = 10\nfollow = \"b\"\nfollow_rotation = true\n";
        let e = parse(body).unwrap_err();
        assert!(e.contains("[[ik]]"), "{e}");
    }

    // -- WP8 item 2: soft particles --

    #[test]
    fn soft_distance_validation() {
        let with = |f: &dyn Fn(&mut EmitterDto)| {
            let mut d = base_dto();
            f(&mut d);
            resolve_emitter(&d, &ctx())
        };
        // Default off.
        assert_eq!(with(&|_| {}).unwrap().soft_distance, 0.0);
        assert_eq!(with(&|d| d.soft_distance = Some(FlexF32(0.5))).unwrap().soft_distance, 0.5);
        // Additive works too.
        assert!(with(&|d| {
            d.soft_distance = Some(FlexF32(0.5));
            d.blend = Some("additive".into());
        })
        .is_ok());
        let e = with(&|d| d.soft_distance = Some(FlexF32(-1.0))).unwrap_err();
        assert!(e.contains("soft_distance") && e.contains(">= 0"), "{e}");
        let e = with(&|d| d.soft_distance = Some(FlexF32(f32::NAN))).unwrap_err();
        assert!(e.contains("soft_distance"), "{e}");
        let e = with(&|d| d.soft_distance = Some(FlexF32(MAX_SOFT_DISTANCE * 2.0))).unwrap_err();
        assert!(e.contains("soft_distance must be <="), "{e}");
        let e = with(&|d| {
            d.soft_distance = Some(FlexF32(0.5));
            d.blend = Some("opaque".into());
        })
        .unwrap_err();
        assert!(e.contains("soft_distance") && e.contains("opaque"), "{e}");
        // Opaque without soft_distance (or with 0) stays valid.
        assert!(with(&|d| {
            d.soft_distance = Some(FlexF32(0.0));
            d.blend = Some("opaque".into());
        })
        .is_ok());
        // Uniform carries the reciprocal; describe shows the key only when set.
        assert_eq!(SoftParticleExt::new(0.5).params, Vec4::new(2.0, 0.0, 0.0, 0.0));
        let on = with(&|d| d.soft_distance = Some(FlexF32(0.5))).unwrap();
        assert_eq!(describe(&on)["soft_distance"], serde_json::json!(0.5));
        assert!(describe(&with(&|_| {}).unwrap()).get("soft_distance").is_none());
        // The example scene parses with the knob set.
        let f = "scenes/particles-soft.toml";
        let p = crate::scene_file::parse_scene_text(&std::fs::read_to_string(f).unwrap(), f).unwrap();
        assert_eq!(p.sim_emitters[0].soft_distance, 0.6);
    }

    // -- WP8 item 3: texture + flipbook --

    #[test]
    fn flipbook_cell_math() {
        use FlipbookMode::*;
        // 8 cells/s at 24 fps: one cell per 3 frames, exact on the
        // boundaries (numerator first).
        let at = |mode, frames: f64| flipbook_cell(mode, 16, 8.0, frames, 24, 1, 2.0);
        assert_eq!(at(Loop, 0.0), 0);
        assert_eq!(at(Loop, 2.999), 0);
        assert_eq!(at(Loop, 3.0), 1);
        assert_eq!(at(Loop, 6.0), 2);
        assert_eq!(at(Loop, 47.0), 15);
        assert_eq!(at(Loop, 48.0), 0, "loop wraps after 16 cells");
        assert_eq!(at(Loop, 51.0), 1);
        assert_eq!(at(Once, 48.0), 15, "once holds the last cell");
        assert_eq!(at(Once, 1.0e9), 15);
        // Lifetime: 16 cells over a 2 s life = 48 frames at 24 fps.
        assert_eq!(at(Lifetime, 0.0), 0);
        assert_eq!(at(Lifetime, 3.0), 1);
        assert_eq!(at(Lifetime, 24.0), 8);
        assert_eq!(at(Lifetime, 47.9), 15);
        assert_eq!(at(Lifetime, 60.0), 15, "lifetime holds the last cell");
        // Negative ages (never produced) clamp to the first cell.
        assert_eq!(at(Loop, -5.0), 0);
        // The scene fps converts: at 48 fps the same 8 cells/s steps
        // every 6 frames; at NTSC 30000/1001 a cell boundary is hit
        // exactly at 30000/1001/8 frames, not before.
        assert_eq!(flipbook_cell(Loop, 16, 8.0, 5.0, 48, 1, 1.0), 0);
        assert_eq!(flipbook_cell(Loop, 16, 8.0, 6.0, 48, 1, 1.0), 1);
        assert_eq!(flipbook_cell(Loop, 16, 30.0, 1.0, 30000, 1001, 1.0), 1);
        assert_eq!(flipbook_cell(Loop, 16, 30.0, 0.99, 30000, 1001, 1.0), 0);
        // 25 fps (1/25 is not exact in binary) still lands on the cell
        // every frame at 25 cells/s.
        for f in 0..100u32 {
            assert_eq!(flipbook_cell(Loop, 64, 25.0, f as f64, 25, 1, 1.0), f % 64, "frame {f}");
        }
    }

    fn tex_dto() -> EmitterDto {
        let mut d = base_dto();
        d.texture = Some("assets/textures/test-tiles.png".into());
        d
    }

    #[test]
    fn flipbook_validation_and_uvs() {
        let with = |f: &dyn Fn(&mut EmitterDto)| {
            let mut d = tex_dto();
            f(&mut d);
            resolve_emitter(&d, &ctx())
        };
        // Texture alone: no flipbook, image decoded.
        let e = with(&|_| {}).unwrap();
        assert!(e.flipbook.is_none());
        assert_eq!(e.texture.as_ref().unwrap().pixels.width, 64);
        // A 4x4 loop: cells from Bevy's grid layout, row-major from the top-left.
        let e = with(&|d| {
            d.flipbook = Some([4, 4]);
            d.flipbook_fps = Some(FlexF32(8.0));
        })
        .unwrap();
        let fb = e.flipbook.as_ref().unwrap();
        assert_eq!(fb.mode, FlipbookMode::Loop);
        assert_eq!(fb.cells.len(), 16);
        assert_eq!(fb.cells[0], [0.0, 0.0, 0.25, 0.25]);
        assert_eq!(fb.cells[1], [0.25, 0.0, 0.5, 0.25]);
        assert_eq!(fb.cells[4], [0.0, 0.25, 0.25, 0.5]);
        assert_eq!(fb.cells[15], [0.75, 0.75, 1.0, 1.0]);
        // Errors.
        let err = |f: &dyn Fn(&mut EmitterDto)| with(f).unwrap_err();
        let e = resolve_emitter(&EmitterDto { flipbook: Some([4, 4]), flipbook_fps: Some(FlexF32(8.0)), ..base_dto() }, &ctx()).unwrap_err();
        assert!(e.contains("there is no texture"), "{e}");
        assert!(err(&|d| d.sprite = Some("disc".into())).contains("texture and sprite"));
        assert!(err(&|d| d.texture = Some("assets/textures/missing.png".into())).contains("missing.png"));
        assert!(err(&|d| d.flipbook_fps = Some(FlexF32(8.0))).contains("without flipbook"));
        assert!(err(&|d| d.flipbook_mode = Some("loop".into())).contains("without flipbook"));
        assert!(err(&|d| d.flipbook = Some([4, 4])).contains("needs flipbook_fps"));
        assert!(err(&|d| {
            d.flipbook = Some([4, 4]);
            d.flipbook_mode = Some("lifetime".into());
            d.flipbook_fps = Some(FlexF32(8.0));
        })
        .contains("no effect"));
        assert!(err(&|d| {
            d.flipbook = Some([4, 4]);
            d.flipbook_mode = Some("pingpong".into());
        })
        .contains("unknown flipbook_mode"));
        assert!(err(&|d| {
            d.flipbook = Some([3, 4]);
            d.flipbook_fps = Some(FlexF32(8.0));
        })
        .contains("whole-pixel"));
        assert!(err(&|d| {
            d.flipbook = Some([1, 1]);
            d.flipbook_fps = Some(FlexF32(8.0));
        })
        .contains("single cell"));
        assert!(err(&|d| {
            d.flipbook = Some([0, 4]);
            d.flipbook_fps = Some(FlexF32(8.0));
        })
        .contains("1..="));
        assert!(err(&|d| {
            d.flipbook = Some([4, 4]);
            d.flipbook_fps = Some(FlexF32(0.0));
        })
        .contains("flipbook_fps"));
        assert!(err(&|d| {
            d.flipbook = Some([4, 4]);
            d.flipbook_fps = Some(FlexF32(8.0));
            d.render = Some("ribbon".into());
        })
        .contains("billboard"));
        // Lifetime needs no fps.
        assert!(with(&|d| {
            d.flipbook = Some([2, 2]);
            d.flipbook_mode = Some("lifetime".into());
        })
        .is_ok());
    }

    #[test]
    fn flipbook_quads_use_the_age_cell() {
        // A burst at frame 0 (born exactly at 0): 8 cells/s at 24 fps
        // shows cell 1 (UV x 0.25..0.5, top row) at frame 3.
        let mut d = tex_dto();
        d.rate = None;
        d.burst = vec![BurstDto { count: 1, frame: Some(0), on_event: None, event_target: None }];
        d.speed = Some([FlexF32(0.0), FlexF32(0.0)]);
        d.lifetime = Some([FlexF32(10.0), FlexF32(10.0)]);
        d.flipbook = Some([4, 4]);
        d.flipbook_fps = Some(FlexF32(8.0));
        let e = vec![emitter(&d)];
        let mut w = SimWorld::new(1);
        advance_to(&mut w, &e, 3, &[]);
        assert_eq!(w.emitters[0].particles[0].born, 0.0);
        let m = build_mesh(&e[0], &w.emitters[0], 3, Vec3::new(0.0, 1.0, 10.0), Quat::IDENTITY);
        assert_eq!(&m.uvs[..4], &[[0.25, 0.25], [0.5, 0.25], [0.5, 0.0], [0.25, 0.0]]);
        // Without a flipbook the quad spans the whole texture, as before.
        let mut d2 = d.clone();
        d2.flipbook = None;
        d2.flipbook_fps = None;
        let e2 = vec![emitter(&d2)];
        let m2 = build_mesh(&e2[0], &w.emitters[0], 3, Vec3::new(0.0, 1.0, 10.0), Quat::IDENTITY);
        assert_eq!(&m2.uvs[..4], &[[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]);
        // Rate spawns record a fractional birth inside their step.
        let mut d3 = base_dto();
        d3.rate = Some(FlexF32(48.0));
        let e3 = vec![emitter(&d3)];
        let mut w3 = SimWorld::new(1);
        advance_to(&mut w3, &e3, 0, &[]);
        let born: Vec<f64> = w3.emitters[0].particles.iter().map(|p| p.born).collect();
        assert_eq!(born, vec![-0.5, 0.0]);
    }

    #[test]
    fn flipbook_scene_parses() {
        let p = crate::scene_file::load_scene_file(std::path::Path::new("scenes/particles-flipbook.toml")).unwrap();
        let sheet = p.sim_emitters.iter().find(|e| e.name == "sheet").unwrap();
        assert_eq!(sheet.flipbook.as_ref().unwrap().cells.len(), 16);
        assert_eq!(sheet.fps, (24, 1));
        // The texture is an image input of the manifest.
        assert!(p.images.iter().any(|(k, _)| k.ends_with("assets/textures/test-tiles.png")), "{:?}", p.images);
    }
}
